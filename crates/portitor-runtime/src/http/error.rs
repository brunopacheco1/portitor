// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Why an outbound exchange got no 2xx answer ([`HttpError`]), how to
//! read the status back from its text ([`answered_status`]), and how a
//! refusal's body is made safe for the log ([`loggable_refusal`]).

/// Why an exchange of [`HttpSender`](super::HttpSender) got no 2xx answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// The counter-party answered with this status, which is not 2xx.
    Status(u16),
    /// Like [`HttpError::Status`], with the start of the answer's body
    /// (at most [`ERROR_BODY_BYTES`](super::ERROR_BODY_BYTES)), which often says why. Read where a
    /// person is told the reason: by [`HttpSender::post_text`](super::HttpSender::post_text) (a Gaia-X
    /// compliance service explains there why it refused a participant)
    /// and by the catalog calls (`post_authorized_within`,
    /// `get_authorized_within`). The [`Sender::post_authorized`](super::Sender::post_authorized)
    /// of [`HttpSender`](super::HttpSender) keeps instead what
    /// [`loggable_refusal`] makes of it (a DSP error's `code` and
    /// `reason`, at most [`REFUSAL_BODY_BYTES`](super::REFUSAL_BODY_BYTES)),
    /// for the log line of a refused DSP message (TD-76).
    StatusWithBody(u16, String),
    /// No answer: the connection failed, no answer came in time, or the
    /// answer broke off while it was read.
    NoAnswer(String),
    /// The request was not sent: the URL is not allowed, its host is an
    /// internal address a partner may not make us call
    /// ([`connect::InternalAddressRefused`](super::connect::InternalAddressRefused)), or there are no CA
    /// certificates to check an `https://` server.
    NotSent(String),
    /// A 2xx answer that cannot be used: larger than the limit, or not
    /// UTF-8 text where text was asked for.
    BadAnswer(String),
}

impl HttpError {
    /// Whether the failure may go away when the request is sent again
    /// later: no answer came ([`HttpError::NoAnswer`]), or the answer was
    /// 408, 429 or 5xx ([`asks_to_try_later`]). A request that was not
    /// sent, an unusable answer and any other status are final.
    #[must_use]
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::Status(code) | Self::StatusWithBody(code, _) => asks_to_try_later(*code),
            Self::NoAnswer(_) => true,
            Self::NotSent(_) | Self::BadAnswer(_) => false,
        }
    }
}

/// Whether an answer with HTTP `status` asks to try again later: `408
/// Request Timeout`, `429 Too Many Requests`, or a server error (5xx).
/// Any other status is the server's final answer to this request.
#[must_use]
pub fn asks_to_try_later(status: u16) -> bool {
    status == 408 || status == 429 || (500..600).contains(&status)
}

/// The text of the error: `HTTP 404 Not Found` for a status (the form
/// [`answered_status`] reads back), the reason otherwise.
impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status(code) => write_status(f, *code),
            Self::StatusWithBody(code, body) if body.is_empty() => write_status(f, *code),
            Self::StatusWithBody(code, body) => {
                write_status(f, *code)?;
                write!(f, ": {body}")
            }
            Self::NoAnswer(reason) | Self::NotSent(reason) | Self::BadAnswer(reason) => {
                f.write_str(reason)
            }
        }
    }
}

/// `HTTP 404 Not Found`, or `HTTP 499` for a code without a name.
fn write_status(f: &mut std::fmt::Formatter<'_>, code: u16) -> std::fmt::Result {
    match hyper::StatusCode::from_u16(code) {
        Ok(status) => write!(f, "HTTP {status}"),
        Err(_) => write!(f, "HTTP {code}"),
    }
}

impl std::error::Error for HttpError {}

/// The HTTP status code in the text of an [`HttpError::Status`]
/// (`HTTP 404 Not Found`, for example); `None` when no answer came
/// (refused URL, connection error, timeout) or for any other text.
///
/// Only for errors that came through the [`Sender`](super::Sender) port, which carries
/// them as text (its test fakes word them the same way). Code that calls
/// [`HttpSender`](super::HttpSender) directly gets an [`HttpError`] and matches on it.
#[must_use]
pub fn answered_status(error: &str) -> Option<u16> {
    let after = error.strip_prefix("HTTP ")?;
    let code = after.get(..3)?;
    let rest = after.get(3..)?;
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    code.parse().ok().filter(|code| (100..600).contains(code))
}

