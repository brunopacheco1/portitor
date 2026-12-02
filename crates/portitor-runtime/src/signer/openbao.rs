// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Adapter of the signer port: a P-256 key in the transit secrets engine
//! of `OpenBao` (ADR 0033; TD-05, R-20). The private key never leaves
//! `OpenBao`; the component asks it to sign.
//!
//! Two calls of the transit API
//! (<https://openbao.org/api-docs/secret/transit/>, checked against
//! `OpenBao` 2.7.3: `website/content/docs/api/secret/transit.mdx` and
//! `internal/builtin/logical/transit/path_keys.go`,
//! `path_sign_verify.go`, `sdk/helper/keysutil/policy.go` at tag
//! `v2.7.3`):
//!
//! - "Read key", `GET /v1/<mount>/keys/<name>`: the key's `type`
//!   (`ecdsa-p256`), `latest_version`, `min_decryption_version`,
//!   `min_encryption_version`, and `keys`, a map from each version
//!   number to its `public_key` (PEM, `-----BEGIN PUBLIC KEY-----`) and
//!   `creation_time` (RFC 3339, UTC). For a signing key,
//!   `min_decryption_version` is "the minimum version of signature that
//!   can be verified against", so the DID document lists the versions
//!   from it to `latest_version`. `min_encryption_version` is the oldest
//!   version that may sign (0: any).
//! - "Sign data", `POST /v1/<mount>/sign/<name>` with `input` (base64 of
//!   the bytes to sign; `OpenBao` hashes them with `hash_algorithm`
//!   unless `prehashed` is true), `key_version`, `hash_algorithm`
//!   (`sha2-256`) and `marshaling_algorithm` (`jws`: the signature is
//!   `r || s`, "the version used by JWS", in base64url without padding).
//!   The answer's `signature` is `vault:v<version>:<signature>`.
//!
//! A token goes in `Authorization: Bearer <token>`, which `OpenBao`
//! accepts as well as `X-Vault-Token` (<https://openbao.org/docs/api/>,
//! "Authentication"). The token is read from its file for every call, so
//! a token that `OpenBao` Agent renews in the file is used at once.
//!
//! Which version signs is [`super::key_versions::signing_version`]: a
//! new version only once it is older than the signing delay. The list of
//! versions is kept in memory for at most [`KEY_LIST_CACHE`] (and at
//! most a quarter of the delay): that only saves calls, it never decides
//! which version signs.
//!
//! Every call waits at most [`CALL_TIMEOUT`]. When `OpenBao` does not
//! answer, answers 5xx (for example 503 while sealed), 429, or refuses
//! the token (401, 403), the error is [`SignError::Unavailable`]: routes
//! answer HTTP 503, and the readiness check `key` fails with the reason.
//!
//! The bundle key (ADR 0005) in `OpenBao` is [`bundle_key`]: the same
//! calls (`TransitKey`), one version, a `kid` the caller gives.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use portitor_dcp::{Jwk, Unsigned};
use serde::{Deserialize, Serialize};

use super::key_versions::{VersionTime, signing_version};
use super::{InvalidSetting, KeySigner, PublicKeys, SignError};
use crate::BoxFuture;
use crate::did_document::key_id;
use crate::http::{AnswerLimits, HttpError, HttpSender, Sender as _};
use crate::settings;

pub mod bundle_key;

/// The base URL of `OpenBao`, for example `https://openbao.internal:8200`.
pub const URL_SETTING: &str = "PORTITOR_OPENBAO_URL";
/// The file that holds the `OpenBao` token (required with the URL).
pub const TOKEN_FILE_SETTING: &str = "PORTITOR_OPENBAO_TOKEN_FILE";
/// A PEM file of the CAs that `OpenBao`'s TLS certificate chains to
/// (optional; without it, the system's CA certificates).
pub const CA_FILE_SETTING: &str = "PORTITOR_OPENBAO_CA_FILE";
/// Where the transit secrets engine is mounted (default
/// [`DEFAULT_MOUNT`]).
pub const MOUNT_SETTING: &str = "PORTITOR_OPENBAO_TRANSIT_MOUNT";
/// The name of the transit key (required with the URL).
pub const KEY_SETTING: &str = "PORTITOR_OPENBAO_KEY";
/// How long a new key version waits before it signs, in seconds
/// (default [`DEFAULT_SIGNING_DELAY_SECONDS`]).
pub const SIGNING_DELAY_SETTING: &str = "PORTITOR_OPENBAO_SIGNING_DELAY_SECONDS";

