// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The outbound HTTP client: the [`Sender`] port, its adapter
//! [`HttpSender`] for messages to other participants, and the rules for
//! which URLs a Portitor process may call: [`outbound_url_allowed`] for
//! the URL, and the block on internal addresses for the address a
//! partner-chosen URL leads to ([`HttpSender::for_partner_urls`], module
//! [`connect`]; R-17).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::Full;
/// The bytes of a body: cheap to hand on, as they are shared, not copied.
pub use hyper::body::Bytes;
use hyper::body::Incoming;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::Value;

use tracing::Instrument as _;

use crate::BoxFuture;
use crate::internal_addresses::InternalAddresses;
use crate::telemetry::http::{ClientCall, Peer};

pub mod connect;
use connect::CheckedConnector;
mod error;
pub use error::{HttpError, answered_status, asks_to_try_later, loggable, loggable_refusal};

/// The most bytes of a refusal's body kept in a
/// [`HttpError::StatusWithBody`]: enough for a reason, small enough for a
/// log line and a database row.
pub const ERROR_BODY_BYTES: usize = 2 * 1024;

/// The most bytes of a refusal's body that [`Sender::post_authorized`]
/// of [`HttpSender`] keeps in its error text: enough for the `code` and
/// `reason` of a DSP error, short enough for one log line (TD-76).
pub const REFUSAL_BODY_BYTES: usize = 512;

/// Port: sends a message to a counter-party and waits for its HTTP 2xx.
/// Each method returns, later ([`BoxFuture`]), the counter-party's JSON
/// answer (`Value::Null` if it sent none or no JSON), or why the request
/// failed.
pub trait Sender: Send + Sync {
    /// POSTs `body` as JSON to `url`.
    fn post<'a>(&'a self, url: &'a str, body: &'a Value) -> BoxFuture<'a, Result<Value, String>>;

    /// GETs `url`, for example a counter-party's negotiation state. The
    /// default implementation always fails: a sender that cannot read
    /// (a test fake) then never makes a failed message look delivered.
    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { Err(format!("cannot read {url}")) })
    }

    /// Like [`Sender::post`], with the header `Authorization:
    /// <authorization>` (a DSP request carries the caller's DCP token,
    /// ADR 0016). The default leaves the header out (`_authorization`
    /// is not used): only senders that do
    /// not speak HTTP (test fakes) keep it; [`HttpSender`] sends it.
    fn post_authorized<'a>(
        &'a self,
        url: &'a str,
        body: &'a Value,
        _authorization: &'a str,
    ) -> BoxFuture<'a, Result<Value, String>> {
        self.post(url, body)
    }

    /// Like [`Sender::get`], with the header `Authorization:
    /// <authorization>`. The default leaves the header out, as
    /// [`Sender::post_authorized`] does.
    fn get_authorized<'a>(
        &'a self,
        url: &'a str,
        _authorization: &'a str,
    ) -> BoxFuture<'a, Result<Value, String>> {
        self.get(url)
    }

    /// Like [`Sender::post_authorized`], for an answer that may be large
    /// (a provider's catalog): the answer is read up to `limits.max_bytes`
    /// within `limits.timeout` and returned as it came, with its `Link`
    /// headers, and the error keeps its kind ([`HttpError`]). The default
    /// implementation always fails (`_body` and the other arguments are
    /// not used): a sender that cannot read a large answer (a test fake)
    /// says so.
    fn post_authorized_within<'a>(
        &'a self,
        url: &'a str,
        _body: &'a Value,
        _authorization: &'a str,
        _limits: AnswerLimits,
    ) -> BoxFuture<'a, Result<RawAnswer, HttpError>> {
        Box::pin(async move { Err(cannot_read_large_answers(url)) })
    }

    /// Like [`Sender::get_authorized`], for an answer that may be large:
    /// see [`Sender::post_authorized_within`].
    fn get_authorized_within<'a>(
        &'a self,
        url: &'a str,
        _authorization: &'a str,
        _limits: AnswerLimits,
    ) -> BoxFuture<'a, Result<RawAnswer, HttpError>> {
        Box::pin(async move { Err(cannot_read_large_answers(url)) })
    }
}

/// The error of the [`Sender`] default methods for large answers.
fn cannot_read_large_answers(url: &str) -> HttpError {
    HttpError::NotSent(format!("this sender cannot read a large answer from {url}"))
}

/// How much of a 2xx answer [`Sender::post_authorized_within`] and
/// [`Sender::get_authorized_within`] read, and how long they wait. The
/// caller chooses both, so each use states its own limit; every other
/// call of [`HttpSender`] keeps [`MAX_ANSWER`] and [`SEND_TIMEOUT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnswerLimits {
    /// The largest answer read, in bytes. A larger one is an
    /// [`HttpError::BadAnswer`].
    pub max_bytes: usize,
    /// How long to wait for the whole answer.
    pub timeout: Duration,
}

/// A 2xx answer as it came: the bytes of its body, not parsed, and the
/// values of its `Link` headers (RFC 8288). DSP 2025-1 uses `Link` for
/// catalog pages ("Catalog HTTPS Binding", "Pagination").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawAnswer {
    /// The body.
    pub body: Bytes,
    /// Each `Link` header's value, in the order received; empty without
    /// one. A value that is not visible ASCII is left out.
    pub links: Vec<String>,
}

/// How long one request of [`HttpSender`] may take, from sending until
/// the whole answer is read: a POST or GET to a counter-party, a token
/// request to the STS, a DID document or status list fetch.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest answer read from a counter-party. A `ContractNegotiation`
/// is well under 1 KiB; the limit stops a counter-party from making the
/// connector buffer an unbounded body. A call that expects more (a
/// provider's catalog) states its own limit ([`AnswerLimits`]).
const MAX_ANSWER: usize = 64 * 1024;

/// The hyper client every binary uses: rustls, HTTP/1, and TCP through
/// [`CheckedConnector`] (the rule for internal addresses, off unless the
/// client was made for partner-chosen URLs).
pub type HttpsClient = Client<hyper_rustls::HttpsConnector<CheckedConnector>, Full<Bytes>>;

/// Adapter: HTTP(S) client. TLS uses rustls with the ring provider and the
/// system's CA certificates.
#[derive(Clone)]
pub struct HttpSender {
    client: HttpsClient,
    allow_http: bool,
    has_ca_certificates: bool,
    /// Who the requests go to (what is recorded, and whether our trace
    /// context is sent).
    peer: Peer,
    /// Whether each request gets a span and a duration measure.
    observed: bool,
}

impl std::fmt::Debug for HttpSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpSender")
            .field("allow_http", &self.allow_http)
            .field("has_ca_certificates", &self.has_ca_certificates)
            .field("peer", &self.peer)
            .field("observed", &self.observed)
            .finish_non_exhaustive()
    }
}

impl HttpSender {
    /// Builds the client for URLs the operator chose (its own STS, a
    /// Gaia-X compliance service, a provider named in the management
    /// API): the block on internal addresses does not apply. For URLs a
    /// partner chose, use [`HttpSender::for_partner_urls`]. Plain `http://`
    /// targets are refused unless `allow_http` (development and
    /// conformance tests only).
    ///
    /// Without the system's CA certificates (the release image has none
    /// unless the operator mounts them) the client still starts, so the
    /// catalog keeps working, but every `https://` send fails with an error
    /// that says why.
    ///
    /// # Errors
    ///
    /// The ring provider supports no safe TLS version (does not happen with
    /// the rustls versions in `Cargo.lock`).
    pub fn for_operator_urls(allow_http: bool) -> Result<Self, String> {
        // the default rule is off: no address is refused
        Self::build(allow_http, &InternalAddresses::default())
    }