/// What the start of a refusal's body, `body`, says, for one log line of
/// at most `max_bytes` (TD-76). `complete` says whether `body` is the
/// whole body: false when it was cut at the read limit, broke off or
/// stalled.
///
/// A complete body that is a JSON object gives only its `code` and
/// `reason` members, as one JSON object (`{"code":"400","reason":[...]}`;
/// empty when it has neither). These are the members of a DSP error
/// (DSP 2025-1: `ContractNegotiationError`, `TransferError`); anything
/// else in the body, such as an echo of our message, is left out. Any
/// other body is kept as text, without its last word when it is not
/// complete (the word may be a token cut in two). Both are then made
/// safe by [`loggable`] and cut at a word to `max_bytes`; bytes that are
/// not UTF-8 become U+FFFD.
#[must_use]
pub fn loggable_refusal(body: &[u8], complete: bool, max_bytes: usize) -> String {
    if complete && let Ok(serde_json::Value::Object(members)) = serde_json::from_slice(body) {
        let mut kept = serde_json::Map::new();
        for name in ["code", "reason"] {
            if let Some(value) = members.get(name) {
                kept.insert(name.to_owned(), value.clone());
            }
        }
        if kept.is_empty() {
            return String::new();
        }
        let text = serde_json::Value::Object(kept).to_string();
        return cut_at_a_word(&loggable(&text), max_bytes);
    }
    let text = String::from_utf8_lossy(body);
    let text = if complete {
        &text[..]
    } else {
        without_its_last_word(&text)
    };
    cut_at_a_word(&loggable(text), max_bytes)
}

/// What [`loggable`] puts in place of a word it leaves out.
const HIDDEN: &str = "[hidden]";

/// Names whose value is a secret: the word after one of them is left
/// out by [`loggable`]. Compared without case.
const SECRET_NAMES: [&str; 10] = [
    "authorization",
    "token",
    "access_token",
    "refresh_token",
    "id_token",
    "password",
    "secret",
    "client_secret",
    "api_key",
    "apikey",
];

/// The schemes of an `Authorization` header that a credential follows.
const AUTHORIZATION_SCHEMES: [&str; 2] = ["bearer", "basic"];

/// `text`, chosen by another participant, made safe for one log line
/// (TD-76). Line breaks, tabs and other control characters become one
/// space. The text is read as words, split at white space and at the
/// marks of JSON, of headers and of URL queries (`"`, `'`, `,`, `:`, `;`,
/// `=`, `?`, `&`, brackets), which stay. A word is left out
/// (`[hidden]`) when it:
///
/// - looks like a JSON Web Token: starts with `eyJ` (the encoding of
///   `{"`) and has a dot, or holds `eyJ` followed by two dots;
/// - follows `Bearer` or `Basic`, in any case;
/// - follows a name whose value is a secret ([`SECRET_NAMES`]:
///   `authorization`, `token`, `access_token`, `password`, ...);
/// - follows `value` right after such a name, as in a DSP data address
///   (`{"name":"authorization","value":"..."}`).
///
/// The words `Bearer`, `Basic` and `value` themselves stay. A secret
/// with none of these marks before it, or a JSON value of several words,
/// is kept (in part): a partner has no reason to send a token back, and
/// this only catches one that echoes our request.
#[must_use]
pub fn loggable(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    let mut word = String::new();
    // the two words before `word`, as they came
    let mut previous = String::new();
    let mut before_previous = String::new();
    for character in text.chars() {
        if !is_a_word_mark(character) {
            word.push(character);
            continue;
        }
        if !word.is_empty() {
            if is_hidden(&word, &previous, &before_previous) {
                line.push_str(HIDDEN);
            } else {
                line.push_str(&word);
            }
            before_previous = std::mem::take(&mut previous);
            previous = std::mem::take(&mut word);
        }
        if character.is_whitespace() || character.is_control() {
            // one space for each run of white space, none at the start
            if !line.is_empty() && !line.ends_with(' ') {
                line.push(' ');
            }
        } else {
            line.push(character);
        }
    }
    if !word.is_empty() {
        if is_hidden(&word, &previous, &before_previous) {
            line.push_str(HIDDEN);
        } else {
            line.push_str(&word);
        }
    }
    line.trim_end().to_owned()
}