/// The transit mount unless [`MOUNT_SETTING`] says otherwise: `OpenBao`'s
/// own default path (`bao secrets enable transit`).
pub const DEFAULT_MOUNT: &str = "transit";

/// The signing delay unless [`SIGNING_DELAY_SETTING`] says otherwise:
/// 300 seconds, the default time another Portitor reuses a DID document
/// (`PORTITOR_DID_CACHE_SECONDS`, [`crate::did::DEFAULT_SECONDS`]).
pub const DEFAULT_SIGNING_DELAY_SECONDS: u64 = 300;

/// The longest signing delay: one day.
pub const MAX_SIGNING_DELAY_SECONDS: u64 = 86_400;

/// How long one call to `OpenBao` may take, answer included. Short: a
/// route that signs waits for it, and the readiness check is cut off
/// after [`crate::health::CHECK_TIMEOUT`].
pub const CALL_TIMEOUT: Duration = Duration::from_secs(2);

/// The longest one signature of [`OpenBaoSigner`] may take: four calls
/// of [`CALL_TIMEOUT`] (read the versions and sign; when the signature
/// is refused, read them again and sign once more). Work that must end
/// before a lease or reservation does counts with it (the issuer's
/// outbox and credential reservations). The PEM adapter signs at once.
pub const LONGEST_SIGN: Duration = Duration::from_secs(4 * CALL_TIMEOUT.as_secs());

/// The longest time the list of key versions is reused. It is also at
/// most a quarter of the signing delay ([`key_list_cache_time`]):
/// a new version then shows in the DID document of every replica long
/// before any replica signs with it.
pub const KEY_LIST_CACHE: Duration = Duration::from_secs(5);

/// The largest answer read from `OpenBao`: a key read lists every
/// version (about 300 bytes each), so this holds several hundred.
const MAX_ANSWER_BYTES: usize = 256 * 1024;

/// The key type this adapter signs with: ES256 needs P-256.
const KEY_TYPE: &str = "ecdsa-p256";

/// Where the key is in `OpenBao`, and how the component reaches it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenBaoSettings {
    /// The base URL, without a trailing slash ([`URL_SETTING`]).
    pub url: String,
    /// The token file ([`TOKEN_FILE_SETTING`]).
    pub token_file: PathBuf,
    /// The CA file, if set ([`CA_FILE_SETTING`]).
    pub ca_file: Option<PathBuf>,
    /// The transit mount, without slashes around it ([`MOUNT_SETTING`]).
    pub mount: String,
    /// The transit key's name ([`KEY_SETTING`]).
    pub key: String,
    /// The signing delay, in seconds ([`SIGNING_DELAY_SETTING`]).
    pub signing_delay_seconds: u64,
}

impl OpenBaoSettings {
    /// The `OpenBao` settings read with `var`: `None` when
    /// [`URL_SETTING`] is not set (the key is then in a PEM file). The
    /// URL must be `https://`, or `http://` when `allow_http`
    /// (`PORTITOR_ALLOW_HTTP`, tests only).
    ///
    /// # Errors
    /// The URL is set and a required setting is missing, or a setting is
    /// invalid; or the URL is not set but another `OpenBao` setting is
    /// (most likely a mistake: the component would use its key file).
    pub fn from_vars(
        var: impl Fn(&str) -> Option<std::ffi::OsString>,
        allow_http: bool,
    ) -> Result<Option<Self>, InvalidSetting> {
        Self::read(var, allow_http, KeyName::FromSetting)
    }

    /// The `OpenBao` settings read with `var`, for the transit key `key`
    /// that the option `option` of a command names (`--openbao-key` of
    /// `bundle build`): [`KEY_SETTING`] is not read. `None` when
    /// [`URL_SETTING`] is not set.
    ///
    /// # Errors
    /// As [`OpenBaoSettings::from_vars`]; a wrong `key` names `option`.
    pub fn for_key(
        var: impl Fn(&str) -> Option<std::ffi::OsString>,
        allow_http: bool,
        key: &str,
        option: &'static str,
    ) -> Result<Option<Self>, InvalidSetting> {
        Self::read(var, allow_http, KeyName::Given { key, option })
    }