    /// Like [`HttpSender::for_operator_urls`], for URLs a partner chose (a
    /// consumer's callback address, a caller's DID document and credential
    /// service, a status list, a holder's credential service): each call
    /// connects only to an address that `internal_addresses` allows
    /// (`PORTITOR_BLOCK_INTERNAL_ADDRESSES`, R-17). A refused call is an
    /// [`HttpError::NotSent`] that names the setting that would allow it.
    ///
    /// # Errors
    ///
    /// As [`HttpSender::for_operator_urls`].
    pub fn for_partner_urls(
        allow_http: bool,
        internal_addresses: &InternalAddresses,
    ) -> Result<Self, String> {
        Self::build(allow_http, internal_addresses)
    }

    /// The sender of both constructors, with the rule for internal
    /// addresses it is given.
    fn build(allow_http: bool, internal_addresses: &InternalAddresses) -> Result<Self, String> {
        let (connector, has_ca_certificates) =
            https_connector(allow_http, None, internal_addresses.clone(), None)?;
        Ok(Self::with_connector(
            connector,
            allow_http,
            has_ca_certificates,
        ))
    }

    /// Like [`HttpSender::for_operator_urls`], for one service whose TLS
    /// certificate chains to a CA of the PEM file `ca_file`, and only to
    /// those CAs (not the system's): a key store such as `OpenBao` with
    /// a private CA (`PORTITOR_OPENBAO_CA_FILE`, ADR 0033).
    ///
    /// # Errors
    ///
    /// `ca_file` cannot be read or holds no certificate.
    pub fn for_operator_url_with_ca_file(allow_http: bool, ca_file: &Path) -> Result<Self, String> {
        let (connector, has_ca_certificates) = https_connector(
            allow_http,
            None,
            InternalAddresses::default(),
            Some(ca_file),
        )?;
        Ok(Self::with_connector(
            connector,
            allow_http,
            has_ca_certificates,
        ))
    }

    /// The sender on `connector`.
    fn with_connector(
        connector: hyper_rustls::HttpsConnector<CheckedConnector>,
        allow_http: bool,
        has_ca_certificates: bool,
    ) -> Self {
        let client = Client::builder(TokioExecutor::new()).build(connector);
        Self {
            client,
            allow_http,
            has_ca_certificates,
            peer: Peer::Other,
            observed: true,
        }
    }

    /// This sender for a service inside our participant ([`Peer::Own`]):
    /// our W3C trace context (`traceparent`) goes with every request, so
    /// the other side's spans join our trace, and the measures name the
    /// server. Only for a sender whose calls stay inside our participant,
    /// such as the connector's client of its own STS (ADR 0023, section
    /// 4); never for one that calls other participants.
    #[must_use]
    pub fn for_own_service(self) -> Self {
        Self {
            peer: Peer::Own,
            ..self
        }
    }

    /// This sender without spans, measures or trace context
    /// ([`ClientCall::unobserved`]): for readiness checks, which run
    /// every few seconds and are not part of any request.
    #[must_use]
    pub fn unobserved(self) -> Self {
        Self {
            observed: false,
            ..self
        }
    }
}

/// An HTTP client on rustls with the ring provider and the system's CA
/// certificates, and whether those certificates were found. Plain
/// `http://` is refused unless `allow_http`.
///
/// # Errors
///
/// The ring provider supports no safe TLS version (does not happen with
/// the rustls versions in `Cargo.lock`).
pub fn https_client(allow_http: bool) -> Result<(HttpsClient, bool), String> {
    // operator-chosen URLs only (data sources, object storage, the bundle,
    // OTLP): the block on internal addresses is off
    let (connector, has_ca_certificates) =
        https_connector(allow_http, None, InternalAddresses::default(), None)?;
    let client = Client::builder(TokioExecutor::new()).build(connector);
    Ok((client, has_ca_certificates))
}

/// The largest read buffer of [`https_client_for_streams`]: 64 KiB.
/// hyper's own default lets a connection's read buffer grow to about
/// 408 KiB (`8192 + 4096 * 100` bytes) while a fast source sends, and a
/// pull holds that buffer for as long as it runs (TD-45,
/// `docs/BENCHMARKS.md`). It also bounds the size of an answer's headers.
pub const STREAM_READ_BUFFER_BYTES: usize = 64 * 1024;

/// Like [`https_client`], for bodies that are passed on as they arrive
/// (the data plane's sources and object storage): each connection reads
/// at most [`STREAM_READ_BUFFER_BYTES`] at once (TD-45).
///
/// # Errors
///
/// As [`https_client`].
pub fn https_client_for_streams(allow_http: bool) -> Result<(HttpsClient, bool), String> {
    let (connector, has_ca_certificates) =
        https_connector(allow_http, None, InternalAddresses::default(), None)?;
    let client = Client::builder(TokioExecutor::new())
        .http1_max_buf_size(STREAM_READ_BUFFER_BYTES)
        .build(connector);
    Ok((client, has_ca_certificates))
}

/// The client of [`https_streaming_client`]: like [`HttpsClient`], with a
/// request body that is streamed (any `axum` body), for uploads of
/// unknown length.
pub type StreamingHttpsClient =
    Client<hyper_rustls::HttpsConnector<CheckedConnector>, axum::body::Body>;

/// How long [`https_streaming_client`] waits for a connection to open.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Like [`https_client`], for requests whose body is streamed as it is
/// read rather than held whole: the connector's push of a dataset to a
/// consumer (ADR 0027). The consumer chose the push endpoint, so each
/// connection goes only to an address that `internal_addresses` allows
/// (R-17). A connection must open within [`CONNECT_TIMEOUT`]; the caller
/// limits the rest.
///
/// # Errors
///
/// As [`https_client`].
pub fn https_streaming_client(
    allow_http: bool,
    internal_addresses: &InternalAddresses,
) -> Result<StreamingHttpsClient, String> {
    let (connector, _) = https_connector(
        allow_http,
        Some(CONNECT_TIMEOUT),
        internal_addresses.clone(),
        None,
    )?;
    Ok(Client::builder(TokioExecutor::new()).build(connector))
}

/// The TLS connector of every client, and whether CA certificates were
/// found. `connect_timeout`: how long a connection may take to open;
/// `None` waits as long as the system does. `internal_addresses`: the
/// rule each connection's address must pass. `ca_file`: a PEM file whose
/// CAs are the only ones trusted; `None` for the system's CA
/// certificates.
fn https_connector(
    allow_http: bool,
    connect_timeout: Option<Duration>,
    internal_addresses: InternalAddresses,
    ca_file: Option<&Path>,
) -> Result<(hyper_rustls::HttpsConnector<CheckedConnector>, bool), String> {
    let provider = crate::tls::ring_provider();
    let builder = match ca_file {
        Some(file) => {
            let tls = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
                .with_safe_default_protocol_versions()
                .map_err(|e| e.to_string())?
                .with_root_certificates(roots_of_file(file)?)
                .with_no_client_auth();
            Ok(hyper_rustls::HttpsConnectorBuilder::new().with_tls_config(tls))
        }
        None => hyper_rustls::HttpsConnectorBuilder::new()
            .with_provider_and_native_roots(Arc::clone(&provider)),
    };
    let (https, has_ca_certificates) = match builder {
        Ok(b) => (b, true),
        Err(e) => {
            tracing::warn!(error = %e, "no CA certificates: https calls will fail");
            let tls = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| e.to_string())?
                .with_root_certificates(rustls::RootCertStore::empty())
                .with_no_client_auth();
            (
                hyper_rustls::HttpsConnectorBuilder::new().with_tls_config(tls),
                false,
            )
        }
    };
    // what `build()` makes, with the time limit and the rule
    let http = CheckedConnector::new(internal_addresses, connect_timeout);
    let connector = if allow_http {
        https.https_or_http().enable_http1().wrap_connector(http)
    } else {
        https.https_only().enable_http1().wrap_connector(http)
    };
    Ok((connector, has_ca_certificates))
}

