// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The datasets URL against a small HTTP server on a thread of its own:
//! `snapshot` blocks, so a server on the test's own runtime would never
//! get to answer.
#![allow(clippy::unwrap_used)]

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use portitor_runtime::testing::TempDir;
use serde_json::json;

use super::*;

/// What the server does with a request.
#[derive(Clone)]
enum Answer {
    /// Sends these bytes and closes the connection.
    Bytes(Vec<u8>),
    /// Sends these bytes and then nothing, with the connection open.
    Stalls(Vec<u8>),
}

/// The server: its base URL, the next answer, and the requests it got.
struct Server {
    base: String,
    answer: Arc<Mutex<Answer>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start(answer: Answer) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let answer = Arc::new(Mutex::new(answer));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (next, seen) = (Arc::clone(&answer), Arc::clone(&requests));
        // ends with the test process
        std::thread::spawn(move || {
            let mut stalled = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    request.push(byte[0]);
                }
                seen.lock()
                    .unwrap()
                    .push(String::from_utf8(request).unwrap());
                let now = next.lock().unwrap().clone();
                match now {
                    Answer::Bytes(bytes) => {
                        let _ = stream.write_all(&bytes);
                    }
                    Answer::Stalls(bytes) => {
                        let _ = stream.write_all(&bytes);
                        stalled.push(stream);
                    }
                }
            }
        });
        Self {
            base,
            answer,
            requests,
        }
    }

    fn set(&self, answer: Answer) {
        *self.answer.lock().unwrap() = answer;
    }

    /// The last request: its line and its headers.
    fn last_request(&self) -> String {
        self.requests.lock().unwrap().last().unwrap().clone()
    }
}

/// An answer with `status`, extra `headers` (each with its line end) and
/// `body`.
fn answer(status: &str, headers: &str, body: &str) -> Answer {
    let length = body.len();
    let text = format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\n{headers}\r\n{body}");
    Answer::Bytes(text.into_bytes())
}

/// A datasets document with the dataset `id`.
fn document(id: &str) -> String {
    json!({
        "@context": portitor_dsp::CONTEXT, "@id": "urn:c", "@type": "Catalog",
        "participantId": "did:web:p.example", "dataset": [{"@id": id}]
    })
    .to_string()
}

/// The query of every URL below: it must never be shown.
const SECRET_QUERY: &str = "key=query-secret";

fn source(server: &Server, token_file: Option<PathBuf>) -> UrlSource {
    let url = format!("{}/catalog?{SECRET_QUERY}", server.base);
    UrlSource {
        timeout: Duration::from_secs(5),
        ..UrlSource::new(DatasetsUrl::new(&url, token_file, true).unwrap(), true)
    }
}

/// The value of header `name` in `request`.
fn header<'a>(request: &'a str, name: &str) -> Option<&'a str> {
    request.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

#[test]
fn a_complete_answer_is_a_snapshot_of_its_bytes() {
    let body = document("a");
    let server = Server::start(answer("200 OK", "", &body));
    let source = source(&server, None);
    assert_eq!(source.name(), format!("url:{}/catalog", server.base));
    let snapshot = source.snapshot().unwrap();
    assert_eq!(snapshot.entries, [json!({"@id": "a"})]);
    assert_eq!(snapshot.sha256, sha256_hex(body.as_bytes()));
    let request = server.last_request();
    assert!(
        request.starts_with(&format!("GET /catalog?{SECRET_QUERY} HTTP/1.1")),
        "{request}"
    );
    assert_eq!(header(&request, "accept"), Some("application/ld+json"));
    assert_eq!(header(&request, "accept-encoding"), Some("identity"));
    assert_eq!(header(&request, "authorization"), None);
    // other links are no next page
    let links = "link: <https://x.example/next>; rel=\"self\"; title=\"\u{e9}\"\r\n\
                 content-encoding: identity\r\n";
    server.set(answer("200 OK", links, &body));
    assert!(source.snapshot().is_ok());
}

