// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The datasets read from a URL of the same organisation (ADR 0041,
//! decisions 3, 4 and 6): `PORTITOR_DATASETS_URL`, with an optional bearer
//! token. The answer is a DSP `Catalog` in JSON-LD (`document.rs`).
//!
//! A run withdraws every dataset that is not in the source, so an answer
//! that may not be complete fails the run: any status but 200 (a redirect
//! is not followed), a next page, a body that is too large, breaks off or
//! comes too late.

use std::path::PathBuf;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{
    ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING, HeaderMap, HeaderValue, LINK,
};
use hyper::{Request, StatusCode, Uri};
use portitor_dcp::bundle::sha256_hex;
use portitor_runtime::http::{https_client, may_name_next_page, outbound_url_allowed};
use portitor_runtime::telemetry::http::{ClientCall, Peer};
use tracing::Instrument as _;
use tracing::instrument::WithSubscriber as _;

use super::document;
use super::source::{DatasetSource, MAX_DATASETS_FILE_BYTES, Snapshot, SourceError};

/// How long one download may take, from sending the request until the
/// whole answer is read: as for a bundle.
pub const DATASETS_URL_TIMEOUT: Duration = portitor_bundle::source::DOWNLOAD_TIMEOUT;

/// Where the datasets are: a checked URL, and the file of the token that
/// goes with the request.
#[derive(Clone, PartialEq, Eq)]
pub struct DatasetsUrl {
    /// The URL as set. Its query may hold a secret: show
    /// [`DatasetsUrl::shown`].
    url: String,
    /// The file with the bearer token (`PORTITOR_DATASETS_URL_TOKEN_FILE`).
    token_file: Option<PathBuf>,
}

impl std::fmt::Debug for DatasetsUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatasetsUrl")
            .field("url", &self.shown())
            .field("token_file", &self.token_file)
            .finish()
    }
}

impl DatasetsUrl {
    /// Checks `url`: `https://` (`http://` too with `allow_http`), a host,
    /// a port that can be read, if any, and no user name, password or
    /// fragment. A query is allowed.
    ///
    /// # Errors
    ///
    /// What is wrong, without the URL, as it may hold a secret.
    pub fn new(url: &str, token_file: Option<PathBuf>, allow_http: bool) -> Result<Self, String> {
        if !has_readable_address(url) || !outbound_url_allowed(url, allow_http) || url.contains('#')
        {
            return Err(
                "must be an https:// URL (http:// only with PORTITOR_ALLOW_HTTP=true) \
                 with a host and, if any, a port from 1 to 65535, and without a user name, \
                 a password or a fragment"
                    .to_owned(),
            );
        }
        Ok(Self {
            url: url.to_owned(),
            token_file,
        })
    }

    /// The URL without its query, for logs and jobs.
    #[must_use]
    pub fn shown(&self) -> &str {
        self.url.split('?').next().unwrap_or_default()
    }

    /// The `Authorization` header, read from the token file now, so that
    /// the token can be replaced without a restart. `None` without a file.
    fn authorization(&self) -> Result<Option<HeaderValue>, String> {
        let Some(file) = &self.token_file else {
            return Ok(None);
        };
        let shown = file.display();
        let text = std::fs::read_to_string(file)
            .map_err(|e| format!("cannot read the token file {shown}: {e}"))?;
        let token = text.trim();
        if token.is_empty() || token.contains(char::is_whitespace) {
            return Err(format!("the token file {shown} must hold one token"));
        }
        // the error says nothing about the token
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| format!("the token file {shown} holds no token that can be sent"))?;
        value.set_sensitive(true);
        Ok(Some(value))
    }
}

/// Whether the URL has a host, and a port only if it is a number that fits.
/// The HTTP client would take the default port for one that does not (a
/// typo such as `:84433`), and send the token to another service.
fn has_readable_address(url: &str) -> bool {
    let Ok(url) = url.parse::<Uri>() else {
        return false;
    };
    let Some(address) = url.authority() else {
        return false;
    };
    let has_no_port = address.as_str() == address.host();
    let has_a_good_port = address.port_u16().is_some_and(|port| port > 0);
    !address.host().is_empty() && (has_no_port || has_a_good_port)
}

/// Adapter: the datasets at a URL, downloaded again at each run.
#[derive(Debug, Clone)]
pub struct UrlSource {
    from: DatasetsUrl,
    allow_http: bool,
    /// [`DATASETS_URL_TIMEOUT`]; shorter in tests.
    timeout: Duration,
    /// [`MAX_DATASETS_FILE_BYTES`]; smaller in tests.
    max_bytes: usize,
}

impl UrlSource {
    /// Reads `from` at each run.
    #[must_use]
    pub fn new(from: DatasetsUrl, allow_http: bool) -> Self {
        Self {
            from,
            allow_http,
            timeout: DATASETS_URL_TIMEOUT,
            // the limit fits in a `usize` on every platform we build for
            max_bytes: usize::try_from(MAX_DATASETS_FILE_BYTES).unwrap_or(usize::MAX),
        }
    }