/// Whether `character` ends a word for [`loggable`].
fn is_a_word_mark(character: char) -> bool {
    character.is_whitespace()
        || character.is_control()
        || matches!(
            character,
            '"' | '\''
                | ','
                | ':'
                | ';'
                | '='
                | '?'
                | '&'
                | '['
                | ']'
                | '{'
                | '}'
                | '('
                | ')'
                | '<'
                | '>'
        )
}

/// Whether [`loggable`] leaves out `word`, which follows `previous`,
/// which follows `before_previous` (its doc says when).
fn is_hidden(word: &str, previous: &str, before_previous: &str) -> bool {
    let is_one_of =
        |text: &str, names: &[&str]| names.iter().any(|name| text.eq_ignore_ascii_case(name));
    if is_one_of(word, &AUTHORIZATION_SCHEMES) || word.eq_ignore_ascii_case("value") {
        return false;
    }
    looks_like_a_json_web_token(word)
        || is_one_of(previous, &AUTHORIZATION_SCHEMES)
        || is_one_of(previous, &SECRET_NAMES)
        || (previous.eq_ignore_ascii_case("value") && is_one_of(before_previous, &SECRET_NAMES))
}

/// Whether `word` looks like a JSON Web Token, whole or cut: it starts
/// with `eyJ` and has a dot, or holds `eyJ` followed by two dots.
fn looks_like_a_json_web_token(word: &str) -> bool {
    if word.starts_with("eyJ") && word.contains('.') {
        return true;
    }
    match word.find("eyJ") {
        Some(start) => word[start..].matches('.').count() >= 2,
        None => false,
    }
}

/// `text` without its last word, which may have been cut (a word ends at
/// a mark of [`loggable`]).
fn without_its_last_word(text: &str) -> &str {
    match text.rfind(is_a_word_mark) {
        Some(end) => &text[..end],
        None => "",
    }
}

