// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The schema and vocabulary bundle key (ADR 0005) in `OpenBao` (ADR
//! 0033, "The bundle key"): its own transit key, never the issuer's
//! credential key. `portitor-issuer bundle build --openbao-key` signs
//! with it; the issuer reads its public key for the DID document.
//!
//! Unlike [`super::OpenBaoSigner`], the `kid` is not the key's
//! thumbprint: it is `<authority>#bundle-key`, given by the caller. And
//! the key has one live version: the DID document lists one bundle key,
//! so a second version would leave the bundles of one version without a
//! key to verify them. To change the bundle key, the authority makes a
//! new transit key and signs its bundles again (ADR 0043, decision 9); a
//! key with more than one live version (`min_decryption_version` below
//! `latest_version`) is refused, and the error says so (TD-16). The key
//! of the pointer to the newest bundle signs through this adapter too.

use portitor_dcp::{Jwk, Unsigned};

use super::{KeyVersions, LiveVersion, OpenBaoSettings, TransitKey, key_list_cache_time};
use crate::signer::SignError;

/// Adapter: the bundle key, a transit key of `OpenBao` with one live
/// version.
pub struct OpenBaoBundleKey {
    transit: TransitKey,
}

/// Shows where the key is, never the token.
impl std::fmt::Debug for OpenBaoBundleKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let settings = &self.transit.settings;
        f.debug_struct("OpenBaoBundleKey")
            .field("url", &settings.url)
            .field("mount", &settings.mount)
            .field("key", &settings.key)
            .finish_non_exhaustive()
    }
}

/// A signed compact JWS and the public key that verifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    /// The compact JWS.
    pub jws: String,
    /// The public key of the version that signed.
    pub public_key: Jwk,
}

impl OpenBaoBundleKey {
    /// The bundle key `settings` name. Its version is read again after
    /// [`key_list_cache_time`], as the credential key's are. Makes no call yet.
    ///
    /// # Errors
    /// The HTTP client cannot be built, or the CA file cannot be read.
    pub fn new(settings: OpenBaoSettings, allow_http: bool) -> Result<Self, String> {
        let cache_time = key_list_cache_time(&settings);
        Ok(Self {
            transit: TransitKey::new(settings, allow_http, cache_time)?,
        })
    }

    /// The transit key's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.transit.settings.key
    }

    /// The public key of the key's one live version.
    ///
    /// # Errors
    /// [`SignError::Unavailable`] when `OpenBao` does not answer;
    /// [`SignError::Failed`] for a key that is missing, of another type,
    /// or has more than one live version (TD-16).
    pub async fn public_key(&self) -> Result<Jwk, SignError> {
        let versions = self.transit.versions().await?;
        Ok(only_version(&versions, self.name())?.key.clone())
    }

    /// Signs `unsigned` as the key `kid` (`<authority>#bundle-key`) with
    /// the key's one live version.
    ///
    /// # Errors
    /// As [`OpenBaoBundleKey::public_key`]; or the version may not sign
    /// (below `min_encryption_version`), or signing fails.
    pub async fn sign(&self, kid: &str, unsigned: &Unsigned) -> Result<Signed, SignError> {
        let versions = self.transit.versions().await?;
        let version = only_version(&versions, self.name())?;
        if version.number < versions.min_signing {
            return Err(SignError::Failed(format!(
                "version {} of the OpenBao key {} may not sign (min_encryption_version {})",
                version.number,
                self.name(),
                versions.min_signing
            )));
        }
        let jws = self
            .transit
            .sign_with(version, kid, unsigned)
            .await
            .map_err(|failure| failure.error)?;
        Ok(Signed {
            jws,
            public_key: version.key.clone(),
        })
    }
}

