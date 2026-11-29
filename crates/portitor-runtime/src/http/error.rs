// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Why an outbound exchange got no 2xx answer ([`HttpError`]), and how
//! to read the status back from its text ([`answered_status`]).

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
    /// of [`HttpSender`](super::HttpSender) keeps at most
    /// [`REFUSAL_BODY_BYTES`](super::REFUSAL_BODY_BYTES), made
    /// [`loggable`], for the log line of a refused DSP message (TD-76).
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

/// `text`, an answer's body chosen by another participant, made safe for
/// one log line (TD-76): control characters (line breaks, tabs) become
/// spaces, and a word that looks like a token is left out: a JSON Web
/// Token (`eyJ`, the encoding of `{"`, then at least two dots) or the
/// word after `Bearer`. A partner has no reason to send a token back, but
/// one that echoes our request would send ours.
#[must_use]
pub fn loggable(text: &str) -> String {
    let mut words = Vec::new();
    let mut after_bearer = false;
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()) {
        if word.is_empty() {
            continue;
        }
        if after_bearer || looks_like_a_token(word) {
            words.push("[token left out]");
        } else {
            words.push(word);
        }
        after_bearer = word.trim_matches('"').eq_ignore_ascii_case("bearer");
    }
    words.join(" ")
}

/// Whether `word` holds a JSON Web Token: `eyJ` followed by at least two
/// dots.
fn looks_like_a_token(word: &str) -> bool {
    match word.find("eyJ") {
        Some(start) => word[start..].matches('.').count() >= 2,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_is_one_line_without_tokens() {
        let body = "{\"reason\": [\"no\nagreement\"],\r\n\t\"token\":\"eyJhbGciOi.eyJzdWIi.c2ln\"} Bearer abc.def";
        assert_eq!(
            loggable(body),
            "{\"reason\": [\"no agreement\"], [token left out] Bearer [token left out]"
        );
        assert_eq!(loggable("  plain   reason "), "plain reason");
        // a word with `eyJ` but no two dots stays
        assert_eq!(loggable("keyJar.x"), "keyJar.x");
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