    /// The same `OpenBao`, token, mount and signing delay, for another
    /// transit key `key`, which the setting `setting` names.
    ///
    /// # Errors
    /// `key` is not a name we accept.
    pub fn with_key(&self, key: &str, setting: &'static str) -> Result<Self, InvalidSetting> {
        check_key_name(key, setting)?;
        Ok(Self {
            key: key.to_owned(),
            ..self.clone()
        })
    }

    fn read(
        var: impl Fn(&str) -> Option<std::ffi::OsString>,
        allow_http: bool,
        key_name: KeyName<'_>,
    ) -> Result<Option<Self>, InvalidSetting> {
        let text = |name: &str| settings::text(&var, name);
        let Some(url) = text(URL_SETTING) else {
            for name in [
                TOKEN_FILE_SETTING,
                CA_FILE_SETTING,
                MOUNT_SETTING,
                KEY_SETTING,
                SIGNING_DELAY_SETTING,
            ] {
                if text(name).is_some() {
                    return Err(InvalidSetting::new(
                        name,
                        &format!("is set, but {URL_SETTING} is not; set both, or neither"),
                    ));
                }
            }
            return Ok(None);
        };
        if !crate::http::outbound_url_allowed(&url, allow_http) {
            return Err(InvalidSetting::new(
                URL_SETTING,
                "must be an https:// URL (http:// only with PORTITOR_ALLOW_HTTP)",
            ));
        }
        let url = url.trim_end_matches('/').to_owned();
        if url.contains(['?', '#']) {
            return Err(InvalidSetting::new(
                URL_SETTING,
                "must be a base URL, without a query or fragment",
            ));
        }
        let required = |name: &'static str| {
            text(name)
                .ok_or_else(|| InvalidSetting::new(name, &format!("required with {URL_SETTING}")))
        };
        let token_file = PathBuf::from(required(TOKEN_FILE_SETTING)?);
        let ca_file = text(CA_FILE_SETTING).map(PathBuf::from);
        let mount = text(MOUNT_SETTING).unwrap_or_else(|| DEFAULT_MOUNT.to_owned());
        let mount = mount.trim_matches('/').to_owned();
        if !is_mount_path(&mount) {
            return Err(InvalidSetting::new(
                MOUNT_SETTING,
                "must be a path of letters, digits, '-', '_' and '.', separated by '/'",
            ));
        }
        let key = match key_name {
            KeyName::FromSetting => {
                let key = required(KEY_SETTING)?;
                check_key_name(&key, KEY_SETTING)?;
                key
            }
            KeyName::Given { key, option } => {
                check_key_name(key, option)?;
                key.to_owned()
            }
        };
        let signing_delay_seconds = settings::bounded_number(
            SIGNING_DELAY_SETTING,
            text(SIGNING_DELAY_SETTING).as_deref(),
            0..=MAX_SIGNING_DELAY_SECONDS,
            DEFAULT_SIGNING_DELAY_SECONDS,
        )
        .map_err(|e| InvalidSetting::new(SIGNING_DELAY_SETTING, &e))?;
        Ok(Some(Self {
            url,
            token_file,
            ca_file,
            mount,
            key,
            signing_delay_seconds,
        }))
    }
}

/// Where the transit key's name comes from.
#[derive(Clone, Copy)]
enum KeyName<'a> {
    /// [`KEY_SETTING`].
    FromSetting,
    /// Given by the caller, from its `option`.
    Given { key: &'a str, option: &'static str },
}

/// `key` is a transit key name we accept ([`is_name`]); otherwise the
/// error names `setting`.
///
/// # Errors
/// It is not.
pub fn check_key_name(key: &str, setting: &'static str) -> Result<(), InvalidSetting> {
    if is_name(key) {
        Ok(())
    } else {
        Err(InvalidSetting::new(
            setting,
            "must be a name of letters, digits, '-', '_' and '.'",
        ))
    }
}