/// The one live version of the key `name`.
///
/// # Errors
/// None, or more than one (TD-16).
fn only_version<'v>(versions: &'v KeyVersions, name: &str) -> Result<&'v LiveVersion, SignError> {
    match versions.live.as_slice() {
        [version] => Ok(version),
        [] => Err(SignError::Failed(format!(
            "the OpenBao key {name} has no live version"
        ))),
        [first, .., last] => Err(SignError::Failed(format!(
            "the OpenBao key {name} is a bundle key with {} live versions ({} to {}); \
             it must have one (TD-16). Keep one live version: raise \
             min_decryption_version to {} (what an older version signed then no longer \
             verifies). To change the key, make a new transit key instead",
            versions.live.len(),
            first.number,
            last.number,
            last.number
        ))),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use crate::testing::openbao::{FakeOpenBao, KEY_NAME};

    const TOKEN: &str = "test-only-token-1";
    const BUNDLE_KEY: &str = "portitor-bundle";
    const KID: &str = "did:web:authority.example#bundle-key";

    fn bundle_key(fake: &FakeOpenBao, dir: &TempDir) -> OpenBaoBundleKey {
        let token_file = dir.path().join("token");
        std::fs::write(&token_file, TOKEN).unwrap();
        let settings = fake
            .settings(&token_file)
            .with_key(BUNDLE_KEY, "PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY")
            .unwrap();
        OpenBaoBundleKey::new(settings, true).unwrap()
    }

    #[tokio::test]
    async fn signs_with_the_given_kid_and_its_own_key() {
        let fake = FakeOpenBao::start(TOKEN, 0).await;
        let public = fake.add_key(BUNDLE_KEY, 0);
        let dir = TempDir::new("openbao-bundle-key");
        let key = bundle_key(&fake, &dir);
        assert_eq!(key.name(), BUNDLE_KEY);
        assert_eq!(key.public_key().await.unwrap(), public);
        // not the credential key
        assert_ne!(public, fake.public_key_of(KEY_NAME, 1));

        let unsigned = Unsigned::new("JWT", &serde_json::json!({"a": 1})).unwrap();
        let signed = key.sign(KID, &unsigned).await.unwrap();
        assert_eq!(signed.public_key, public);
        let parsed = portitor_dcp::Jws::parse(&signed.jws).unwrap();
        assert_eq!(parsed.kid(), Some(KID));
        parsed.verify(&public).unwrap();
        assert_eq!(fake.signs(), 1);
        // the version was read once and reused
        assert_eq!(fake.reads(), 1);
    }

    #[tokio::test]
    async fn more_than_one_live_version_is_refused_and_names_td_16() {
        let fake = FakeOpenBao::start(TOKEN, 0).await;
        let _ = fake.add_key(BUNDLE_KEY, 9000);
        let second = fake.rotate_key(BUNDLE_KEY, 0);
        let dir = TempDir::new("openbao-bundle-key-two");
        let key = bundle_key(&fake, &dir);
        let unsigned = Unsigned::new("JWT", &serde_json::json!({"a": 1})).unwrap();
        for error in [
            key.public_key().await.unwrap_err(),
            key.sign(KID, &unsigned).await.unwrap_err(),
        ] {
            let SignError::Failed(text) = &error else {
                panic!("{error}");
            };
            assert!(text.contains("TD-16"), "{text}");
            assert!(text.contains("2 live versions (1 to 2)"), "{text}");
            assert!(text.contains("min_decryption_version to 2"), "{text}");
        }
        assert_eq!(fake.signs(), 0);
        // the operator keeps one version: the new one
        fake.set_min_decryption_version_of(BUNDLE_KEY, 2);
        let key = bundle_key(&fake, &dir);
        assert_eq!(key.public_key().await.unwrap(), second);
        let signed = key.sign(KID, &unsigned).await.unwrap();
        assert_eq!(signed.public_key, second);
    }

    #[tokio::test]
    async fn a_missing_key_fails_and_a_sealed_openbao_is_unavailable() {
        let fake = FakeOpenBao::start(TOKEN, 0).await;
        let dir = TempDir::new("openbao-bundle-key-missing");
        let key = bundle_key(&fake, &dir);
        assert!(matches!(key.public_key().await, Err(SignError::Failed(_))));
        let _ = fake.add_key(BUNDLE_KEY, 0);
        fake.set_sealed(true);
        assert!(matches!(
            key.public_key().await,
            Err(SignError::Unavailable(_))
        ));
    }

    #[test]
    fn debug_shows_the_key_name_not_the_token() {
        let settings = OpenBaoSettings {
            url: "https://openbao.example:8200".to_owned(),
            token_file: "/run/token".into(),
            ca_file: None,
            mount: "transit".to_owned(),
            key: BUNDLE_KEY.to_owned(),
            signing_delay_seconds: 300,
        };
        let shown = format!("{:?}", OpenBaoBundleKey::new(settings, false).unwrap());
        assert!(shown.contains(BUNDLE_KEY), "{shown}");
        assert!(!shown.contains("/run/token"), "{shown}");
    }
}
