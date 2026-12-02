// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! A fake `OpenBao` for tests: an HTTP server on `127.0.0.1` that answers
//! the two transit calls the `OpenBao` adapters make
//! ([`crate::signer::openbao`]), in the shape `OpenBao` 2.7.3 answers
//! them: "Read key" (`GET /v1/transit/keys/<name>`) and "Sign data"
//! (`POST /v1/transit/sign/<name>`). It keeps named transit keys (the
//! component's key [`KEY_NAME`], and others added with
//! [`FakeOpenBao::add_key`], such as a bundle key), each with P-256
//! versions whose creation times the test chooses; checks the token, and
//! can act sealed (HTTP 503) or hang (never answer). It speaks HTTP, or
//! HTTPS with a certificate the test gives ([`FakeOpenBao::start_tls`]).
//!
//! A test against a real `OpenBao` is `tests/openbao.rs`.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use axum::Json;
use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use portitor_dcp::{Jwk, SigningKey};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use serde_json::{Value, json};

use crate::signer::openbao::{DEFAULT_SIGNING_DELAY_SECONDS, OpenBaoSettings};

/// The name of the fake's first transit key.
pub const KEY_NAME: &str = "portitor-test";

/// One version of a fake key.
struct FakeVersion {
    key: SigningKey,
    /// Seconds since 1970.
    created: u64,
}

/// One transit key of the fake.
struct FakeKey {
    key_type: String,
    versions: Vec<FakeVersion>,
    min_decryption_version: u64,
    min_encryption_version: u64,
}

impl FakeKey {
    fn new() -> Self {
        Self {
            key_type: "ecdsa-p256".to_owned(),
            versions: Vec::new(),
            min_decryption_version: 1,
            min_encryption_version: 0,
        }
    }
}

/// What the fake knows; shared with its server.
struct FakeState {
    token: Mutex<String>,
    /// The transit keys, by name.
    keys: Mutex<BTreeMap<String, FakeKey>>,
    sealed: AtomicBool,
    /// Every call waits forever: an `OpenBao` that does not answer.
    hanging: AtomicBool,
    reads: AtomicUsize,
    signs: AtomicUsize,
}

/// A running fake `OpenBao`. The server stops when this value is
/// dropped.
pub struct FakeOpenBao {
    address: SocketAddr,
    /// Whether it speaks HTTPS.
    tls: bool,
    state: Arc<FakeState>,
    server: tokio::task::JoinHandle<()>,
}