/// Whether `name` is a transit key name we accept: letters, digits,
/// `-`, `_` and `.`, not empty, not `.` or `..`. `OpenBao` accepts a
/// little more (its `GenericNameRegex`); this keeps the name safe in a
/// URL path.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Whether `mount` is one or more names ([`is_name`]) separated by `/`.
fn is_mount_path(mount: &str) -> bool {
    mount.split('/').all(is_name)
}

/// One live version of the key: listed in the DID document.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LiveVersion {
    number: u64,
    /// Seconds since 1970, from `OpenBao`'s clock.
    created: i64,
    key: Jwk,
}

/// The live versions of the key, oldest first, and the oldest version
/// that may sign.
#[derive(Debug, Clone, PartialEq, Eq)]
struct KeyVersions {
    live: Vec<LiveVersion>,
    min_signing: u64,
}

impl KeyVersions {
    /// The version that signs at `now`
    /// ([`super::key_versions::signing_version`]).
    fn signing(&self, now: i64, delay_seconds: u64) -> Option<&LiveVersion> {
        let mut times = Vec::new();
        for version in &self.live {
            times.push(VersionTime {
                number: version.number,
                created: version.created,
            });
        }
        let number = signing_version(&times, self.min_signing, now, delay_seconds)?;
        self.live.iter().find(|version| version.number == number)
    }
}

/// The answer to "Read key" (only the fields used).
#[derive(Debug, Deserialize)]
struct ReadKeyAnswer {
    data: ReadKeyData,
}

#[derive(Debug, Deserialize)]
struct ReadKeyData {
    #[serde(rename = "type")]
    key_type: String,
    latest_version: u64,
    min_decryption_version: u64,
    min_encryption_version: u64,
    /// Version number (as text) to the version's public key.
    keys: std::collections::BTreeMap<String, KeyVersionEntry>,
}

#[derive(Debug, Deserialize)]
struct KeyVersionEntry {
    public_key: String,
    creation_time: String,
}

/// The body of "Sign data".
#[derive(Debug, Serialize)]
struct SignRequest<'a> {
    input: String,
    key_version: u64,
    hash_algorithm: &'a str,
    marshaling_algorithm: &'a str,
    prehashed: bool,
}

/// The answer to "Sign data" (only the field used).
#[derive(Debug, Deserialize)]
struct SignAnswer {
    data: SignData,
}

#[derive(Debug, Deserialize)]
struct SignData {
    signature: String,
}

/// One transit key of `OpenBao` and how to reach it: the calls that
/// [`OpenBaoSigner`] and [`bundle_key::OpenBaoBundleKey`] both make.
struct TransitKey {
    settings: OpenBaoSettings,
    sender: HttpSender,
    /// How long the list of versions is reused.
    cache_time: Duration,
    /// The last list of versions read, and when.
    cache: Mutex<Option<(Instant, Arc<KeyVersions>)>>,
}

impl TransitKey {
    /// The key `settings` name, its versions reused for `cache_time`.
    /// Makes no call yet.
    ///
    /// # Errors
    /// The HTTP client cannot be built, or the CA file cannot be read.
    fn new(
        settings: OpenBaoSettings,
        allow_http: bool,
        cache_time: Duration,
    ) -> Result<Self, String> {
        let sender = match &settings.ca_file {
            Some(file) => HttpSender::for_operator_url_with_ca_file(allow_http, file)
                .map_err(|e| format!("{CA_FILE_SETTING}: {e}"))?,
            None => HttpSender::for_operator_urls(allow_http)?,
        };
        Ok(Self {
            settings,
            sender,
            cache_time,
            cache: Mutex::new(None),
        })
    }

    fn keys_url(&self) -> String {
        format!(
            "{}/v1/{}/keys/{}",
            self.settings.url, self.settings.mount, self.settings.key
        )
    }

    fn sign_url(&self) -> String {
        format!(
            "{}/v1/{}/sign/{}",
            self.settings.url, self.settings.mount, self.settings.key
        )
    }

    /// The `Authorization` header value, with the token read from its
    /// file now.
    fn authorization(&self) -> Result<String, SignError> {
        let token = read_token(&self.settings.token_file)?;
        Ok(format!("Bearer {token}"))
    }

