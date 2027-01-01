// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The signed pointer to the newest bundle, `latest.jws`, in the running
//! issuer (ADR 0043, decisions 2 to 4): the pointer key in the DID
//! document, and the route that serves the file. The issuer never signs
//! it: `portitor-issuer bundle renew` does ([`crate::bundle_renew`]).

use std::path::Path;
use std::sync::Arc;

use axum::extract::State;
use axum::response::Response;
use portitor_dcp::bundle::{
    self, MANIFEST_FILE, MAX_MANIFEST_BYTES, MAX_POINTER_BYTES, POINTER_FILE, Pointer, Validity,
};
use portitor_dcp::{Jwk, VerificationMethod};
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::Value;

use crate::Issuer;
use crate::bundle_folder::read_at_most;
use crate::bundles::{JWS_MEDIA_TYPE, push_to_list, serve_beside_versions};
use crate::config::BUNDLE_POINTER_KEY_FILE_SETTING;

/// The URL path of the signed pointer.
pub const ROUTE: &str = "/bundles/latest.jws";

/// The members of the pointer key's JWK (RFC 7518, section 6.2). Others,
/// such as `alg`, are not used.
#[derive(Deserialize)]
struct KeyFile {
    kty: String,
    crv: String,
    x: String,
    y: String,
    /// The private key: never here. Its value is not read.
    d: Option<IgnoredAny>,
}

/// The pointer's public key, from `PORTITOR_ISSUER_BUNDLE_POINTER_KEY_FILE`:
/// the JWK that `bundle renew` prints. Unlike the bundle key's file it may
/// not hold the private key: the running issuer must not be able to sign a
/// pointer.
///
/// # Errors
/// Not a JWK, a private key, or not a P-256 key.
pub fn public_key_from_text(text: &str) -> Result<Jwk, String> {
    if !text.trim_start().starts_with('{') {
        return Err(
            "must hold the public key as a JWK, as `bundle renew` prints it; a PEM file is not \
             accepted"
                .to_owned(),
        );
    }
    let file: KeyFile = serde_json::from_str(text).map_err(|e| format!("not a JWK: {e}"))?;
    if file.d.is_some() {
        return Err("holds the private key (\"d\"): give only the public key".to_owned());
    }
    let key = Jwk::EC {
        crv: file.crv,
        x: file.x,
        y: file.y,
    };
    if file.kty == "EC" && key.is_p256() {
        Ok(key)
    } else {
        Err("not a P-256 (ES256) public key".to_owned())
    }
}

/// Reads the pointer key's file (see [`public_key_from_text`]).
///
/// # Errors
/// The file cannot be read, or holds no usable key.
pub fn read_public_key(path: &Path) -> Result<Jwk, String> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        format!(
            "{BUNDLE_POINTER_KEY_FILE_SETTING}: cannot read {}: {e}",
            path.display()
        )
    })?;
    public_key_from_text(&text).map_err(|e| format!("{BUNDLE_POINTER_KEY_FILE_SETTING}: {e}"))
}

/// The pointer key may be online, so it must be no other key of the
/// issuer: not the bundle key, and none of the `credential_keys` its DID
/// document lists, retired ones included.
///
/// # Errors
/// It is one of them.
pub fn check_own_key(
    pointer_key: &Jwk,
    bundle_key: Option<&Jwk>,
    credential_keys: &[Jwk],
) -> Result<(), String> {
    let other = if bundle_key == Some(pointer_key) {
        "the bundle key"
    } else if credential_keys.contains(pointer_key) {
        "a credential key"
    } else {
        return Ok(());
    };
    Err(format!(
        "{BUNDLE_POINTER_KEY_FILE_SETTING}: the pointer key must not be {other}"
    ))
}

/// Adds the pointer key to the DID document of `did`, under
/// `verificationMethod` **only**. A verifier accepts a credential signed
/// with any key under `assertionMethod`, and this key may be online.
pub fn add_to_document(document: &mut Value, did: &str, public_key: &Jwk) {
    let method = VerificationMethod {
        id: bundle::pointer_kid(did),
        kind: "JsonWebKey2020".to_owned(),
        controller: did.to_owned(),
        public_key_jwk: public_key.clone(),
    };
    push_to_list(document, "verificationMethod", &method);
}

/// `GET /bundles/latest.jws`: `PORTITOR_ISSUER_BUNDLE_DIR/latest.jws`, as it
/// is; 404 when there is none.
pub(crate) async fn serve(State(issuer): State<Arc<Issuer>>) -> Response {
    serve_beside_versions(&issuer, POINTER_FILE, JWS_MEDIA_TYPE).await
}

/// Checks the pointer in the folder `bundles` as a connector will, at
/// `now` (seconds since 1970): signed by the pointer key `public_key` of
/// `did`, not expired, and naming a version whose `manifest.json` is there
/// with the digest the pointer gives.
///
/// # Errors
/// Why connectors cannot use it.
pub fn check_file(
    bundles: &Path,
    public_key: &Jwk,
    did: &str,
    now: u64,
) -> Result<Pointer, String> {
    let bytes = read_at_most(&bundles.join(POINTER_FILE), MAX_POINTER_BYTES)?;
    let jws = String::from_utf8_lossy(&bytes);
    let pointer = bundle::verify_pointer(&jws, public_key, did).map_err(|e| e.to_string())?;
    if pointer.validity(now).map_err(|e| e.to_string())? == Validity::Expired {
        return Err(format!("{POINTER_FILE}: expired at {}", pointer.expires));
    }
    // the version is a safe folder name: reading the pointer checked it
    let manifest = bundles.join(&pointer.version).join(MANIFEST_FILE);
    let manifest = read_at_most(&manifest, MAX_MANIFEST_BYTES)?;
    if bundle::sha256_hex(&manifest) != pointer.manifest_sha256 {
        return Err(format!(
            "{POINTER_FILE}: version {} has another {MANIFEST_FILE} than the one it was signed for",
            pointer.version
        ));
    }
    Ok(pointer)
}

/// Logs at start whether connectors can use the pointer in `bundles`.
/// It never stops the start: the DID document and the credentials matter
/// more, and a new pointer can be written while the issuer runs.
pub fn log_at_start(bundles: &Path, public_key: Option<&Jwk>, did: &str, now: u64) {
    match public_key.map(|key| check_file(bundles, key, did, now)) {
        Some(Ok(pointer)) => tracing::info!(
            version = %pointer.version,
            expires = %pointer.expires,
            "the bundle pointer is good"
        ),
        Some(Err(reason)) => tracing::error!(
            %reason,
            "connectors cannot use the bundle pointer; run bundle renew"
        ),
        None if bundles.join(POINTER_FILE).exists() => tracing::warn!(
            "the bundle folder has a {POINTER_FILE}, but {BUNDLE_POINTER_KEY_FILE_SETTING} is \
             not set: connectors do not read it"
        ),
        None => {}
    }
}
