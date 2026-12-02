// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The key that signs for a component (the identity component, the
//! issuer): the [`KeySigner`] port, and the [`FileSigner`] adapter, a
//! P-256 key read from a PEM file (the default). A key store such as
//! `OpenBao` is another adapter (ADR 0033, TD-05, R-20).
//!
//! The domain code builds what is signed ([`portitor_dcp::Unsigned`]);
//! the port picks the key version that signs now, adds its `kid` (the
//! key's id in the DID document, [`key_id`]) and signs. The DID document
//! lists every key the port names ([`PublicKeys::listed`]), so what an
//! older version signed keeps verifying.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use portitor_dcp::{Jwk, SigningKey, Unsigned};

use crate::BoxFuture;
use crate::did_document::key_id;

pub mod key_versions;
pub mod openbao;

/// A setting that is missing or wrong: its name, and what is wrong,
/// written to follow the name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{name}: {problem}")]
pub struct InvalidSetting {
    /// The environment variable.
    pub name: &'static str,
    /// What is wrong with it.
    pub problem: String,
}

impl InvalidSetting {
    /// The setting `name` is wrong: `problem`.
    #[must_use]
    pub fn new(name: &'static str, problem: &str) -> Self {
        Self {
            name,
            problem: problem.to_owned(),
        }
    }
}

/// Where a component's key is, as its settings say (ADR 0033).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    /// A PEM file (the default), the component's key file setting
    /// (`PORTITOR_IDENTITY_KEY_FILE`, `PORTITOR_ISSUER_KEY_FILE`).
    File(PathBuf),
    /// A transit key of `OpenBao` (`PORTITOR_OPENBAO_URL` and the other
    /// `PORTITOR_OPENBAO_*` settings).
    OpenBao(openbao::OpenBaoSettings),
}

/// Where the key is, read with `var`: in `OpenBao` when
/// `PORTITOR_OPENBAO_URL` is set, otherwise in the PEM file of the
/// setting `key_file_setting`. `allow_http`: `PORTITOR_ALLOW_HTTP`.
///
/// # Errors
/// Both or neither are set (a key file next to `OpenBao` would leave the
/// operator unsure which key signs), or an `OpenBao` setting is wrong
/// ([`openbao::OpenBaoSettings::from_vars`]).
pub fn key_source(
    var: impl Fn(&str) -> Option<OsString>,
    key_file_setting: &'static str,
    allow_http: bool,
) -> Result<KeySource, InvalidSetting> {
    let key_file = crate::settings::text(&var, key_file_setting);
    let openbao = openbao::OpenBaoSettings::from_vars(&var, allow_http)?;
    match (openbao, key_file) {
        (Some(_), Some(_)) => Err(InvalidSetting::new(
            key_file_setting,
            &format!(
                "must not be set with {}: the key is in OpenBao; unset one of them",
                openbao::URL_SETTING
            ),
        )),
        (Some(settings), None) => Ok(KeySource::OpenBao(settings)),
        (None, Some(file)) => Ok(KeySource::File(PathBuf::from(file))),
        (None, None) => Err(InvalidSetting::new(
            key_file_setting,
            &format!(
                "required (or {} for a key in OpenBao)",
                openbao::URL_SETTING
            ),
        )),
    }
}

/// The names of a component's key settings, for error texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySettingNames {
    /// The key file (`PORTITOR_IDENTITY_KEY_FILE`).
    pub key_file: &'static str,
    /// The retired key files (`PORTITOR_IDENTITY_RETIRED_KEY_FILES`).
    pub retired_key_files: &'static str,
}

/// Reads a key file off the async workers (`spawn_blocking`), so a slow
/// disk never holds a worker.
///
/// # Errors
/// The file cannot be read.
pub async fn read_key_file(path: &std::path::Path) -> std::io::Result<String> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || std::fs::read_to_string(path))
        .await
        .map_err(std::io::Error::other)?
}