/// `text` cut to at most `max_bytes`: when it is longer, at the last
/// space before the limit, so no word is cut in two.
fn cut_at_a_word(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let start = &text[..end];
    let kept = match start.rfind(' ') {
        Some(space) => &start[..space],
        None => "",
    };
    kept.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answered_status_is_read_back_from_the_error() {
        let error = format!("HTTP {}", hyper::StatusCode::NOT_FOUND);
        assert_eq!(answered_status(&error), Some(404));
        assert_eq!(answered_status("HTTP 503"), Some(503));
        assert_eq!(answered_status("no answer within 30s"), None);
        assert_eq!(answered_status("HTTP 4040 x"), None);
        assert_eq!(answered_status("HTTP abc"), None);
        assert_eq!(answered_status("HTTP 999 x"), None);
    }

    #[test]
    fn a_body_is_one_line_without_tokens() {
        let body = "{\"reason\": [\"no\nagreement\"],\r\n\t\"token\":\"eyJhbGciOi.eyJzdWIi.c2ln\"} Bearer abc.def";
        assert_eq!(
            loggable(body),
            "{\"reason\": [\"no agreement\"], \"token\":\"[hidden]\"} Bearer [hidden]"
        );
        assert_eq!(loggable("  plain   reason "), "plain reason");
        // a word with `eyJ` inside and one dot stays
        assert_eq!(loggable("keyJar.x"), "keyJar.x");
    }

    /// An echo of our request's header, in any case and form.
    #[test]
    fn the_word_after_bearer_is_hidden_in_any_form() {
        for (body, expected) in [
            ("Bearer eyJhbGciOi.eyJzdWIi.c2ln", "Bearer [hidden]"),
            ("bearer abc", "bearer [hidden]"),
            ("BEARER:abc", "BEARER:[hidden]"),
            (
                "{\"Authorization\":\"Bearer abc\"}",
                "{\"Authorization\":\"Bearer [hidden]\"}",
            ),
            (
                "{\"authorization\": \"opaque-token\"}",
                "{\"authorization\": \"[hidden]\"}",
            ),
            ("Basic dXNlcjpwYXNz", "Basic [hidden]"),
            (
                "?access_token=abc&state=1",
                "?access_token=[hidden]&state=1",
            ),
            ("password=s3cret", "password=[hidden]"),
            // a JWT whose end was cut off: one dot
            ("x eyJhbGciOi.eyJzd", "x [hidden]"),
        ] {
            assert_eq!(loggable(body), expected, "{body}");
        }
    }

    /// A DSP data address names its token `authorization`, in a pair of
    /// `name` and `value` (DSP 2025-1, `EndpointProperty`).
    #[test]
    fn the_value_of_an_endpoint_property_named_authorization_is_hidden() {
        let token = "kq3Zx1y8ZK4n2b0yH5P0kLwVd9mTq7sR6uFj3gHc1Ae";
        let body = format!(
            "{{\"endpointProperties\":[{{\"@type\":\"EndpointProperty\",\"name\":\"authorization\",\"value\":\"{token}\"}},{{\"name\":\"authType\",\"value\":\"bearer\"}}]}}"
        );
        let line = loggable(&body);
        assert!(!line.contains(token), "{line}");
        assert!(line.contains("\"value\":\"[hidden]\""), "{line}");
        assert!(line.contains("\"authType\",\"value\":\"bearer\""), "{line}");
    }

    /// A JSON body gives only the `code` and `reason` of a DSP error;
    /// anything else, such as an echoed data address, is left out.
    #[test]
    fn a_json_refusal_gives_only_its_code_and_reason() {
        let body = br#"{"@type":"TransferError","code":"400","reason":["no agreement","Bearer abc"],"dataAddress":{"endpointProperties":[{"name":"authorization","value":"opaque"}]}}"#;
        assert_eq!(
            loggable_refusal(body, true, 512),
            r#"{"code":"400","reason":["no agreement","Bearer [hidden]"]}"#
        );
        assert_eq!(loggable_refusal(br#"{"other":1}"#, true, 512), "");
        // not JSON: the text, made safe
        assert_eq!(
            loggable_refusal(b"no such\nprocess", true, 512),
            "no such process"
        );
    }

    /// A body cut at the read limit loses its last word, which may be a
    /// token cut in two; the line is cut at a word to its limit.
    #[test]
    fn a_token_at_a_limit_is_never_kept_in_part() {
        // a JWT across the end of what was read: the read was cut
        let read = format!("{} reason eyJhbGciOi", "x".repeat(20));
        assert_eq!(
            loggable_refusal(read.as_bytes(), false, 512),
            format!("{} reason", "x".repeat(20))
        );
        // a JWT across the 512-byte limit of the line: the line is made
        // safe before it is cut, so the JWT is hidden whole
        let body = format!("{} eyJhbGciOi.eyJzdWIi.c2ln tail", "x".repeat(500));
        let line = loggable_refusal(body.as_bytes(), true, 512);
        assert_eq!(line, format!("{} [hidden]", "x".repeat(500)));
        // an opaque word across the limit is not cut in two either
        let body = format!("{} abcdefghijklmnopqrstuvwxyz", "x".repeat(500));
        assert_eq!(
            loggable_refusal(body.as_bytes(), true, 512),
            "x".repeat(500)
        );
        // a long word alone gives nothing rather than half of it
        assert_eq!(loggable_refusal("y".repeat(600).as_bytes(), true, 512), "");
    }

    #[test]
    fn a_body_that_is_not_utf8_is_kept_with_replacement_characters() {
        assert_eq!(
            loggable_refusal(b"bad \xff\xfe byte", true, 512),
            "bad \u{fffd}\u{fffd} byte"
        );
        // cut in the middle of a character: the line is still cut at a
        // word, on a character boundary
        let body = format!("{} {}", "a".repeat(510), "é".repeat(4));
        assert_eq!(
            loggable_refusal(body.as_bytes(), true, 512),
            "a".repeat(510)
        );
    }

    #[test]
    fn the_status_is_still_read_from_a_text_with_a_body() {
        let error = HttpError::StatusWithBody(400, loggable("{\"code\": \"400\"}"));
        assert_eq!(
            error.to_string(),
            "HTTP 400 Bad Request: {\"code\": \"400\"}"
        );
        assert_eq!(answered_status(&error.to_string()), Some(400));
    }
}