    /// The live versions: from the cache if it is recent enough,
    /// otherwise read from `OpenBao`.
    async fn versions(&self) -> Result<Arc<KeyVersions>, SignError> {
        {
            let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((read_at, versions)) = cache.as_ref()
                && read_at.elapsed() < self.cache_time
            {
                return Ok(Arc::clone(versions));
            }
        }
        let versions = Arc::new(self.read_versions().await?);
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        *cache = Some((Instant::now(), Arc::clone(&versions)));
        Ok(versions)
    }

    /// Forgets the cached versions: the next call reads them again.
    fn forget_versions(&self) {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        *cache = None;
    }

    /// "Read key": the live versions.
    async fn read_versions(&self) -> Result<KeyVersions, SignError> {
        let url = self.keys_url();
        let authorization = self.authorization()?;
        let limits = AnswerLimits {
            max_bytes: MAX_ANSWER_BYTES,
            timeout: CALL_TIMEOUT,
        };
        let answer = self
            .sender
            .get_authorized_within(&url, &authorization, limits)
            .await
            .map_err(|e| call_error("reading the key from OpenBao", &e))?;
        let answer: ReadKeyAnswer = serde_json::from_slice(&answer.body)
            .map_err(|e| SignError::Failed(format!("OpenBao's answer to reading the key: {e}")))?;
        live_versions(&answer.data)
    }

    /// "Sign data" with `version`, as the key `kid`: the compact JWS.
    async fn sign_with(
        &self,
        version: &LiveVersion,
        kid: &str,
        unsigned: &Unsigned,
    ) -> Result<String, SignFailure> {
        let signing_input = unsigned
            .signing_input(kid)
            .map_err(|e| SignError::Failed(e.to_string()))?;
        let request = SignRequest {
            input: STANDARD.encode(signing_input.as_bytes()),
            key_version: version.number,
            hash_algorithm: "sha2-256",
            marshaling_algorithm: "jws",
            prehashed: false,
        };
        let body = serde_json::to_value(&request).map_err(|e| SignError::Failed(e.to_string()))?;
        let authorization = self.authorization()?;
        let limits = AnswerLimits {
            max_bytes: MAX_ANSWER_BYTES,
            timeout: CALL_TIMEOUT,
        };
        let answer = match self
            .sender
            .post_authorized_within(&self.sign_url(), &body, &authorization, limits)
            .await
        {
            Ok(answer) => answer,
            Err(error) => {
                let refused = matches!(error, HttpError::Status(_) | HttpError::StatusWithBody(..));
                let error = call_error("signing with OpenBao", &error);
                return Err(SignFailure { error, refused });
            }
        };
        let answer: SignAnswer = serde_json::from_slice(&answer.body)
            .map_err(|e| SignError::Failed(format!("OpenBao's answer to signing: {e}")))?;
        let signature = signature_bytes(&answer.data.signature, version.number)?;
        let jws = Unsigned::compact(&signing_input, &signature);
        // a signature that does not verify with the listed key would be
        // refused by every verifier: say so here instead
        let parsed =
            portitor_dcp::Jws::parse(&jws).map_err(|e| SignError::Failed(e.to_string()))?;
        parsed.verify(&version.key).map_err(|e| {
            SignError::Failed(format!(
                "OpenBao's signature does not verify with version {}: {e}",
                version.number
            ))
        })?;
        Ok(jws)
    }
}

/// Why "Sign data" gave no signature.
#[derive(Debug)]
struct SignFailure {
    error: SignError,
    /// `OpenBao` answered the call with an error status: it is up, but
    /// would not sign with that version. `OpenBao` 2.7.3 answers HTTP
    /// 500 "no such key version" for a version below
    /// `min_decryption_version` (seen in `tests/openbao.rs`), so the
    /// status alone does not tell a refused version from a server
    /// fault.
    refused: bool,
}

impl From<SignError> for SignFailure {
    /// A failure without a refusal by `OpenBao`: before the call, or in
    /// what it answered.
    fn from(error: SignError) -> Self {
        Self {
            error,
            refused: false,
        }
    }
}

/// Adapter: signs with a transit key of `OpenBao`.
pub struct OpenBaoSigner {
    did: String,
    transit: TransitKey,
    /// Public keys of PEM files (`*_RETIRED_KEY_FILES`), listed but never
    /// signing: keys used before the move to `OpenBao`.
    retired: Vec<Jwk>,
}