/// The CA certificates of the PEM file `file`.
///
/// # Errors
/// The file cannot be read, is not PEM, or holds no certificate.
fn roots_of_file(file: &Path) -> Result<rustls::RootCertStore, String> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject as _;
    let name = file.display();
    let certificates = CertificateDer::pem_file_iter(file)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| format!("{name}: {e}"))?;
    if certificates.is_empty() {
        return Err(format!("{name} holds no certificate"));
    }
    let mut roots = rustls::RootCertStore::empty();
    for certificate in certificates {
        roots.add(certificate).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(roots)
}

impl Sender for HttpSender {
    fn post<'a>(&'a self, url: &'a str, body: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { self.json(json_post(url, body, None)?, url).await })
    }

    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { self.json(json_get(url, None)?, url).await })
    }

    fn post_authorized<'a>(
        &'a self,
        url: &'a str,
        body: &'a Value,
        authorization: &'a str,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let request = json_post(url, body, Some(authorization))?;
            self.json_keeping_refusal(request, url).await
        })
    }

    fn get_authorized<'a>(
        &'a self,
        url: &'a str,
        authorization: &'a str,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { self.json(json_get(url, Some(authorization))?, url).await })
    }

    fn post_authorized_within<'a>(
        &'a self,
        url: &'a str,
        body: &'a Value,
        authorization: &'a str,
        limits: AnswerLimits,
    ) -> BoxFuture<'a, Result<RawAnswer, HttpError>> {
        Box::pin(async move {
            let request = json_post(url, body, Some(authorization)).map_err(HttpError::NotSent)?;
            self.raw_answer(url, request, limits).await
        })
    }

    fn get_authorized_within<'a>(
        &'a self,
        url: &'a str,
        authorization: &'a str,
        limits: AnswerLimits,
    ) -> BoxFuture<'a, Result<RawAnswer, HttpError>> {
        Box::pin(async move {
            let request = json_get(url, Some(authorization)).map_err(HttpError::NotSent)?;
            self.raw_answer(url, request, limits).await
        })
    }
}

/// A POST of `body` as JSON, with an `Authorization` header if given.
fn json_post(
    url: &str,
    body: &Value,
    authorization: Option<&str>,
) -> Result<hyper::Request<Full<Bytes>>, String> {
    let bytes = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let mut builder =
        hyper::Request::post(url).header(hyper::header::CONTENT_TYPE, "application/json");
    if let Some(value) = authorization {
        builder = builder.header(hyper::header::AUTHORIZATION, value);
    }
    builder
        .body(Full::new(Bytes::from(bytes)))
        .map_err(|e| e.to_string())
}

/// A GET that asks for JSON, with an `Authorization` header if given.
fn json_get(url: &str, authorization: Option<&str>) -> Result<hyper::Request<Full<Bytes>>, String> {
    let mut builder = hyper::Request::get(url).header(hyper::header::ACCEPT, "application/json");
    if let Some(value) = authorization {
        builder = builder.header(hyper::header::AUTHORIZATION, value);
    }
    builder
        .body(Full::new(Bytes::new()))
        .map_err(|e| e.to_string())
}