/// A listener that makes a TLS connection of each TCP connection it
/// accepts; a client that gives up during the handshake (it refused the
/// certificate) is skipped.
struct TlsListener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let Ok((stream, address)) = self.tcp.accept().await else {
                continue;
            };
            if let Ok(tls) = self.acceptor.accept(stream).await {
                return (tls, address);
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

impl Drop for FakeOpenBao {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl FakeOpenBao {
    /// A fake whose key [`KEY_NAME`] has one version, made `age_seconds`
    /// ago, and that accepts `token`.
    ///
    /// # Panics
    /// When the server cannot start.
    #[allow(clippy::unwrap_used)]
    pub async fn start(token: &str, age_seconds: u64) -> Self {
        Self::start_with(token, SigningKey::generate().unwrap(), age_seconds).await
    }

    /// Like [`FakeOpenBao::start`], with `key` as version 1.
    ///
    /// # Panics
    /// When the server cannot start.
    pub async fn start_with(token: &str, key: SigningKey, age_seconds: u64) -> Self {
        Self::start_on(token, key, age_seconds, None).await
    }

    /// Like [`FakeOpenBao::start`], over HTTPS with the certificate chain
    /// `chain_pem` (the server's certificate first) and its private key
    /// `key_pem` (PKCS #8, PEM). The certificate must name `127.0.0.1`.
    ///
    /// # Panics
    /// When the certificate or key cannot be read, or the server cannot
    /// start.
    #[allow(clippy::unwrap_used)]
    pub async fn start_tls(token: &str, age_seconds: u64, chain_pem: &str, key_pem: &str) -> Self {
        let mut chain = Vec::new();
        for certificate in CertificateDer::pem_slice_iter(chain_pem.as_bytes()) {
            chain.push(certificate.unwrap());
        }
        let private_key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, private_key)
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        Self::start_on(
            token,
            SigningKey::generate().unwrap(),
            age_seconds,
            Some(acceptor),
        )
        .await
    }

    /// The fake on `127.0.0.1`, over TLS with `tls` if given.
    #[allow(clippy::unwrap_used)]
    async fn start_on(
        token: &str,
        key: SigningKey,
        age_seconds: u64,
        tls: Option<TlsAcceptor>,
    ) -> Self {
        let state = Arc::new(FakeState {
            token: Mutex::new(token.to_owned()),
            keys: Mutex::new(BTreeMap::new()),
            sealed: AtomicBool::new(false),
            hanging: AtomicBool::new(false),
            reads: AtomicUsize::new(0),
            signs: AtomicUsize::new(0),
        });
        let router = Router::new()
            .route("/v1/transit/keys/{name}", get(read_key))
            .route("/v1/transit/sign/{name}", post(sign))
            .with_state(Arc::clone(&state));
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        let uses_tls = tls.is_some();
        let server = match tls {
            None => tokio::spawn(async move {
                let _ = axum::serve(tcp, router).await;
            }),
            Some(acceptor) => tokio::spawn(async move {
                let _ = axum::serve(TlsListener { tcp, acceptor }, router).await;
            }),
        };
        let fake = Self {
            address,
            tls: uses_tls,
            state,
            server,
        };
        let _ = fake.rotate_key_with(KEY_NAME, key, age_seconds);
        fake
    }

    /// The base URL (`http://127.0.0.1:<port>`, or `https://` over TLS).
    #[must_use]
    pub fn url(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://{}", self.address)
    }

    /// Settings for the adapter: this fake, the key [`KEY_NAME`], the
    /// token in `token_file`, the default signing delay.
    #[must_use]
    pub fn settings(&self, token_file: &Path) -> OpenBaoSettings {
        OpenBaoSettings {
            url: self.url(),
            token_file: token_file.to_owned(),
            ca_file: None,
            mount: "transit".to_owned(),
            key: KEY_NAME.to_owned(),
            signing_delay_seconds: DEFAULT_SIGNING_DELAY_SECONDS,
        }
    }

    /// Adds the transit key `name` with one version made `age_seconds`
    /// ago (`OpenBao`'s "Create key"), and returns its public key.
    ///
    /// # Panics
    /// When a key cannot be made.
    #[allow(clippy::unwrap_used)]
    #[must_use]
    pub fn add_key(&self, name: &str, age_seconds: u64) -> Jwk {
        self.rotate_key_with(name, SigningKey::generate().unwrap(), age_seconds)
    }

    /// Adds a version of [`KEY_NAME`] made `age_seconds` ago
    /// (`OpenBao`'s "Rotate key"), and returns its public key.
    ///
    /// # Panics
    /// When a key cannot be made.
    #[allow(clippy::unwrap_used)]
    #[must_use]
    pub fn rotate(&self, age_seconds: u64) -> Jwk {
        self.rotate_key_with(KEY_NAME, SigningKey::generate().unwrap(), age_seconds)
    }

    /// Like [`FakeOpenBao::rotate`], for the key `name` (made if it does
    /// not exist yet).
    ///
    /// # Panics
    /// When a key cannot be made.
    #[allow(clippy::unwrap_used)]
    #[must_use]
    pub fn rotate_key(&self, name: &str, age_seconds: u64) -> Jwk {
        self.rotate_key_with(name, SigningKey::generate().unwrap(), age_seconds)
    }

    /// Like [`FakeOpenBao::rotate`], with `key` as the new version (a key
    /// of a test fixture, for example one with a certificate).
    #[must_use]
    pub fn rotate_with(&self, key: SigningKey, age_seconds: u64) -> Jwk {
        self.rotate_key_with(KEY_NAME, key, age_seconds)
    }

    /// Adds `key` as a new version of the transit key `name`, made
    /// `age_seconds` ago; makes the transit key if it does not exist.
    #[must_use]
    pub fn rotate_key_with(&self, name: &str, key: SigningKey, age_seconds: u64) -> Jwk {
        let public = key.public_jwk();
        let created = crate::system::now_secs().saturating_sub(age_seconds);
        let mut keys = lock(&self.state.keys);
        let transit_key = keys.entry(name.to_owned()).or_insert_with(FakeKey::new);
        transit_key.versions.push(FakeVersion { key, created });
        public
    }

    /// Changes the transit key `name`, if it exists, with `change`.
    fn change(&self, name: &str, change: impl FnOnce(&mut FakeKey)) {
        let mut keys = lock(&self.state.keys);
        if let Some(transit_key) = keys.get_mut(name) {
            change(transit_key);
        }
    }

    /// Makes version `number` (from 1) of [`KEY_NAME`] `age_seconds` old.
    pub fn set_age(&self, number: u64, age_seconds: u64) {
        self.change(KEY_NAME, |transit_key| {
            if let Some(version) = usize::try_from(number)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|index| transit_key.versions.get_mut(index))
            {
                version.created = crate::system::now_secs().saturating_sub(age_seconds);
            }
        });
    }

    /// The public key of version `number` (from 1) of [`KEY_NAME`].
    ///
    /// # Panics
    /// When there is no such version.
    #[must_use]
    pub fn public_key(&self, number: u64) -> Jwk {
        self.public_key_of(KEY_NAME, number)
    }

    /// The public key of version `number` (from 1) of the key `name`.
    ///
    /// # Panics
    /// When there is no such key or version.
    #[must_use]
    #[allow(clippy::unwrap_used)]
    pub fn public_key_of(&self, name: &str, number: u64) -> Jwk {
        let keys = lock(&self.state.keys);
        let index = usize::try_from(number).unwrap() - 1;
        keys[name].versions[index].key.public_jwk()
    }

    /// The token the fake accepts from now on.
    pub fn set_token(&self, token: &str) {
        token.clone_into(&mut lock(&self.state.token));
    }

    /// The type of [`KEY_NAME`] in "Read key" (`ecdsa-p256` unless
    /// changed).
    pub fn set_key_type(&self, key_type: &str) {
        self.change(KEY_NAME, |transit_key| {
            key_type.clone_into(&mut transit_key.key_type);
        });
    }

    /// Sets the `min_decryption_version` of [`KEY_NAME`].
    pub fn set_min_decryption_version(&self, number: u64) {
        self.set_min_decryption_version_of(KEY_NAME, number);
    }

    /// Sets the `min_decryption_version` of the key `name`.
    pub fn set_min_decryption_version_of(&self, name: &str, number: u64) {
        self.change(name, |transit_key| {
            transit_key.min_decryption_version = number;
        });
    }

    /// Sets the `min_encryption_version` of [`KEY_NAME`].
    pub fn set_min_encryption_version(&self, number: u64) {
        self.change(KEY_NAME, |transit_key| {
            transit_key.min_encryption_version = number;
        });
    }

    /// Whether the fake answers every call with HTTP 503, as a sealed
    /// `OpenBao` does.
    pub fn set_sealed(&self, sealed: bool) {
        self.state.sealed.store(sealed, Ordering::SeqCst);
    }

    /// Whether every call waits forever, as an `OpenBao` that takes the
    /// connection but never answers.
    pub fn set_hanging(&self, hanging: bool) {
        self.state.hanging.store(hanging, Ordering::SeqCst);
    }

    /// How many "Read key" calls were answered.
    #[must_use]
    pub fn reads(&self) -> usize {
        self.state.reads.load(Ordering::SeqCst)
    }

    /// How many "Sign data" calls were answered.
    #[must_use]
    pub fn signs(&self) -> usize {
        self.state.signs.load(Ordering::SeqCst)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `OpenBao`'s error body: `{"errors": [...]}`.
fn refusal(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"errors": [message]}))).into_response()
}

