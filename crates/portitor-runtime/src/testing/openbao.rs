// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! A fake `OpenBao` for tests: an HTTP server on `127.0.0.1` that answers
//! the two transit calls the `OpenBao` adapter makes
//! ([`crate::signer::openbao`]), in the shape `OpenBao` 2.7.3 answers
//! them: "Read key" (`GET /v1/transit/keys/<name>`) and "Sign data"
//! (`POST /v1/transit/sign/<name>`). It keeps P-256 key versions with
//! creation times the test chooses, checks the token, and can act
//! sealed (HTTP 503).
//!
//! A test against a real `OpenBao` is `tests/openbao.rs`.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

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

/// The name of the fake's transit key.
pub const KEY_NAME: &str = "portitor-test";

/// One version of the fake key.
struct FakeVersion {
    key: SigningKey,
    /// Seconds since 1970.
    created: u64,
}

/// What the fake knows; shared with its server.
struct FakeState {
    token: Mutex<String>,
    key_type: Mutex<String>,
    versions: Mutex<Vec<FakeVersion>>,
    min_decryption_version: AtomicU64,
    min_encryption_version: AtomicU64,
    sealed: AtomicBool,
    reads: AtomicUsize,
    signs: AtomicUsize,
}

/// A running fake `OpenBao`. The server stops when this value is
/// dropped.
pub struct FakeOpenBao {
    address: SocketAddr,
    state: Arc<FakeState>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for FakeOpenBao {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl FakeOpenBao {
    /// A fake whose key has one version, made `age_seconds` ago, and
    /// that accepts `token`.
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
    #[allow(clippy::unwrap_used)]
    pub async fn start_with(token: &str, key: SigningKey, age_seconds: u64) -> Self {
        let state = Arc::new(FakeState {
            token: Mutex::new(token.to_owned()),
            key_type: Mutex::new("ecdsa-p256".to_owned()),
            versions: Mutex::new(Vec::new()),
            min_decryption_version: AtomicU64::new(1),
            min_encryption_version: AtomicU64::new(0),
            sealed: AtomicBool::new(false),
            reads: AtomicUsize::new(0),
            signs: AtomicUsize::new(0),
        });
        let router = Router::new()
            .route("/v1/transit/keys/{name}", get(read_key))
            .route("/v1/transit/sign/{name}", post(sign))
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let fake = Self {
            address,
            state,
            server,
        };
        let _ = fake.rotate_with(key, age_seconds);
        fake
    }

    /// The base URL (`http://127.0.0.1:<port>`).
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Settings for the adapter: this fake, the token in `token_file`,
    /// the default signing delay.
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

    /// Adds a version made `age_seconds` ago (`OpenBao`'s "Rotate key"),
    /// and returns its public key.
    ///
    /// # Panics
    /// When a key cannot be made.
    #[allow(clippy::unwrap_used)]
    #[must_use]
    pub fn rotate(&self, age_seconds: u64) -> Jwk {
        self.rotate_with(SigningKey::generate().unwrap(), age_seconds)
    }

    /// Like [`FakeOpenBao::rotate`], with `key` as the new version (a key
    /// of a test fixture, for example one with a certificate).
    #[must_use]
    pub fn rotate_with(&self, key: SigningKey, age_seconds: u64) -> Jwk {
        let public = key.public_jwk();
        let created = crate::system::now_secs().saturating_sub(age_seconds);
        lock(&self.state.versions).push(FakeVersion { key, created });
        public
    }

    /// Makes version `number` (from 1) `age_seconds` old.
    pub fn set_age(&self, number: u64, age_seconds: u64) {
        let mut versions = lock(&self.state.versions);
        if let Some(version) = usize::try_from(number)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|index| versions.get_mut(index))
        {
            version.created = crate::system::now_secs().saturating_sub(age_seconds);
        }
    }

    /// The public key of version `number` (from 1).
    ///
    /// # Panics
    /// When there is no such version.
    #[must_use]
    #[allow(clippy::unwrap_used)]
    pub fn public_key(&self, number: u64) -> Jwk {
        let versions = lock(&self.state.versions);
        let index = usize::try_from(number).unwrap() - 1;
        versions[index].key.public_jwk()
    }

    /// The token the fake accepts from now on.
    pub fn set_token(&self, token: &str) {
        token.clone_into(&mut lock(&self.state.token));
    }

    /// The key's type in "Read key" (`ecdsa-p256` unless changed).
    pub fn set_key_type(&self, key_type: &str) {
        key_type.clone_into(&mut lock(&self.state.key_type));
    }

    /// Sets the key's `min_decryption_version`.
    pub fn set_min_decryption_version(&self, number: u64) {
        self.state
            .min_decryption_version
            .store(number, Ordering::SeqCst);
    }

    /// Sets the key's `min_encryption_version`.
    pub fn set_min_encryption_version(&self, number: u64) {
        self.state
            .min_encryption_version
            .store(number, Ordering::SeqCst);
    }

    /// Whether the fake answers every call with HTTP 503, as a sealed
    /// `OpenBao` does.
    pub fn set_sealed(&self, sealed: bool) {
        self.state.sealed.store(sealed, Ordering::SeqCst);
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
    if let Some(refused) = gate(&state, &headers) {
        return refused;
    }
    if name != KEY_NAME {
        return (StatusCode::NOT_FOUND, Json(json!({"errors": []}))).into_response();
    }
    state.reads.fetch_add(1, Ordering::SeqCst);
    let min_decryption = state.min_decryption_version.load(Ordering::SeqCst);
    let versions = lock(&state.versions);
    let mut keys = serde_json::Map::new();
    let mut number = 0u64;
    for version in versions.iter() {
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
    let key_type = lock(&state.key_type).clone();
    Json(json!({
        "request_id": "00000000-0000-0000-0000-000000000000",
        "data": {
            "type": key_type,
            "name": KEY_NAME,
            "keys": keys,
            "latest_version": number,
            "min_available_version": 0,
            "min_decryption_version": min_decryption,
            "min_encryption_version": state.min_encryption_version.load(Ordering::SeqCst),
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
    if let Some(refused) = gate(&state, &headers) {
        return refused;
    }
    if name != KEY_NAME {
        return refusal(StatusCode::BAD_REQUEST, "signing key not found");
    }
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
    let versions = lock(&state.versions);
    let latest = u64::try_from(versions.len()).unwrap_or(u64::MAX);
    let number = body["key_version"].as_u64().unwrap_or(0);
    let number = if number == 0 { latest } else { number };
    let min_decryption = state.min_decryption_version.load(Ordering::SeqCst);
    let min_encryption = state.min_encryption_version.load(Ordering::SeqCst);
    if number > latest {
        return refusal(
            StatusCode::BAD_REQUEST,
            "requested version for signing is higher than the latest key version",
        );
    }
    if number < min_decryption {
        return refusal(StatusCode::BAD_REQUEST, "no such key version");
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