impl HttpSender {
    /// POSTs `form`, already encoded as `application/x-www-form-urlencoded`
    /// (for example a token request to a Secure Token Service), and reads
    /// the JSON answer.
    ///
    /// # Errors
    ///
    /// The URL is not allowed, the request failed, or the answer is not
    /// HTTP 2xx.
    pub async fn post_form(&self, url: &str, form: String) -> Result<Value, String> {
        let request = hyper::Request::post(url)
            .header(
                hyper::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .header(hyper::header::ACCEPT, "application/json")
            .body(Full::new(Bytes::from(form)))
            .map_err(|e| e.to_string())?;
        self.json(request, url).await
    }

    /// POSTs `body` as JSON with the header `Authorization:
    /// <authorization>`, and returns the answer's `Location` header, if
    /// any. A DCP issuer answers a credential request with `201 Created`
    /// and the `Location` of the request status (DCP v1.0.1, section 6.4).
    ///
    /// # Errors
    ///
    /// The URL is not allowed ([`HttpError::NotSent`]), the request failed
    /// ([`HttpError::NoAnswer`]), or the answer is not HTTP 2xx
    /// ([`HttpError::Status`]).
    pub async fn post_for_location(
        &self,
        url: &str,
        body: &Value,
        authorization: &str,
    ) -> Result<Option<String>, HttpError> {
        let request = json_post(url, body, Some(authorization)).map_err(HttpError::NotSent)?;
        let (headers, _body) = self.call_with_headers(url, request, MAX_ANSWER).await?;
        let location = headers
            .get(hyper::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        Ok(location)
    }

    /// GETs `url` asking for the media type `accept`, and returns the
    /// answer as text, read up to `max_bytes` (for example a status list
    /// credential as a JWT, `application/vc+jwt`).
    ///
    /// # Errors
    ///
    /// The URL is not allowed, the request failed, the answer is not HTTP
    /// 2xx, larger than `max_bytes`, or not UTF-8. [`HttpError::is_temporary`]
    /// tells whether trying again later may help.
    pub async fn get_text(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
    ) -> Result<String, HttpError> {
        let request = hyper::Request::get(url)
            .header(hyper::header::ACCEPT, accept)
            .body(Full::new(Bytes::new()))
            .map_err(|e| HttpError::NotSent(e.to_string()))?;
        let bytes = self.call(url, request, max_bytes).await?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| HttpError::BadAnswer("the answer is not UTF-8 text".to_owned()))
    }

    /// GETs `url` asking for JSON, and reads the answer as
    /// [`Sender::get`] does, but keeps the error's kind: a caller that
    /// must tell a temporary failure from a refusal
    /// ([`HttpError::is_temporary`]) uses this.
    ///
    /// # Errors
    ///
    /// As [`HttpSender::get_text`].
    pub async fn get_json(&self, url: &str) -> Result<Value, HttpError> {
        let request = json_get(url, None).map_err(HttpError::NotSent)?;
        self.json_answer(request, url).await
    }

    /// Like [`Sender::post_authorized`], but keeps the error's kind, as
    /// [`HttpSender::get_json`] does.
    ///
    /// # Errors
    ///
    /// As [`HttpSender::get_text`].
    pub async fn post_json_authorized(
        &self,
        url: &str,
        body: &Value,
        authorization: &str,
    ) -> Result<Value, HttpError> {
        let request = json_post(url, body, Some(authorization)).map_err(HttpError::NotSent)?;
        self.json_answer(request, url).await
    }

    /// POSTs `body` (text, for example a `vp+jwt`) with the media type
    /// `content_type`, and returns the answer as text, read up to
    /// `max_bytes`, waiting at most `timeout` for it. For services slower
    /// than a participant, such as a Gaia-X compliance service, which
    /// fetches documents itself before it answers.
    ///
    /// # Errors
    ///
    /// The URL is not allowed ([`HttpError::NotSent`]), the request failed
    /// ([`HttpError::NoAnswer`]), the answer is too large or not text
    /// ([`HttpError::BadAnswer`]), or the answer is not HTTP 2xx
    /// ([`HttpError::StatusWithBody`], with the start of the answer).
    /// Redirects are not followed: a `3xx` is a status error.
    pub async fn post_text(
        &self,
        url: &str,
        content_type: &str,
        body: String,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<String, HttpError> {
        let request = hyper::Request::post(url)
            .header(hyper::header::CONTENT_TYPE, content_type)
            .body(Full::new(Bytes::from(body)))
            .map_err(|e| HttpError::NotSent(e.to_string()))?;
        let limits = Limits {
            max_bytes,
            timeout,
            refusal_body: RefusalBody::Start(ERROR_BODY_BYTES),
        };
        let (_headers, bytes) = self.call_within(url, request, limits).await?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| HttpError::BadAnswer("the answer is not UTF-8 text".to_owned()))
    }

    /// Sends `request` and returns the 2xx answer as it came, read within
    /// `limits`. A refusal keeps the start of its body (at most
    /// [`ERROR_BODY_BYTES`]): a DSP error says there why.
    async fn raw_answer(
        &self,
        url: &str,
        request: hyper::Request<Full<Bytes>>,
        limits: AnswerLimits,
    ) -> Result<RawAnswer, HttpError> {
        let limits = Limits {
            max_bytes: limits.max_bytes,
            timeout: limits.timeout,
            refusal_body: RefusalBody::Start(ERROR_BODY_BYTES),
        };
        let (headers, body) = self.call_within(url, request, limits).await?;
        let mut links = Vec::new();
        for value in headers.get_all(hyper::header::LINK) {
            // `to_str` fails for a value that is not visible ASCII
            if let Ok(text) = value.to_str() {
                links.push(text.to_owned());
            }
        }
        Ok(RawAnswer { body, links })
    }

    /// Like [`HttpSender::json_answer`], with the error as text, as the
    /// [`Sender`] port carries it.
    async fn json(&self, request: hyper::Request<Full<Bytes>>, url: &str) -> Result<Value, String> {
        self.json_answer(request, url)
            .await
            .map_err(|e| e.to_string())
    }

    /// Like [`HttpSender::json`], but a refusal keeps what its body says
    /// ([`RefusalBody::ForTheLog`]: a DSP error's `code` and `reason`, at
    /// most [`REFUSAL_BODY_BYTES`], made safe for a log line by
    /// [`loggable_refusal`]): the reason a partner gives for refusing a
    /// message of ours, which the caller logs (TD-76). The text still
    /// starts with the status (`HTTP 400 Bad Request: ...`), as
    /// [`answered_status`] reads it.
    async fn json_keeping_refusal(
        &self,
        request: hyper::Request<Full<Bytes>>,
        url: &str,
    ) -> Result<Value, String> {
        let limits = Limits {
            max_bytes: MAX_ANSWER,
            timeout: SEND_TIMEOUT,
            refusal_body: RefusalBody::ForTheLog,
        };
        match self.call_within(url, request, limits).await {
            Ok((_headers, bytes)) => Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null)),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Sends `request` and reads the answer as JSON (`Value::Null` when it
    /// is empty or not JSON), up to [`MAX_ANSWER`] bytes.
    async fn json_answer(
        &self,
        request: hyper::Request<Full<Bytes>>,
        url: &str,
    ) -> Result<Value, HttpError> {
        let bytes = self.call(url, request, MAX_ANSWER).await?;
        Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn call(
        &self,
        url: &str,
        request: hyper::Request<Full<Bytes>>,
        max_bytes: usize,
    ) -> Result<Bytes, HttpError> {
        let (_headers, body) = self.call_with_headers(url, request, max_bytes).await?;
        Ok(body)
    }

    /// Like [`HttpSender::call`], and returns the answer's headers too.
    async fn call_with_headers(
        &self,
        url: &str,
        request: hyper::Request<Full<Bytes>>,
        max_bytes: usize,
    ) -> Result<(hyper::HeaderMap, Bytes), HttpError> {
        let limits = Limits {
            max_bytes,
            timeout: SEND_TIMEOUT,
            refusal_body: RefusalBody::Skip,
        };
        self.call_within(url, request, limits).await
    }

    /// Like [`HttpSender::call_with_headers`], within `limits`. Each call
    /// that is sent gets a span and a duration measure ([`ClientCall`]).
    async fn call_within(
        &self,
        url: &str,
        mut request: hyper::Request<Full<Bytes>>,
        limits: Limits,
    ) -> Result<(hyper::HeaderMap, Bytes), HttpError> {
        let Limits { timeout, .. } = limits;
        // the text names callbacks, the first use of this rule; it now
        // covers every outbound URL, and tests look for this text
        if !outbound_url_allowed(url, self.allow_http) {
            return Err(HttpError::NotSent(format!("refused callback URL {url}")));
        }
        if !self.has_ca_certificates && url.to_ascii_lowercase().starts_with("https://") {
            return Err(HttpError::NotSent(
                "no CA certificates to verify the counter-party; mount the system bundle"
                    .to_owned(),
            ));
        }
        let mut call = if self.observed {
            ClientCall::start(&mut request, self.peer)
        } else {
            ClientCall::unobserved()
        };
        let span = call.span().clone();
        // `exchange` borrows `call` (`&mut call`) until it is done or
        // dropped; `timeout` drops it when the time is up, so `call` can
        // be ended in both branches below
        let exchange = self
            .exchange(request, limits, &mut call)
            .instrument(span.clone());
        // `timeout` gives an error only when the time is up; when the
        // exchange finished in time, `answer` is its own result, which may
        // be an error too
        let Ok(answer) = tokio::time::timeout(timeout, exchange).await else {
            call.end_timed_out();
            return Err(HttpError::NoAnswer(format!(
                "no answer within {}s",
                timeout.as_secs()
            )));
        };
        let answer = match answer {
            Ok(Exchanged::Answer(headers, body)) => Ok((headers, body)),
            // the status came in time: it stays the answer, whatever its
            // body does, so the body is read with its own bound
            // ([`REFUSAL_READ_TIME`]), outside `timeout`
            Ok(Exchanged::Refusal(response)) => Err(refusal(response, limits.refusal_body)
                .instrument(span)
                .await),
            Err(error) => Err(error),
        };
        call.end();
        answer
    }

    /// Sends `request` and reads a 2xx answer within `limits`; records the
    /// answer's status in `call`. Any other answer is returned unread
    /// ([`Exchanged::Refusal`]).
    async fn exchange(
        &self,
        request: hyper::Request<Full<Bytes>>,
        limits: Limits,
        call: &mut ClientCall,
    ) -> Result<Exchanged, HttpError> {
        use http_body_util::BodyExt as _;
        let response = self.client.request(request).await.map_err(|e| {
            // a refused internal address is not sent, and would be refused
            // again: not a missing answer to try again later
            match connect::refusal_in(&e) {
                Some(refused) => HttpError::NotSent(refused.to_string()),
                None => HttpError::NoAnswer(e.to_string()),
            }
        })?;
        let status = response.status();
        call.answered(status.as_u16());
        if !status.is_success() {
            return Ok(Exchanged::Refusal(response));
        }
        // read at most max_bytes: the counter-party controls the size
        let (parts, body) = response.into_parts();
        let body = match http_body_util::Limited::new(body, limits.max_bytes)
            .collect()
            .await
        {
            Ok(collected) => collected.to_bytes(),
            Err(e) => {
                // a 2xx status without its body is a failed call
                call.body_not_read();
                let reason = format!("answer not read: {e}");
                // too large: the same answer would come again; otherwise
                // the answer broke off, which may not happen next time
                if e.is::<http_body_util::LengthLimitError>() {
                    return Err(HttpError::BadAnswer(reason));
                }
                return Err(HttpError::NoAnswer(reason));
            }
        };
        Ok(Exchanged::Answer(parts.headers, body))
    }
}

/// What [`HttpSender::exchange`] got back.
enum Exchanged {
    /// A 2xx answer: its headers and body.
    Answer(hyper::HeaderMap, Bytes),
    /// Any other answer, its body not read yet.
    Refusal(hyper::Response<Incoming>),
}

/// How much one exchange may read and how long it may take.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// The largest successful answer read.
    max_bytes: usize,
    /// How long to wait for the status and a 2xx answer's body.
    timeout: Duration,
    /// What to keep of a refusal's body.
    refusal_body: RefusalBody,
}

/// What [`refusal`] keeps of a refusal's body.
#[derive(Debug, Clone, Copy)]
enum RefusalBody {
    /// Nothing: the body is not read.
    Skip,
    /// The start of it, at most this many bytes, as text.
    Start(usize),
    /// What [`loggable_refusal`] makes of its first [`ERROR_BODY_BYTES`]:
    /// at most [`REFUSAL_BODY_BYTES`] for one log line (TD-76).
    ForTheLog,
}

/// How long [`refusal`] reads a refusal's body once its status is there:
/// a body that stalls must not turn a final refusal (a 4xx) into a
/// missing answer, which would be tried again.
const REFUSAL_READ_TIME: Duration = Duration::from_secs(3);

/// The error for a non-2xx `response`: its status, and what `keep` says
/// of its body.
async fn refusal(response: hyper::Response<Incoming>, keep: RefusalBody) -> HttpError {
    let code = response.status().as_u16();
    match keep {
        RefusalBody::Skip => HttpError::Status(code),
        RefusalBody::Start(keep_bytes) => {
            let (start, _complete) = read_start(response.into_body(), keep_bytes).await;
            HttpError::StatusWithBody(code, text_start(&start, keep_bytes))
        }
        RefusalBody::ForTheLog => {
            let (start, complete) = read_start(response.into_body(), ERROR_BODY_BYTES).await;
            let text = loggable_refusal(&start, complete, REFUSAL_BODY_BYTES);
            HttpError::StatusWithBody(code, text)
        }
    }
}

/// The start of `body`: frame by frame until more than `keep_bytes` are
/// there (the counter-party chooses the size, and the rest is not
/// needed), the body ends or breaks off, or [`REFUSAL_READ_TIME`] has
/// passed. Returns what came, and whether that is the whole body.
async fn read_start(mut body: Incoming, keep_bytes: usize) -> (Vec<u8>, bool) {
    let mut start = Vec::new();
    // `timeout` drops the reading when the time is up; `start` keeps
    // what came until then
    let complete = tokio::time::timeout(
        REFUSAL_READ_TIME,
        read_into(&mut body, &mut start, keep_bytes),
    )
    .await
    .unwrap_or(false);
    (start, complete)
}

/// Reads `body` into `start` until it holds more than `keep_bytes` or the
/// body ends; returns whether it ended (a body that breaks off did not).
async fn read_into(body: &mut Incoming, start: &mut Vec<u8>, keep_bytes: usize) -> bool {
    use http_body_util::BodyExt as _;
    while start.len() <= keep_bytes {
        match body.frame().await {
            Some(Ok(frame)) => {
                if let Ok(data) = frame.into_data() {
                    start.extend_from_slice(&data);
                }
            }
            Some(Err(_)) => return false,
            None => return true,
        }
    }
    false
}

/// At most `max_bytes` of `bytes` as text, without a character cut in
/// two at the end; bytes that are not UTF-8 become U+FFFD.
fn text_start(bytes: &[u8], max_bytes: usize) -> String {
    let mut end = bytes.len().min(max_bytes);
    if let Err(error) = std::str::from_utf8(&bytes[..end])
        && error.error_len().is_none()
    {
        // only the last character is incomplete: leave it out
        end = error.valid_up_to();
    }
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}

/// Whether a Portitor process may send to `url`. Other participants
/// choose many of the URLs called (callback addresses, DID documents,
/// Credential Services, status lists), so only `https://` URLs with a
/// host are allowed, plus `http://` when `allow_http` is set.
#[must_use]
pub fn outbound_url_allowed(url: &str, allow_http: bool) -> bool {
    let lower = url.to_ascii_lowercase();
    let after_scheme = if let Some(rest) = lower.strip_prefix("https://") {
        rest
    } else if allow_http && let Some(rest) = lower.strip_prefix("http://") {
        rest
    } else {
        return false;
    };
    // the host is everything up to the first '/', '?' or '#'
    let host = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    // a '@' would put user credentials in the URL
    !host.is_empty() && !host.contains('@')
}

/// Whether a `Link` header value may name a next page: a link with the
/// relation `next` (RFC 8288, section 3), in any letter case, alone or in
/// a list such as `rel="prev next"`. Single quotes, which the RFC does not
/// know but some servers send, count as quotes there. A value that ends inside `<...>` or
/// inside quotes cannot be read, and counts as one that does.
#[must_use]
pub fn may_name_next_page(link: &str) -> bool {
    // the parts between `;` and `,`, outside `<...>` and quotes
    let mut parts = vec![String::new()];
    let mut in_address = false;
    let mut in_quotes = false;
    let mut characters = link.chars();
    while let Some(character) = characters.next() {
        match character {
            '>' if in_address => in_address = false,
            _ if in_address => {}
            '"' => in_quotes = !in_quotes,
            // the character after a backslash in quotes stands for itself
            '\\' if in_quotes => {
                if let (Some(escaped), Some(part)) = (characters.next(), parts.last_mut()) {
                    part.push(escaped);
                }
            }
            '<' if !in_quotes => in_address = true,
            ';' | ',' if !in_quotes => parts.push(String::new()),
            other => {
                if let Some(part) = parts.last_mut() {
                    part.push(other);
                }
            }
        }
    }
    if in_address || in_quotes {
        return true;
    }
    parts.iter().any(|part| {
        let Some((name, relations)) = part.split_once('=') else {
            return false;
        };
        name.trim().eq_ignore_ascii_case("rel")
            && relations
                .split_whitespace()
                .any(|relation| relation.trim_matches('\'').eq_ignore_ascii_case("next"))
    })
}

/// The token of an `Authorization` header value `Bearer <token>` (RFC
/// 6750, section 2.1), the one rule for every Portitor endpoint that
/// takes a bearer token. The scheme name may be written in any case
/// (`bearer`, `BEARER`; RFC 7235, section 2.1), and spaces around the
/// token are ignored. `None` for another scheme, an empty token, or a
/// token without the scheme in front (EDC and the DCP TCK refuse that
/// too).
#[must_use]
pub fn bearer_token(header_value: &str) -> Option<&str> {
    let (scheme, token) = header_value.split_once(' ')?;
    let token = token.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
        Some(token)
    } else {
        None
    }
}

/// The bearer token of a request's `Authorization` header, if any (see
/// [`bearer_token`]). The value is read as UTF-8, so a management API
/// key with non-ASCII characters still works.
#[must_use]
pub fn bearer_token_in(headers: &hyper::HeaderMap) -> Option<&str> {
    let value = headers.get(hyper::header::AUTHORIZATION)?;
    let text = std::str::from_utf8(value.as_bytes()).ok()?;
    bearer_token(text)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_next_page_is_found_in_a_link_header() {
        for next in [
            r#"<https://p.example/2>; rel="next""#,
            "<https://p.example/2>; rel=next",
            r#"<https://p.example/2>;title="a, b; c" ; REL = "Next""#,
            r#"<https://p.example/1>; rel="prev", </3>; rel="last next""#,
            r#"<https://p.example/a;rel=x,b>; rel="next""#,
            r#"</2>; title="a \" quote"; rel=next"#,
            "</2>; rel='next'",
            "</2>; rel='prev next'",
            // cut off: it cannot be read
            "<https://p.example/2",
            r#"</2>; rel="nex"#,
        ] {
            assert!(may_name_next_page(next), "{next}");
        }
        for other in [
            "",
            r#"<https://p.example/1>; rel="prev""#,
            r#"<https://p.example/next>; rel="self""#,
            r#"<https://p.example/?a=1;rel=next>; rel="self""#,
            r#"</1>; title="; rel=next"; rel="self""#,
            r#"</1>; rel="next-archive""#,
            r#"</1>; rev="next""#,
            "next",
        ] {
            assert!(!may_name_next_page(other), "{other}");
        }
    }

    #[test]
    fn temporary_failures_are_no_answer_408_429_and_5xx() {
        let no_answer = HttpError::NoAnswer("no answer within 10s".to_owned());
        assert!(no_answer.is_temporary());
        for code in [408, 429, 500, 502, 503, 504] {
            assert!(HttpError::Status(code).is_temporary(), "{code}");
            let with_body = HttpError::StatusWithBody(code, String::new());
            assert!(with_body.is_temporary(), "{code}");
        }
        for code in [302, 400, 401, 403, 404, 409, 410] {
            assert!(!HttpError::Status(code).is_temporary(), "{code}");
        }
        let not_sent = HttpError::NotSent("refused callback URL http://x".to_owned());
        assert!(!not_sent.is_temporary());
        let too_large = HttpError::BadAnswer("answer not read: length limit exceeded".to_owned());
        assert!(!too_large.is_temporary());
    }

    #[test]
    fn bearer_tokens_are_read_from_the_authorization_header() {
        assert_eq!(bearer_token("Bearer abc"), Some("abc"));
        assert_eq!(bearer_token("bearer  abc "), Some("abc"));
        assert_eq!(bearer_token("BEARER abc"), Some("abc"));
        for refused in ["", "abc", "Bearer", "Bearer  ", "Basic abc", "Bearerabc"] {
            assert_eq!(bearer_token(refused), None, "{refused:?}");
        }
        let mut headers = hyper::HeaderMap::new();
        assert_eq!(bearer_token_in(&headers), None);
        headers.insert(hyper::header::AUTHORIZATION, "Bearer abc".parse().unwrap());
        assert_eq!(bearer_token_in(&headers), Some("abc"));
        headers.insert(
            hyper::header::AUTHORIZATION,
            hyper::header::HeaderValue::from_bytes("Bearer k\u{e9}y".as_bytes()).unwrap(),
        );
        assert_eq!(bearer_token_in(&headers), Some("k\u{e9}y"));
    }

    #[test]
    fn outbound_urls() {
        assert!(outbound_url_allowed("https://c.example/cb", false));
        assert!(outbound_url_allowed("HTTPS://c.example", false));
        assert!(!outbound_url_allowed("http://c.example/cb", false));
        assert!(outbound_url_allowed("http://c.example/cb", true));
        for bad in [
            "",
            "https://",
            "https:///x",
            "https://user@c.example",
            "file:///etc",
            "c.example",
        ] {
            assert!(!outbound_url_allowed(bad, true), "{bad}");
        }
    }

    async fn serve(status: axum::http::StatusCode) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app =
            axum::Router::new().route("/cb", axum::routing::post(move || async move { status }));
        tokio::spawn(async move { axum::serve(listener, app).await });
        format!("http://{addr}/cb")
    }