/// Waits forever while the fake hangs ([`FakeOpenBao::set_hanging`]).
async fn hang_if_asked(state: &FakeState) {
    if state.hanging.load(Ordering::SeqCst) {
        std::future::pending::<()>().await;
    }
}

/// Sealed, or a wrong token: the refusal to send.
fn gate(state: &FakeState, headers: &HeaderMap) -> Option<Response> {
    if state.sealed.load(Ordering::SeqCst) {
        return Some(refusal(StatusCode::SERVICE_UNAVAILABLE, "Vault is sealed"));
    }
    let expected = lock(&state.token).clone();
    let bearer = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let vault_token = headers
        .get("x-vault-token")
        .and_then(|value| value.to_str().ok());
    if bearer == Some(expected.as_str()) || vault_token == Some(expected.as_str()) {
        None
    } else {
        Some(refusal(StatusCode::FORBIDDEN, "permission denied"))
    }
}

/// `GET /v1/transit/keys/{name}`.
async fn read_key(
    State(state): State<Arc<FakeState>>,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    hang_if_asked(&state).await;
    if let Some(refused) = gate(&state, &headers) {
        return refused;
    }
    let all_keys = lock(&state.keys);
    let Some(transit_key) = all_keys.get(&name) else {
        return (StatusCode::NOT_FOUND, Json(json!({"errors": []}))).into_response();
    };
    state.reads.fetch_add(1, Ordering::SeqCst);
    let min_decryption = transit_key.min_decryption_version;
    let mut keys = serde_json::Map::new();
    let mut number = 0u64;
    for version in &transit_key.versions {
        number += 1;
        // as OpenBao 2.7.3 answers: versions below min_decryption_version
        // are not listed
        if number < min_decryption {
            continue;
        }
        let pem =
            portitor_dcp::x509::p256_public_key_pem(&version.key.public_jwk()).unwrap_or_default();
        keys.insert(
            number.to_string(),
            json!({
                "certificate_chain": "",
                "creation_time": crate::system::xsd_date_time(version.created),
                "name": "P-256",
                "public_key": pem,
            }),
        );
    }
    Json(json!({
        "request_id": "00000000-0000-0000-0000-000000000000",
        "data": {
            "type": transit_key.key_type,
            "name": name,
            "keys": keys,
            "latest_version": number,
            "min_available_version": 0,
            "min_decryption_version": min_decryption,
            "min_encryption_version": transit_key.min_encryption_version,
            "supports_signing": true,
            "deletion_allowed": false,
            "exportable": false,
        },
        "warnings": null,
    }))
    .into_response()
}