/// The port is synchronous, and the connector calls it from inside its
/// runtime at the start: also on a runtime with one thread it must not
/// wait for itself.
#[tokio::test]
async fn it_can_be_called_from_inside_a_runtime() {
    let server = Server::start(answer("200 OK", "", &document("a")));
    assert!(source(&server, None).snapshot().is_ok());
}

#[test]
fn the_token_is_read_at_each_run_and_never_shown() {
    let folder = TempDir::new("datasets-url-token");
    let file = folder.write("token", "test-only-token-1\n");
    let server = Server::start(answer("200 OK", "", &document("a")));
    let source = source(&server, Some(file.clone()));
    source.snapshot().unwrap();
    let sent = server.last_request();
    assert_eq!(
        header(&sent, "authorization"),
        Some("Bearer test-only-token-1")
    );
    let _ = folder.write("token", "test-only-token-2");
    source.snapshot().unwrap();
    let sent = server.last_request();
    assert_eq!(
        header(&sent, "authorization"),
        Some("Bearer test-only-token-2")
    );

    // no request without the token that was asked for
    let before = server.requests.lock().unwrap().len();
    for wrong in ["", " \n", "two test-only-words", "test-only-\u{e9}\u{7f}"] {
        let _ = folder.write("token", wrong);
        let error = source.snapshot().unwrap_err().0;
        assert!(error.contains("token file"), "{error}");
        assert!(!error.contains("test-only"), "{error}");
    }
    std::fs::remove_file(&file).unwrap();
    let error = source.snapshot().unwrap_err().0;
    assert!(error.contains("cannot read the token file"), "{error}");
    assert_eq!(server.requests.lock().unwrap().len(), before);
}