    #[tokio::test]
    async fn http_sender_posts_and_reports_status() {
        let sender = HttpSender::for_operator_urls(true).unwrap();
        let body = serde_json::json!({"@type": "ContractOfferMessage"});
        let ok = serve(axum::http::StatusCode::OK).await;
        assert!(sender.post(&ok, &body).await.is_ok());
        let failing = serve(axum::http::StatusCode::INTERNAL_SERVER_ERROR).await;
        assert!(
            sender
                .post(&failing, &body)
                .await
                .unwrap_err()
                .contains("500")
        );
        assert!(sender.post("http://127.0.0.1:1/cb", &body).await.is_err());
    }

    /// Echoes the request's `Authorization` and `Content-Type` headers and
    /// body as JSON (POST /echo), and serves a plain-text JWT (GET /jwt).
    async fn echo() -> String {
        use axum::http::HeaderMap;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let header = |headers: &HeaderMap, name| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        let app = axum::Router::new()
            .route(
                "/echo",
                axum::routing::post(move |headers: HeaderMap, body: String| async move {
                    axum::Json(serde_json::json!({
                        "authorization": header(&headers, "authorization"),
                        "contentType": header(&headers, "content-type"),
                        "body": body,
                    }))
                })
                .get(move |headers: HeaderMap| async move {
                    axum::Json(
                        serde_json::json!({"authorization": header(&headers, "authorization")}),
                    )
                }),
            )
            .route(
                "/jwt",
                axum::routing::get(move |headers: HeaderMap| async move {
                    format!("a.b.c accept={}", header(&headers, "accept"))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn http_sender_sends_authorization_forms_and_reads_text() {
        let base = echo().await;
        let sender = HttpSender::for_operator_urls(true).unwrap();
        let url = format!("{base}/echo");
        let body = serde_json::json!({"a": 1});
        let answer = sender
            .post_authorized(&url, &body, "Bearer t0ken")
            .await
            .unwrap();
        assert_eq!(answer["authorization"], "Bearer t0ken");
        assert_eq!(answer["contentType"], "application/json");
        let answer = sender.get_authorized(&url, "Bearer x").await.unwrap();
        assert_eq!(answer["authorization"], "Bearer x");
        // without the header
        assert_eq!(sender.get(&url).await.unwrap()["authorization"], "");
        let answer = sender.post_form(&url, "a=1&b=2".to_owned()).await.unwrap();
        assert_eq!(answer["contentType"], "application/x-www-form-urlencoded");
        assert_eq!(answer["body"], "a=1&b=2");
        let jwt = format!("{base}/jwt");
        let text = sender
            .get_text(&jwt, "application/vc+jwt", 1024)
            .await
            .unwrap();
        assert_eq!(text, "a.b.c accept=application/vc+jwt");
        assert!(sender.get_text(&jwt, "text/plain", 3).await.is_err());
        let echoed = sender
            .post_text(
                &url,
                "application/vp+jwt",
                "h.p.s".to_owned(),
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        let echoed: Value = serde_json::from_str(&echoed).unwrap();
        assert_eq!(echoed["contentType"], "application/vp+jwt");
        assert_eq!(echoed["body"], "h.p.s");
        let too_long = sender
            .post_text(
                &url,
                "text/plain",
                "x".to_owned(),
                3,
                Duration::from_secs(5),
            )
            .await;
        assert!(matches!(too_long, Err(HttpError::BadAnswer(_))));
    }

    #[tokio::test]
    async fn http_sender_reads_the_location_of_a_created_resource() {
        use axum::http::{HeaderMap, StatusCode, header};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new()
            .route(
                "/credentials",
                axum::routing::post(move |headers: HeaderMap| async move {
                    let authorization = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    let location = format!("/requests/{authorization}");
                    (StatusCode::CREATED, [(header::LOCATION, location)])
                }),
            )
            .route("/plain", axum::routing::post(|| async { StatusCode::OK }));
        tokio::spawn(async move { axum::serve(listener, app).await });
        let sender = HttpSender::for_operator_urls(true).unwrap();
        let body = serde_json::json!({"type": "CredentialRequestMessage"});
        let created = sender
            .post_for_location(&format!("http://{addr}/credentials"), &body, "t0ken")
            .await
            .unwrap();
        assert_eq!(created.as_deref(), Some("/requests/t0ken"));
        let plain = sender
            .post_for_location(&format!("http://{addr}/plain"), &body, "t0ken")
            .await
            .unwrap();
        assert_eq!(plain, None);
    }

    #[tokio::test]
    async fn the_status_of_a_refusal_can_be_read_from_the_error() {
        use axum::http::StatusCode;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new()
            .route(
                "/bad",
                axum::routing::post(|| async { StatusCode::BAD_REQUEST }),
            )
            .route(
                "/down",
                axum::routing::post(|| async { StatusCode::SERVICE_UNAVAILABLE }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let sender = HttpSender::for_operator_urls(true).unwrap();
        let body = serde_json::json!({});
        let status_of = |path: &'static str| {
            let sender = &sender;
            let body = &body;
            async move {
                let url = format!("http://{addr}{path}");
                let error = sender.post_for_location(&url, body, "t").await.unwrap_err();
                // the text form, as the `Sender` port passes it on, says
                // the same
                assert_eq!(
                    answered_status(&error.to_string()),
                    match error {
                        HttpError::Status(code) | HttpError::StatusWithBody(code, _) => Some(code),
                        HttpError::NoAnswer(_)
                        | HttpError::NotSent(_)
                        | HttpError::BadAnswer(_) => None,
                    }
                );
                error
            }
        };
        assert_eq!(status_of("/bad").await, HttpError::Status(400));
        assert_eq!(status_of("/down").await, HttpError::Status(503));
        assert_eq!(status_of("/bad").await.to_string(), "HTTP 400 Bad Request");
        // no answer at all: a refused URL (not sent), or nobody listening
        let refused = sender
            .post_for_location("ftp://example.com/x", &body, "t")
            .await
            .unwrap_err();
        assert!(matches!(refused, HttpError::NotSent(_)), "{refused}");
        assert_eq!(answered_status(&refused.to_string()), None);
        let unreachable = sender
            .post_for_location("http://127.0.0.1:9/x", &body, "t")
            .await
            .unwrap_err();
        assert!(
            matches!(unreachable, HttpError::NoAnswer(_)),
            "{unreachable}"
        );
    }

    /// `post_text` keeps the start of a refusal's body, so a compliance
    /// service's reason reaches the run's error.
    #[tokio::test]
    async fn post_text_keeps_the_start_of_a_refusal() {
        use axum::http::StatusCode;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // "é" is two bytes; with one "x" first, byte 2,048 is in the
        // middle of one
        let long = format!("x{}", "é".repeat(ERROR_BODY_BYTES));
        let app = axum::Router::new()
            .route(
                "/reason",
                axum::routing::post(|| async { (StatusCode::CONFLICT, "  bad digestSRI\n") }),
            )
            .route(
                "/long",
                axum::routing::post(move || async move { (StatusCode::BAD_REQUEST, long) }),
            )
            .route(
                "/empty",
                axum::routing::post(|| async { StatusCode::BAD_GATEWAY }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let sender = HttpSender::for_operator_urls(true).unwrap();
        let refusal = |path: &'static str| {
            let sender = &sender;
            async move {
                let url = format!("http://{addr}{path}");
                let timeout = Duration::from_secs(5);
                let answer = sender.post_text(&url, "text/plain", String::new(), 64, timeout);
                answer.await.unwrap_err()
            }
        };
        let error = refusal("/reason").await;
        assert_eq!(error.to_string(), "HTTP 409 Conflict: bad digestSRI");
        assert_eq!(answered_status(&error.to_string()), Some(409));
        let HttpError::StatusWithBody(400, start) = refusal("/long").await else {
            panic!("not a refusal with a body");
        };
        assert_eq!(start.len(), ERROR_BODY_BYTES - 1);
        assert!(start.starts_with("xé"));
        assert_eq!(refusal("/empty").await.to_string(), "HTTP 502 Bad Gateway");
    }

    /// TD-76: a DSP message refused by the partner keeps what the
    /// answer's body says in its error text: a DSP error's `code` and
    /// `reason` only, or else the text, on one line, at most
    /// `REFUSAL_BODY_BYTES` of it, without tokens; the status is still
    /// read from it.
    #[tokio::test]
    async fn post_authorized_keeps_the_start_of_a_refusal() {
        use axum::http::StatusCode;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let long = format!(
            "{{\"reason\":\n[\"{}\"]}}",
            "x".repeat(4 * REFUSAL_BODY_BYTES)
        );
        // a JWT that starts before the 512-byte limit and ends after it
        let across = format!(
            "{} eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJkaWQ6d2ViOmMuZXhhbXBsZSJ9.c2lnbmF0dXJl",
            "x".repeat(REFUSAL_BODY_BYTES - 20)
        );
        let app = axum::Router::new()
            .route(
                "/refused",
                axum::routing::post(|| async {
                    (
                        StatusCode::BAD_REQUEST,
                        "{\"code\":\"400\",\n\"reason\":[\"no\"],\"echo\":{\"authorization\":\"Bearer eyJhbGciOi.eyJzdWIi.c2ln\"}}",
                    )
                }),
            )
            .route(
                "/long",
                axum::routing::post(move || async move { (StatusCode::NOT_FOUND, long) }),
            )
            .route(
                "/across",
                axum::routing::post(move || async move { (StatusCode::CONFLICT, across) }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let sender = HttpSender::for_operator_urls(true).unwrap();
        let body = serde_json::json!({});
        let refusal = |path: &'static str| {
            let (sender, body) = (&sender, &body);
            async move {
                let url = format!("http://{addr}{path}");
                sender
                    .post_authorized(&url, body, "Bearer t")
                    .await
                    .unwrap_err()
            }
        };
        let error = refusal("/refused").await;
        assert_eq!(
            error,
            "HTTP 400 Bad Request: {\"code\":\"400\",\"reason\":[\"no\"]}"
        );
        assert_eq!(answered_status(&error), Some(400));
        let error = refusal("/long").await;
        let prefix = "HTTP 404 Not Found: ";
        assert!(error.starts_with(prefix), "{error}");
        assert!(error.len() <= prefix.len() + REFUSAL_BODY_BYTES, "{error}");
        assert_eq!(answered_status(&error), Some(404));
        let error = refusal("/across").await;
        assert!(!error.contains("eyJ"), "{error}");
        assert!(error.len() <= "HTTP 409 Conflict: ".len() + REFUSAL_BODY_BYTES);
    }

    /// A refusal whose body stalls after its status keeps the status, and
    /// what came of the body: a 4xx stays final, not a missing answer to
    /// try again, and the error comes after `REFUSAL_READ_TIME`, not after
    /// the exchange's own time limit.
    #[tokio::test]
    async fn a_refusal_whose_body_stalls_keeps_its_status() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut request = [0_u8; 4096];
                    let _ = stream.read(&mut request).await;
                    // the headers promise 100 bytes, and only a few come
                    let start =
                        "HTTP/1.1 400 Bad Request\r\ncontent-length: 100\r\n\r\nno such Bearer abc";
                    let _ = stream.write_all(start.as_bytes()).await;
                    let _ = stream.flush().await;
                    tokio::time::sleep(Duration::from_secs(60)).await;
                });
            }
        });
        let sender = HttpSender::for_operator_urls(true).unwrap();
        let url = format!("http://{addr}/stalls");
        let begun = tokio::time::Instant::now();
        let error = sender
            .post_authorized(&url, &serde_json::json!({}), "Bearer t")
            .await
            .unwrap_err();
        // the last word may be cut: left out
        assert_eq!(error, "HTTP 400 Bad Request: no such Bearer");
        assert_eq!(answered_status(&error), Some(400));
        assert!(begun.elapsed() < SEND_TIMEOUT, "{:?}", begun.elapsed());
        // the same for a caller that keeps the start of the body
        let text = sender.post_text(&url, "text/plain", String::new(), 64, SEND_TIMEOUT);
        let error = text.await.unwrap_err();
        assert!(
            matches!(error, HttpError::StatusWithBody(400, _)),
            "{error}"
        );
        assert!(!error.is_temporary());
    }

    #[test]
    fn text_start_cuts_at_a_character() {
        assert_eq!(text_start("aé".as_bytes(), 2), "a");
        assert_eq!(text_start("aé".as_bytes(), 3), "aé");
        assert_eq!(text_start(b"a\xffb", 3), "a\u{fffd}b");
    }

    /// A sender with only the required methods: the authorized variants
    /// fall back to them.
    struct Plain;

    impl Sender for Plain {
        fn post<'a>(&'a self, _: &'a str, _: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
            Box::pin(async { Ok(Value::from("posted")) })
        }
    }

    /// A large answer is read up to the caller's limit and comes back
    /// as it was sent, with its `Link` headers; a refusal keeps the
    /// start of its body.
    #[tokio::test]
    async fn http_sender_reads_an_answer_within_the_callers_limits() {
        use axum::http::{StatusCode, header};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let paged = || async {
            // `AppendHeaders` sends both headers; a plain array would
            // keep only the last one of the same name
            let links = axum::response::AppendHeaders([
                (header::LINK, "<https://p.example/c?page=2>; rel=\"next\""),
                (
                    header::LINK,
                    "<https://p.example/c?page=0>; rel=\"previous\"",
                ),
            ]);
            (links, "0123456789")
        };
        let app = axum::Router::new()
            .route("/paged", axum::routing::post(paged).get(paged))
            .route(
                "/refused",
                axum::routing::get(|| async { (StatusCode::NOT_FOUND, "no such dataset") }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let sender = HttpSender::for_operator_urls(true).unwrap();
        let limits = |max_bytes| AnswerLimits {
            max_bytes,
            timeout: Duration::from_secs(5),
        };
        let url = format!("http://{addr}/paged");
        let body = serde_json::json!({});
        let posted = sender.post_authorized_within(&url, &body, "Bearer t", limits(10));
        let posted = posted.await.unwrap();
        assert_eq!(&posted.body[..], b"0123456789");
        assert_eq!(
            posted.links,
            [
                "<https://p.example/c?page=2>; rel=\"next\"",
                "<https://p.example/c?page=0>; rel=\"previous\"",
            ]
        );
        let got = sender.get_authorized_within(&url, "Bearer t", limits(10));
        assert_eq!(got.await.unwrap(), posted);
        let too_large = sender.get_authorized_within(&url, "Bearer t", limits(9));
        assert!(matches!(too_large.await, Err(HttpError::BadAnswer(_))));
        let refused = format!("http://{addr}/refused");
        let refused = sender.get_authorized_within(&refused, "Bearer t", limits(10));
        assert_eq!(
            refused.await.unwrap_err().to_string(),
            "HTTP 404 Not Found: no such dataset"
        );
    }

    #[tokio::test]
    async fn default_methods_fall_back() {
        let body = serde_json::json!({});
        assert_eq!(
            Plain.post_authorized("u", &body, "x").await.unwrap(),
            "posted"
        );
        assert!(Plain.get_authorized("u", "x").await.is_err());
        // a large answer cannot be read through the plain methods
        let limits = AnswerLimits {
            max_bytes: 1,
            timeout: Duration::from_secs(1),
        };
        let posted = Plain.post_authorized_within("u", &body, "x", limits);
        assert!(matches!(posted.await, Err(HttpError::NotSent(_))));
        let got = Plain.get_authorized_within("u", "x", limits);
        assert!(matches!(got.await, Err(HttpError::NotSent(_))));
    }

    /// R-17: with the block on, a sender for partner-chosen URLs refuses
    /// a loopback address, written as such or as a host name that
    /// resolves to it, and says which setting allows it; the list of
    /// exceptions lets it through; with the block off, and in a sender
    /// for operator-chosen URLs, nothing changes.
    #[tokio::test]
    async fn the_block_on_internal_addresses_refuses_loopback_unless_allowed() {
        use crate::internal_addresses::{ALLOWED_SETTING, BLOCK_SETTING};
        use crate::testing::vars;
        let url = serve(axum::http::StatusCode::OK).await;
        let by_name = url.replace("127.0.0.1", "localhost");
        let body = serde_json::json!({});
        let rule =
            |settings: &[(&str, &str)]| InternalAddresses::from_vars(vars(settings)).unwrap();

        let blocking =
            HttpSender::for_partner_urls(true, &rule(&[(BLOCK_SETTING, "true")])).unwrap();
        for refused_url in [&url, &by_name] {
            let error = blocking
                .post_json_authorized(refused_url, &body, "Bearer t")
                .await
                .unwrap_err();
            let HttpError::NotSent(reason) = &error else {
                panic!("{refused_url}: {error:?}");
            };
            assert!(reason.contains(ALLOWED_SETTING), "{reason}");
            // not worth trying again
            assert!(!error.is_temporary());
            // the `Sender` port has the same text
            let text = blocking.post(refused_url, &body).await.unwrap_err();
            assert!(text.contains(ALLOWED_SETTING), "{text}");
            // and the reads are refused as the posts are
            let read = blocking.get_text(refused_url, "text/plain", 10).await;
            assert!(matches!(read, Err(HttpError::NotSent(_))), "{read:?}");
            let read = blocking.get_json(refused_url).await;
            assert!(matches!(read, Err(HttpError::NotSent(_))), "{read:?}");
        }
        // 127.0.0.1 written as one number or in hexadecimal: not an IP
        // address to the URL parser, so the system resolver reads it (as
        // `inet_aton` does), and the address it gives is checked
        for numeric in ["2130706433", "0x7f.1"] {
            let numeric_url = url.replace("127.0.0.1", numeric);
            let error = blocking.get_json(&numeric_url).await.unwrap_err();
            let HttpError::NotSent(reason) = &error else {
                panic!("{numeric_url}: {error:?}");
            };
            assert!(reason.contains("127.0.0.1"), "{reason}");
        }
        let allowed = [
            rule(&[
                (BLOCK_SETTING, "true"),
                (ALLOWED_SETTING, "127.0.0.0/8, ::1"),
            ]),
            rule(&[
                (BLOCK_SETTING, "true"),
                (ALLOWED_SETTING, "localhost, 127.0.0.1"),
            ]),
            rule(&[(BLOCK_SETTING, "false")]),
        ];
        for internal_addresses in allowed {
            let sender = HttpSender::for_partner_urls(true, &internal_addresses).unwrap();
            for allowed_url in [&url, &by_name] {
                sender.post(allowed_url, &body).await.unwrap();
            }
        }
        // a sender for operator-chosen URLs never applies the block
        HttpSender::for_operator_urls(true)
            .unwrap()
            .post(&by_name, &body)
            .await
            .unwrap();
    }

    /// The push client is checked the same way (R-17).
    #[tokio::test]
    async fn the_streaming_client_applies_the_block_too() {
        use crate::internal_addresses::BLOCK_SETTING;
        use crate::testing::vars;
        let url = serve(axum::http::StatusCode::OK).await;
        let blocking = InternalAddresses::from_vars(vars(&[(BLOCK_SETTING, "true")])).unwrap();
        let request = || {
            hyper::Request::post(url.as_str())
                .body(axum::body::Body::empty())
                .unwrap()
        };
        let client = https_streaming_client(true, &blocking).unwrap();
        let error = client.request(request()).await.unwrap_err();
        assert!(connect::refusal_in(&error).is_some(), "{error:?}");
        let open = https_streaming_client(true, &InternalAddresses::default()).unwrap();
        assert!(open.request(request()).await.unwrap().status().is_success());
    }

    #[tokio::test]
    async fn http_sender_refuses_http_without_the_flag() {
        let sender = HttpSender::for_operator_urls(false).unwrap();
        let err = sender
            .post("http://127.0.0.1:1/cb", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(err.contains("refused"));
    }

    #[tokio::test]
    async fn without_ca_certificates_https_fails_with_a_reason() {
        let mut sender = HttpSender::for_operator_urls(false).unwrap();
        sender.has_ca_certificates = false;
        let err = sender
            .post("https://127.0.0.1:1/cb", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(err.contains("CA certificates"));
    }

    /// TD-45: a client for streams reads a body in pieces near its 64 KiB
    /// buffer (at most twice that), however fast the source sends; every
    /// byte still arrives.
    #[tokio::test]
    async fn a_client_for_streams_keeps_reads_near_64_kib() {
        use http_body_util::BodyExt as _;
        const BODY_BYTES: usize = 4 * 1024 * 1024;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // the whole body is ready at once: the reads are as large as the
        // client lets them be
        let app = axum::Router::new().route(
            "/bytes",
            axum::routing::get(|| async { vec![7_u8; BODY_BYTES] }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let (client, _) = https_client_for_streams(true).unwrap();
        let request = hyper::Request::get(format!("http://{addr}/bytes"))
            .body(Full::new(Bytes::new()))
            .unwrap();
        let mut body = client.request(request).await.unwrap().into_body();
        let (mut received, mut largest) = (0, 0);
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame.unwrap().into_data() {
                received += data.len();
                largest = largest.max(data.len());
            }
        }
        assert_eq!(received, BODY_BYTES);
        // hyper reserves at most STREAM_READ_BUFFER_BYTES; the bytes crate
        // may still give a reallocated buffer up to twice that (BytesMut
        // keeps the size of the buffer it was split from as a hint). The
        // default client goes up to about 408 KiB.
        assert!(
            largest <= 2 * STREAM_READ_BUFFER_BYTES,
            "a read of {largest} bytes"
        );
    }
}
