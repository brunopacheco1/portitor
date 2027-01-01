// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Whether the bundle version in use is still signed with the authority's
//! current bundle key (ADR 0043, decision 10). After a rotation the
//! authority signs the versions it still supports again; one signed with a
//! key it gave up is not trusted any more.

use super::{JWS_TYPE, check_alg, check_kid, sha256_hex};
use crate::{Error, Jwk, Jws};

/// The length of an ES256 signature (RFC 7518, section 3.4).
const ES256_SIGNATURE_BYTES: usize = 64;

/// The answer of [`recheck_signature`].
///
/// Three answers, not two: "not trusted" has consequences for the whole
/// dataspace, so it needs a signature that was read and does not verify. A
/// host that serves something else says nothing about the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureRecheck {
    /// The current key signed this version.
    Verifies,
    /// The current key did not sign this version: the text says what was
    /// found. A P-256 key whose coordinates are no point on the curve
    /// counts here too, as the check of a signature does not tell them
    /// apart.
    DoesNotVerify(String),
    /// What was read is no signature of a bundle (also one cut off), or
    /// the key is of another type, curve or length: ask again later. The
    /// text says why.
    CannotTell(String),
}

/// Checks `jws`, the `manifest.jws` the authority serves now for the
/// version in use, with its current bundle key `key`. `manifest_sha256` is
/// the SHA-256 of the `manifest.json` the connector uses: a published
/// version never changes, so a good signature over another manifest does
/// not make this one trusted.
#[must_use]
pub fn recheck_signature(
    jws: &str,
    key: &Jwk,
    authority: &str,
    manifest_sha256: &str,
) -> SignatureRecheck {
    let parsed = match Jws::parse(jws) {
        Ok(parsed) => parsed,
        Err(e) => return SignatureRecheck::CannotTell(format!("no JWS: {e}")),
    };
    if parsed.typ() != Some(JWS_TYPE) {
        return SignatureRecheck::CannotTell(format!("typ is not {JWS_TYPE}"));
    }
    let kid = parsed.kid().unwrap_or_default();
    if let Err(e) = check_alg(&parsed).and_then(|()| check_kid(kid, authority)) {
        return SignatureRecheck::CannotTell(e.to_string());
    }
    // a file read while it was copied: an ES256 signature has one length
    if parsed.signature_len() != ES256_SIGNATURE_BYTES {
        return SignatureRecheck::CannotTell(format!(
            "the signature is not {ES256_SIGNATURE_BYTES} bytes long"
        ));
    }
    match parsed.verify(key) {
        Ok(()) => {}
        Err(Error::BadSignature) => {
            return SignatureRecheck::DoesNotVerify(
                "the authority's current bundle key did not sign it".to_owned(),
            );
        }
        Err(e) => return SignatureRecheck::CannotTell(e.to_string()),
    }
    if sha256_hex(parsed.payload()) != manifest_sha256 {
        return SignatureRecheck::DoesNotVerify(
            "the authority signed another manifest under this version".to_owned(),
        );
    }
    SignatureRecheck::Verifies
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::SigningKey;
    use crate::bundle::{bundle_kid, sign_manifest};

    const AUTHORITY: &str = "did:web:authority.example";

    fn manifest(version: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "version": version, "issued": "2026-11-14T00:00:00Z", "authority": AUTHORITY,
            "profile": "https://profile.example/1",
            "files": [{"path": "a.ttl", "sha256": sha256_hex(b""), "mediaType": "text/turtle",
                "role": {"type": "messages"}}]
        }))
        .unwrap()
    }

    #[test]
    fn a_version_is_trusted_only_with_the_current_key_over_the_same_manifest() {
        let (old, new) = (
            SigningKey::generate().unwrap(),
            SigningKey::generate().unwrap(),
        );
        let bytes = manifest("1");
        let digest = sha256_hex(&bytes);
        let signed = |bytes: &[u8], key| sign_manifest(bytes, key, &bundle_kid(AUTHORITY)).unwrap();
        let recheck = |jws: &str| recheck_signature(jws, &new.public_jwk(), AUTHORITY, &digest);

        assert_eq!(recheck(&signed(&bytes, &new)), SignatureRecheck::Verifies);
        for wrong in [
            signed(&bytes, &old),
            // signed with the current key, but not this manifest
            signed(&manifest("2"), &new),
        ] {
            let answer = recheck(&wrong);
            assert!(
                matches!(answer, SignatureRecheck::DoesNotVerify(_)),
                "{answer:?}"
            );
        }
    }

    #[test]
    fn anything_that_is_no_bundle_signature_says_nothing_about_the_key() {
        let (old, new) = (
            SigningKey::generate().unwrap(),
            SigningKey::generate().unwrap(),
        );
        let bytes = manifest("1");
        let digest = sha256_hex(&bytes);
        let kid = bundle_kid(AUTHORITY);
        let good = sign_manifest(&bytes, &new, &kid).unwrap();
        let other_type = old.sign_json(&kid, "JWT", &serde_json::json!({})).unwrap();
        let other_kid = old
            .sign_json(
                "did:web:other.example#bundle-key",
                JWS_TYPE,
                &serde_json::json!({}),
            )
            .unwrap();
        // cut off while it was copied
        let cut = &good[..good.len() - 2];
        let without_signature = &good[..=good.rfind('.').unwrap()];
        for jws in [
            "",
            "<html>not found</html>",
            "a.b.c",
            &other_type,
            &other_kid,
            cut,
            without_signature,
        ] {
            let answer = recheck_signature(jws, &new.public_jwk(), AUTHORITY, &digest);
            assert!(
                matches!(answer, SignatureRecheck::CannotTell(_)),
                "{jws}: {answer:?}"
            );
        }
        // a key that cannot be used
        let rsa = Jwk::RSA {
            n: "AQAB".to_owned(),
            e: "AQAB".to_owned(),
        };
        let answer = recheck_signature(&good, &rsa, AUTHORITY, &digest);
        assert!(
            matches!(answer, SignatureRecheck::CannotTell(_)),
            "{answer:?}"
        );
    }
}