/// Shows where the key is, never the token.
impl std::fmt::Debug for OpenBaoSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let settings = &self.transit.settings;
        f.debug_struct("OpenBaoSigner")
            .field("did", &self.did)
            .field("url", &settings.url)
            .field("mount", &settings.mount)
            .field("key", &settings.key)
            .finish_non_exhaustive()
    }
}

impl OpenBaoSigner {
    /// Signs for `did` with the key `settings` name; lists the `retired`
    /// public keys too (keys of PEM files that signed before). Makes no
    /// call yet.
    ///
    /// # Errors
    /// The HTTP client cannot be built, or the CA file cannot be read.
    pub fn new(
        did: &str,
        settings: OpenBaoSettings,
        retired: Vec<Jwk>,
        allow_http: bool,
    ) -> Result<Self, String> {
        let cache_time = key_list_cache_time(&settings);
        Ok(Self {
            did: did.to_owned(),
            transit: TransitKey::new(settings, allow_http, cache_time)?,
            retired,
        })
    }

    /// The version that signs now, and the public keys to list.
    async fn current(&self) -> Result<(LiveVersion, PublicKeys), SignError> {
        let versions = self.transit.versions().await?;
        let now = i64::try_from(crate::system::now_secs()).unwrap_or(i64::MAX);
        let delay_seconds = self.transit.settings.signing_delay_seconds;
        let Some(signing) = versions.signing(now, delay_seconds) else {
            return Err(SignError::Failed(
                "OpenBao lists no key version that may sign".to_owned(),
            ));
        };
        let signing = signing.clone();
        // newest first, then the retired keys of PEM files
        let mut listed: Vec<Jwk> = Vec::new();
        for version in versions.live.iter().rev() {
            listed.push(version.key.clone());
        }
        for key in &self.retired {
            if !listed.contains(key) {
                listed.push(key.clone());
            }
        }
        let keys = PublicKeys {
            signing: signing.key.clone(),
            listed,
        };
        Ok((signing, keys))
    }

    /// "Sign data" with `version`, as its key id in the DID document
    /// ([`key_id`]).
    async fn sign_with(
        &self,
        version: &LiveVersion,
        unsigned: &Unsigned,
    ) -> Result<String, SignFailure> {
        let kid = key_id(&self.did, &version.key);
        self.transit.sign_with(version, &kid, unsigned).await
    }

    /// Reads the versions once: at start, to check the settings.
    ///
    /// # Errors
    /// [`SignError::Unavailable`] when `OpenBao` does not answer (the
    /// component may start; its readiness check says so);
    /// [`SignError::Failed`] for a key that is missing, of another type,
    /// or has no version that may sign (the component should not start).
    pub async fn check_key(&self) -> Result<PublicKeys, SignError> {
        let (_, keys) = self.current().await?;
        Ok(keys)
    }
}

/// How long the list of versions of the key `settings` name is reused:
/// [`KEY_LIST_CACHE`], or a quarter of the signing delay if that is
/// shorter (no reuse with a delay of 0).
#[must_use]
pub fn key_list_cache_time(settings: &OpenBaoSettings) -> Duration {
    let quarter = Duration::from_secs(settings.signing_delay_seconds) / 4;
    quarter.min(KEY_LIST_CACHE)
}

impl KeySigner for OpenBaoSigner {
    fn did(&self) -> &str {
        &self.did
    }

    fn keys(&self) -> BoxFuture<'_, Result<PublicKeys, SignError>> {
        Box::pin(async move {
            let (_, keys) = self.current().await?;
            Ok(keys)
        })
    }

    fn sign<'a>(&'a self, unsigned: &'a Unsigned) -> BoxFuture<'a, Result<String, SignError>> {
        Box::pin(async move {
            let (version, _) = self.current().await?;
            let failure = match self.sign_with(&version, unsigned).await {
                Ok(jws) => return Ok(jws),
                Err(failure) => failure,
            };
            // OpenBao refused the call: the operator may have raised the
            // minimum version since the list was read ("no such key
            // version", HTTP 500 in OpenBao 2.7.3). Read the list again;
            // if another version signs now, try once more with it. No
            // answer at all is not tried again: OpenBao is not there.
            if !failure.refused {
                return Err(failure.error);
            }
            self.transit.forget_versions();
            let (now_signing, _) = self.current().await?;
            if now_signing.number == version.number {
                return Err(failure.error);
            }
            self.sign_with(&now_signing, unsigned)
                .await
                .map_err(|failure| failure.error)
        })
    }
}