/// The signer of `source`, for `did`: a [`FileSigner`] for a PEM file, an
/// [`openbao::OpenBaoSigner`] for `OpenBao`. Each lists the public keys
/// of `retired_key_files` too (with `OpenBao`: keys of PEM files used
/// before the move to `OpenBao`). For `OpenBao` the key is read once: a
/// key that is missing or of another type stops the start; an `OpenBao`
/// that does not answer is logged, and the component starts (its
/// readiness check `key` fails until `OpenBao` answers).
///
/// # Errors
/// A file cannot be read or is refused, or the key in `OpenBao` cannot
/// be used. The text names the setting.
pub async fn from_source(
    source: &KeySource,
    did: &str,
    names: KeySettingNames,
    retired_key_files: &[PathBuf],
    allow_http: bool,
) -> Result<Arc<dyn KeySigner>, String> {
    match source {
        KeySource::File(file) => {
            let pem = read_key_file(file)
                .await
                .map_err(|e| format!("{}: cannot read {}: {e}", names.key_file, file.display()))?;
            let key = SigningKey::from_pem(&pem).map_err(|e| format!("{}: {e}", names.key_file))?;
            let retired = crate::did_document::read_retired_keys(
                names.retired_key_files,
                retired_key_files,
                &key.public_jwk(),
            )?;
            Ok(Arc::new(FileSigner::new(did, key, retired)))
        }
        KeySource::OpenBao(settings) => {
            let retired = crate::did_document::read_public_key_files(
                names.retired_key_files,
                retired_key_files,
            )?;
            let signer = openbao::OpenBaoSigner::new(did, settings.clone(), retired, allow_http)?;
            match signer.check_key().await {
                Ok(_) => {}
                Err(SignError::Unavailable(reason)) => {
                    tracing::warn!(
                        %reason,
                        "OpenBao does not answer; starting anyway, the readiness check \
                         `key` fails until it does"
                    );
                }
                Err(SignError::Failed(reason)) => {
                    return Err(format!("{}: {reason}", openbao::KEY_SETTING));
                }
            }
            Ok(Arc::new(signer))
        }
    }
}

/// The public keys of a component, as its DID document lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKeys {
    /// The key that signs now.
    pub signing: Jwk,
    /// Every key the DID document lists: the one that signs now, keys
    /// that signed before (still listed, so what they signed keeps
    /// verifying), and a new key that does not sign yet (listed before
    /// it signs, so verifiers know it when it starts). Newest first: a
    /// key listed before another is newer (the issuer's status lists
    /// count on it, to leave a list of a newer key alone).
    pub listed: Vec<Jwk>,
}

/// Why signing, or reading the keys, failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignError {
    /// The key store does not answer, or answers too late. Trying again
    /// later may work; a route answers HTTP 503.
    #[error("the key store is not available: {0}")]
    Unavailable(String),
    /// Signing failed for another reason (a refused request, a key that
    /// cannot sign, an answer that is not a signature).
    #[error("signing failed: {0}")]
    Failed(String),
}

/// Port: signs for one component, with its DID's key.
pub trait KeySigner: Send + Sync + std::fmt::Debug {
    /// The DID whose key this is.
    fn did(&self) -> &str;

    /// The public keys to list in the DID document, and the one that
    /// signs now.
    fn keys(&self) -> BoxFuture<'_, Result<PublicKeys, SignError>>;

    /// Signs `unsigned` with the key that signs now: adds `alg: ES256` and
    /// that key's `kid` ([`key_id`]), and returns the compact JWS.
    fn sign<'a>(&'a self, unsigned: &'a Unsigned) -> BoxFuture<'a, Result<String, SignError>>;
}

/// The id, in the DID document of `signer`, of the key that signs now.
///
/// # Errors
/// The keys cannot be read.
pub async fn signing_kid(signer: &dyn KeySigner) -> Result<String, SignError> {
    let keys = signer.keys().await?;
    Ok(key_id(signer.did(), &keys.signing))
}