/// ADR 0041, decision 6: an answer that may not be complete is an error.
#[test]
fn an_answer_that_may_not_be_complete_is_refused() {
    let body = document("a");
    let server = Server::start(answer("200 OK", "", &body));
    let source = source(&server, None);
    let next = "link: <https://x.example/2>; rel=\"next\"\r\n";
    let second = format!("link: <https://x.example/1>; rel=prev\r\n{next}");
    let cut = format!("HTTP/1.1 200 OK\r\ncontent-length: 100000\r\n\r\n{body}");
    let empty = body.replace(r#"[{"@id":"a"}]"#, "[]");
    assert_ne!(empty, body);
    for (now, part) in [
        (answer("204 No Content", "", ""), "HTTP 204"),
        (answer("206 Partial Content", "", &body), "HTTP 206"),
        (
            answer("302 Found", "location: /other\r\n", &body),
            "redirects are not followed",
        ),
        (answer("401 Unauthorized", "", &body), "HTTP 401"),
        (answer("500 Oops", "", &body), "HTTP 500"),
        (answer("200 OK", next, &body), "next page"),
        (answer("200 OK", &second, &body), "next page"),
        (
            answer(
                "200 OK",
                "link: </2>; title=\"\u{e9}\"; rel=next\r\n",
                &body,
            ),
            "next page",
        ),
        (
            answer("200 OK", "content-encoding: gzip\r\n", &body),
            "compressed (Content-Encoding: gzip)",
        ),
        (Answer::Bytes(cut.into_bytes()), "not read to its end"),
        (Answer::Bytes(Vec::new()), "client error"),
        (answer("200 OK", "", &empty), "without datasets"),
        (answer("200 OK", "", "[]"), "is not a DSP Catalog"),
        (answer("200 OK", "", r#"[{"@id": "a"}]"#), "is not a DSP"),
        (answer("200 OK", "", "<html>"), "cannot be read as JSON"),
    ] {
        server.set(now);
        let error = source.snapshot().unwrap_err().0;
        assert!(error.contains(part), "{part}: {error}");
        assert!(
            error.starts_with(&format!("datasets URL {}/catalog", server.base)),
            "{error}"
        );
        assert!(!error.contains("query-secret"), "{error}");
    }
}

#[test]
fn a_late_or_too_large_answer_is_refused() {
    let body = document("a");
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{}",
        body.len(),
        &body[..10]
    );
    let server = Server::start(Answer::Stalls(Vec::new()));
    let short = UrlSource {
        timeout: Duration::from_millis(300),
        ..source(&server, None)
    };
    // no answer at all, and one that stops in the middle of the body
    for stalls in [Vec::new(), head.into_bytes()] {
        server.set(Answer::Stalls(stalls));
        let error = short.snapshot().unwrap_err().0;
        assert!(error.contains("no answer within"), "{error}");
    }
    server.set(answer("200 OK", "", &body));
    let limited = |max_bytes| UrlSource {
        max_bytes,
        ..source(&server, None)
    };
    assert!(limited(body.len()).snapshot().is_ok());
    let error = limited(body.len() - 1).snapshot().unwrap_err().0;
    assert!(error.contains("length limit exceeded"), "{error}");
}

#[test]
fn a_server_that_is_down_is_named_with_the_cause() {
    // a port that was free a moment ago
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/c?{SECRET_QUERY}", free.local_addr().unwrap());
    drop(free);
    let from = DatasetsUrl::new(&url, None, true).unwrap();
    let error = UrlSource::new(from, true).snapshot().unwrap_err().0;
    assert!(error.to_lowercase().contains("refused"), "{error}");
    assert!(!error.contains("query-secret"), "{error}");
}

/// The URL is inside our participant: the request carries our trace
/// context (ADR 0023, section 4), across the thread of the download.
#[test]
fn the_request_carries_our_trace_context() {
    let traced = portitor_runtime::telemetry::testing::trace_on_this_thread();
    let server = Server::start(answer("200 OK", "", &document("a")));
    let harvest = tracing::info_span!(target: "portitor_test", "harvest");
    harvest.in_scope(|| source(&server, None).snapshot().unwrap());
    // a span is collected when it ends
    drop(harvest);
    let spans = traced.spans();
    let named = |name: &str| spans.iter().find(|span| span.name == name).unwrap();
    let (harvest, call) = (named("harvest"), named("GET"));
    assert_eq!(call.parent_span_id, harvest.span_id);
    // `00-<trace id>-<span id>-<flags>`
    let sent = server.last_request();
    let context = header(&sent, "traceparent").unwrap();
    let expected = format!("00-{}-{}-", harvest.trace_id, call.span_id);
    assert!(context.starts_with(&expected), "{context}: {expected}");
}

#[test]
fn a_url_that_cannot_be_used_is_refused_and_a_secret_is_not_shown() {
    for wrong in [
        "http://catalogue.example/secret",
        "ftp://catalogue.example/secret",
        "catalogue.example/secret",
        "https://user:secret@catalogue.example/",
        "https://catalogue.example/#secret",
        "https:///secret",
        "https://:8443/secret",
        // the client would take port 443 for these
        "https://catalogue.example:84433/secret",
        "https://catalogue.example:abc/secret",
        "https://catalogue.example:/secret",
        "https://catalogue.example:0/secret",
        "https://catalogue example/secret",
    ] {
        let error = DatasetsUrl::new(wrong, None, false).unwrap_err();
        assert!(!error.contains("secret"), "{wrong}: {error}");
    }
    for good in [
        "https://catalogue.example",
        "https://catalogue.example:8443/c",
        "https://[2001:db8::1]:8443/c",
        "https://[2001:db8::1]/c",
    ] {
        assert!(DatasetsUrl::new(good, None, false).is_ok(), "{good}");
    }
    let url = "https://catalogue.example/c?key=secret";
    let shown = DatasetsUrl::new(url, None, false).unwrap();
    assert_eq!(shown.shown(), "https://catalogue.example/c");
    assert!(!format!("{shown:?}").contains("secret"), "{shown:?}");
}