    /// Downloads the document and waits for it. Blocking, as the port is:
    /// a run is blocking work, and the first one happens inside the start.
    ///
    /// The download runs on a thread of its own with its own small Tokio
    /// runtime. So it works wherever the run is called from: a blocking
    /// call on a thread of the program's runtime could otherwise wait for
    /// work that only this thread would do.
    fn download(&self) -> Result<Bytes, String> {
        let authorization = self.from.authorization()?;
        // the span and the log of the caller go to the other thread
        let work = self
            .get(authorization)
            .in_current_span()
            .with_current_subscriber();
        let on_its_thread = move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("cannot start the download: {e}"))?;
            let answer = runtime.block_on(work);
            // do not wait for a name lookup that is still going on
            runtime.shutdown_background();
            answer
        };
        // `scope` lets the thread borrow `self`: it ends before `scope` does
        std::thread::scope(|scope| {
            let thread = std::thread::Builder::new()
                .name("datasets-url".to_owned())
                .spawn_scoped(scope, on_its_thread)
                .map_err(|e| format!("cannot start the download: {e}"))?;
            match thread.join() {
                Ok(answer) => answer,
                Err(_panic) => Err("the download stopped unexpectedly".to_owned()),
            }
        })
    }

    /// GETs the document within the time limit. The URL is inside our
    /// participant, so the request carries our trace context (ADR 0023,
    /// section 4).
    async fn get(&self, authorization: Option<HeaderValue>) -> Result<Bytes, String> {
        // made for each run: it belongs to the runtime of this download,
        // and it reads the CA certificates again
        let (client, has_ca_certificates) = https_client(self.allow_http)?;
        let is_https = self.from.url.to_ascii_lowercase().starts_with("https://");
        if is_https && !has_ca_certificates {
            return Err(
                "no CA certificates to verify the host; mount the system bundle".to_owned(),
            );
        }
        let mut request = Request::get(&self.from.url)
            .header(ACCEPT, "application/ld+json")
            // this client does not decompress
            .header(ACCEPT_ENCODING, "identity")
            .body(Full::new(Bytes::new()))
            .map_err(|e| e.to_string())?;
        if let Some(value) = authorization {
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        let mut call = ClientCall::start(&mut request, Peer::Own);
        let span = call.span().clone();
        // not started until it is awaited, inside `timeout`, which drops
        // it when the time is up
        let exchange = async {
            let response = client.request(request).await.map_err(|e| with_causes(&e))?;
            call.answered(response.status().as_u16());
            check_complete(response.status(), response.headers())?;
            let body = Limited::new(response.into_body(), self.max_bytes);
            match body.collect().await {
                Ok(collected) => Ok(collected.to_bytes()),
                Err(e) => {
                    call.body_not_read();
                    Err(format!("the answer was not read to its end: {e}"))
                }
            }
        }
        .instrument(span);
        // the outer result is the time limit's, the inner one the
        // exchange's own
        if let Ok(answer) = tokio::time::timeout(self.timeout, exchange).await {
            call.end();
            answer
        } else {
            call.end_timed_out();
            Err(format!("no answer within {}s", self.timeout.as_secs()))
        }
    }
}

/// Refuses an answer whose status or headers say that it is not the whole
/// document, or that it is compressed: that needs its own text, as the
/// bytes would only be "not JSON".
fn check_complete(status: StatusCode, headers: &HeaderMap) -> Result<(), String> {
    if status.is_redirection() {
        return Err(format!(
            "HTTP {status}; redirects are not followed, set the final URL"
        ));
    }
    if status != StatusCode::OK {
        return Err(format!("HTTP {status}"));
    }
    for value in headers.get_all(CONTENT_ENCODING) {
        if !value.as_bytes().eq_ignore_ascii_case(b"identity") {
            return Err(format!(
                "the answer is compressed (Content-Encoding: {}); serve it uncompressed",
                String::from_utf8_lossy(value.as_bytes())
            ));
        }
    }
    for value in headers.get_all(LINK) {
        // a title may hold other characters than ASCII; what is looked for
        // is ASCII only
        if may_name_next_page(&String::from_utf8_lossy(value.as_bytes())) {
            return Err(
                "the answer has a Link header with a next page; the whole catalog must come in one answer"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

/// The error with its causes: hyper's own text is only `client error
/// (Connect)`. Neither names the URL.
fn with_causes(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(inner) = cause {
        text = format!("{text}: {inner}");
        cause = inner.source();
    }
    text
}

impl DatasetSource for UrlSource {
    fn name(&self) -> String {
        format!("url:{}", self.from.shown())
    }

    fn snapshot(&self) -> Result<Snapshot, SourceError> {
        let shown = self.from.shown();
        let raw = self
            .download()
            .map_err(|why| SourceError(format!("datasets URL {shown}: {why}")))?;
        let entries = document::read_catalog(&raw)
            .map_err(|why| SourceError(format!("datasets URL {shown} {why}")))?;
        Ok(Snapshot {
            sha256: sha256_hex(&raw),
            entries,
        })
    }
}

#[cfg(test)]
mod tests;