/// The listed public key of `signer` whose id is `kid`, if any: what a
/// token the component signed itself (for example an access token) is
/// checked with.
///
/// # Errors
/// The keys cannot be read.
pub async fn listed_key(signer: &dyn KeySigner, kid: &str) -> Result<Option<Jwk>, SignError> {
    let keys = signer.keys().await?;
    for key in keys.listed {
        if key_id(signer.did(), &key) == kid {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

/// Readiness check: `signer` signs a fixed test payload, never sent
/// anywhere, and the signature verifies with the key it names as
/// signing. With a key store, this asks the store.
///
/// # Errors
/// The keys cannot be read, signing fails, or the signature does not
/// verify.
pub async fn check(signer: &dyn KeySigner) -> Result<(), String> {
    let keys = signer.keys().await.map_err(|e| e.to_string())?;
    let payload = serde_json::json!({"purpose": "readiness check"});
    let unsigned = Unsigned::new("JWT", &payload).map_err(|e| e.to_string())?;
    let jws = signer.sign(&unsigned).await.map_err(|e| e.to_string())?;
    let parsed = portitor_dcp::Jws::parse(&jws).map_err(|e| format!("not a signed JWT: {e}"))?;
    let signed_with = parsed.kid().unwrap_or_default();
    // the signing key may change between the two calls (a new version
    // starts signing); then the signature names a key that is listed
    let key = match listed_key(signer, signed_with).await {
        Ok(Some(key)) => key,
        Ok(None) => keys.signing,
        Err(e) => return Err(e.to_string()),
    };
    parsed
        .verify(&key)
        .map_err(|e| format!("not signed by the component's key: {e}"))
}

/// The answer to a request that needed a signature and got `error`:
/// HTTP 503 when the key store does not answer (the caller may try again
/// later), HTTP 500 otherwise. Logged as "`what` failed"; the caller
/// never sees the reason.
#[must_use]
pub fn error_response(what: &str, error: &SignError) -> axum::response::Response {
    match error {
        SignError::Unavailable(_) => {
            tracing::warn!(%error, "{what} failed");
            crate::api_key::problem(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "the key store is not available; try again later",
            )
        }
        SignError::Failed(_) => crate::api_key::internal_error(what, error),
    }
}

/// Adapter: a P-256 key read from a PEM file, and the public keys of
/// retired keys (one PEM file each), listed but never signing.
pub struct FileSigner {
    did: String,
    key: SigningKey,
    kid: String,
    retired: Vec<Jwk>,
}

/// Shows the DID and the key id, never the private key.
impl std::fmt::Debug for FileSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileSigner")
            .field("did", &self.did)
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

impl FileSigner {
    /// Signs for `did` with `key`; lists the `retired` public keys too.
    #[must_use]
    pub fn new(did: &str, key: SigningKey, retired: Vec<Jwk>) -> Self {
        let kid = key_id(did, &key.public_jwk());
        Self {
            did: did.to_owned(),
            key,
            kid,
            retired,
        }
    }

    /// The id of the key in the DID document.
    #[must_use]
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The public keys of retired keys, listed but never signing.
    #[must_use]
    pub fn retired_keys(&self) -> &[Jwk] {
        &self.retired
    }

    /// Signs at once, without waiting: the key is in memory.
    ///
    /// # Errors
    /// Signing fails.
    pub fn sign_now(&self, unsigned: &Unsigned) -> Result<String, SignError> {
        self.key
            .sign_unsigned(&self.kid, unsigned)
            .map_err(|e| SignError::Failed(e.to_string()))
    }

    /// The public keys: the key, then the retired keys.
    #[must_use]
    pub fn public_keys(&self) -> PublicKeys {
        let signing = self.key.public_jwk();
        let mut listed = vec![signing.clone()];
        listed.extend(self.retired.iter().cloned());
        PublicKeys { signing, listed }
    }
}

impl KeySigner for FileSigner {
    fn did(&self) -> &str {
        &self.did
    }

    fn keys(&self) -> BoxFuture<'_, Result<PublicKeys, SignError>> {
        let keys = self.public_keys();
        Box::pin(async move { Ok(keys) })
    }

    fn sign<'a>(&'a self, unsigned: &'a Unsigned) -> BoxFuture<'a, Result<String, SignError>> {
        Box::pin(async move { self.sign_now(unsigned) })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const DID: &str = "did:web:holder.example";

    #[tokio::test]
    async fn a_file_key_signs_with_its_thumbprint_and_lists_retired_keys() {
        let key = SigningKey::generate().unwrap();
        let public = key.public_jwk();
        let retired = SigningKey::generate().unwrap().public_jwk();
        let signer = FileSigner::new(DID, key, vec![retired.clone()]);
        let keys = signer.keys().await.unwrap();
        assert_eq!(keys.signing, public);
        assert_eq!(keys.listed, vec![public.clone(), retired.clone()]);
        let kid = signing_kid(&signer).await.unwrap();
        assert_eq!(kid, format!("{DID}#{}", public.thumbprint()));
        assert_eq!(signer.kid(), kid);

        let unsigned = Unsigned::new("JWT", &serde_json::json!({"a": 1})).unwrap();
        let jws = signer.sign(&unsigned).await.unwrap();
        let parsed = portitor_dcp::Jws::parse(&jws).unwrap();
        assert_eq!(parsed.kid(), Some(kid.as_str()));
        parsed.verify(&public).unwrap();

        let retired_kid = key_id(DID, &retired);
        assert_eq!(
            listed_key(&signer, &retired_kid).await.unwrap(),
            Some(retired)
        );
        assert_eq!(listed_key(&signer, "did:web:x#y").await.unwrap(), None);
        assert_eq!(check(&signer).await, Ok(()));
    }

    #[test]
    fn debug_never_shows_the_private_key() {
        let signer = FileSigner::new(DID, SigningKey::generate().unwrap(), Vec::new());
        let shown = format!("{signer:?}");
        assert!(shown.contains(DID));
        assert!(!shown.contains("pkcs8"));
    }
}