/// `POST /v1/transit/sign/{name}`.
async fn sign(
    State(state): State<Arc<FakeState>>,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    hang_if_asked(&state).await;
    if let Some(refused) = gate(&state, &headers) {
        return refused;
    }
    let all_keys = lock(&state.keys);
    let Some(transit_key) = all_keys.get(&name) else {
        return refusal(StatusCode::BAD_REQUEST, "signing key not found");
    };
    if body["marshaling_algorithm"] != "jws"
        || body["hash_algorithm"] != "sha2-256"
        || body["prehashed"] == true
    {
        return refusal(
            StatusCode::BAD_REQUEST,
            "this fake signs only jws, sha2-256",
        );
    }
    let Some(input) = body["input"]
        .as_str()
        .and_then(|input| STANDARD.decode(input).ok())
    else {
        return refusal(StatusCode::BAD_REQUEST, "unable to decode input as base64");
    };
    let versions = &transit_key.versions;
    let latest = u64::try_from(versions.len()).unwrap_or(u64::MAX);
    let number = body["key_version"].as_u64().unwrap_or(0);
    let number = if number == 0 { latest } else { number };
    let min_decryption = transit_key.min_decryption_version;
    let min_encryption = transit_key.min_encryption_version;
    if number > latest {
        return refusal(
            StatusCode::BAD_REQUEST,
            "requested version for signing is higher than the latest key version",
        );
    }
    if number < min_decryption {
        // as OpenBao 2.7.3 answers (seen by tests/openbao.rs): HTTP 500
        return refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            "1 error occurred:\n\t* no such key version\n\n",
        );
    }
    if min_encryption > 0 && number < min_encryption {
        return refusal(
            StatusCode::BAD_REQUEST,
            "requested version for signing is less than the minimum encryption key version",
        );
    }
    let Some(version) = usize::try_from(number)
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|index| versions.get(index))
    else {
        return refusal(StatusCode::BAD_REQUEST, "no such key version");
    };
    let random = SystemRandom::new();
    let Ok(pair) = EcdsaKeyPair::from_pkcs8(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        version.key.pkcs8(),
        &random,
    ) else {
        return refusal(StatusCode::INTERNAL_SERVER_ERROR, "bad key");
    };
    // as OpenBao with prehashed=false: the input is hashed (SHA-256), then
    // signed; ring's ECDSA_P256_SHA256 does both
    let Ok(signature) = pair.sign(&random, &input) else {
        return refusal(StatusCode::INTERNAL_SERVER_ERROR, "signing failed");
    };
    state.signs.fetch_add(1, Ordering::SeqCst);
    let encoded = URL_SAFE_NO_PAD.encode(signature.as_ref());
    Json(json!({
        "data": {"signature": format!("vault:v{number}:{encoded}"), "key_version": number},
    }))
    .into_response()
}