/// The token in `file`, without the spaces and line ends around it.
///
/// # Errors
/// The file cannot be read or is empty: [`SignError::Unavailable`], as
/// `OpenBao` Agent may be about to write it. The error names the file,
/// never its content.
fn read_token(file: &Path) -> Result<String, SignError> {
    let text = std::fs::read_to_string(file).map_err(|e| {
        SignError::Unavailable(format!(
            "{TOKEN_FILE_SETTING}: cannot read {}: {e}",
            file.display()
        ))
    })?;
    let token = text.trim();
    if token.is_empty() {
        return Err(SignError::Unavailable(format!(
            "{TOKEN_FILE_SETTING}: {} is empty",
            file.display()
        )));
    }
    Ok(token.to_owned())
}

/// The error of a failed call: [`SignError::Unavailable`] when trying
/// again later may work (no answer, 5xx, 408, 429) or the token is
/// refused (401, 403: a token that expired, which `OpenBao` Agent
/// renews); [`SignError::Failed`] otherwise (for example 400 or 404: a
/// wrong key name or version).
fn call_error(what: &str, error: &HttpError) -> SignError {
    let token_refused = matches!(
        error,
        HttpError::Status(401 | 403) | HttpError::StatusWithBody(401 | 403, _)
    );
    if error.is_temporary() || token_refused {
        SignError::Unavailable(format!("{what}: {error}"))
    } else {
        SignError::Failed(format!("{what}: {error}"))
    }
}

/// The live versions of `data`: from `min_decryption_version` to
/// `latest_version`, each with its public key and creation time.
///
/// # Errors
/// The key is not `ecdsa-p256`, a live version is missing from `keys`,
/// or a public key or time cannot be read.
fn live_versions(data: &ReadKeyData) -> Result<KeyVersions, SignError> {
    if data.key_type != KEY_TYPE {
        return Err(SignError::Failed(format!(
            "the OpenBao key is of type {:?}; it must be {KEY_TYPE} (ES256)",
            data.key_type
        )));
    }
    // OpenBao keeps min_decryption_version at 1 or more; 0 is read as 1
    let first = data.min_decryption_version.max(1);
    let mut live = Vec::new();
    for number in first..=data.latest_version {
        let Some(entry) = data.keys.get(&number.to_string()) else {
            return Err(SignError::Failed(format!(
                "OpenBao does not list version {number} of the key"
            )));
        };
        let key = portitor_dcp::x509::public_key_pem(&entry.public_key)
            .map_err(|e| SignError::Failed(format!("the public key of version {number}: {e}")))?;
        let Some(created) = portitor_time::timestamp_seconds(&entry.creation_time) else {
            return Err(SignError::Failed(format!(
                "the creation time of version {number} is not a date and time: {:?}",
                entry.creation_time
            )));
        };
        live.push(LiveVersion {
            number,
            created,
            key,
        });
    }
    Ok(KeyVersions {
        live,
        // a version below min_encryption_version may not sign
        min_signing: first.max(data.min_encryption_version),
    })
}

/// The signature bytes of `signature`, `vault:v<version>:<base64url>`,
/// signed by `version`: `r || s`, 64 bytes.
///
/// # Errors
/// Another prefix or version, bad base64url, or not 64 bytes.
fn signature_bytes(signature: &str, version: u64) -> Result<Vec<u8>, SignError> {
    let prefix = format!("vault:v{version}:");
    let Some(encoded) = signature.strip_prefix(&prefix) else {
        return Err(SignError::Failed(format!(
            "OpenBao's signature does not start with {prefix}"
        )));
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| SignError::Failed("OpenBao's signature is not base64url".to_owned()))?;
    if bytes.len() != 64 {
        return Err(SignError::Failed(format!(
            "OpenBao's signature has {} bytes; an ES256 signature has 64",
            bytes.len()
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
