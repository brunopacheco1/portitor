// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The identity provider's public keys: a JWK Set (RFC 7517, section 5),
//! as served at its `jwks_uri` (for Keycloak:
//! `<realm>/protocol/openid-connect/certs`).
//!
//! Only signature keys of the two types Portitor can verify are kept: EC
//! P-256 and RSA. A key with `"use": "enc"` (Keycloak lists an RSA-OAEP
//! key for encryption) or of another type is skipped, not refused, so a
//! provider that adds a key type does not lock people out.

use portitor_dcp::Jwk;
use serde::Deserialize;

/// One key of the set: its `kid` (if any) and the public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// The key id (`kid`), matched against the token header's `kid`.
    pub kid: Option<String>,
    /// The public key.
    pub jwk: Jwk,
}

/// The signature keys of a JWK Set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeySet(Vec<Key>);

/// A member of `keys`, read loosely: unknown members are ignored.
#[derive(Deserialize)]
struct RawKey {
    #[serde(default)]
    kid: Option<String>,
    #[serde(default, rename = "use")]
    usage: Option<String>,
    #[serde(flatten)]
    rest: serde_json::Map<String, serde_json::Value>,
}

/// The JWK Set document.
#[derive(Deserialize)]
struct RawSet {
    keys: Vec<RawKey>,
}

impl KeySet {
    /// Reads a JWK Set document.
    ///
    /// # Errors
    /// The text is not JSON with a `keys` array.
    pub fn parse(text: &[u8]) -> Result<Self, String> {
        let raw: RawSet =
            serde_json::from_slice(text).map_err(|e| format!("not a JWK Set: {e}"))?;
        Ok(Self::from_raw(raw))
    }

    /// Like [`KeySet::parse`], from JSON already read.
    ///
    /// # Errors
    /// The value is not an object with a `keys` array.
    pub fn from_value(value: serde_json::Value) -> Result<Self, String> {
        let raw: RawSet =
            serde_json::from_value(value).map_err(|e| format!("not a JWK Set: {e}"))?;
        Ok(Self::from_raw(raw))
    }

    /// The keys of `raw` Portitor can verify with.
    fn from_raw(raw: RawSet) -> Self {
        let mut keys = Vec::new();
        for raw_key in raw.keys {
            if raw_key.usage.as_deref().is_some_and(|usage| usage != "sig") {
                continue;
            }
            // `kty` selects the variant; EC needs crv, x, y; RSA needs n, e
            let value = serde_json::Value::Object(raw_key.rest);
            if let Ok(jwk) = serde_json::from_value::<Jwk>(value) {
                keys.push(Key {
                    kid: raw_key.kid,
                    jwk,
                });
            }
        }
        Self(keys)
    }

    /// The key for a token whose header has `kid`: the key with that
    /// `kid`. A token without `kid` is verified only when the set holds
    /// exactly one key.
    #[must_use]
    pub fn find(&self, kid: Option<&str>) -> Option<&Jwk> {
        match kid {
            Some(kid) => self
                .0
                .iter()
                .find(|key| key.kid.as_deref() == Some(kid))
                .map(|key| &key.jwk),
            None => match self.0.as_slice() {
                [only] => Some(&only.jwk),
                _ => None,
            },
        }
    }

    /// How many signature keys the set holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the set holds no signature key.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The shape of Keycloak's `certs` answer: a signing key, an
    /// encryption key, and a key type Portitor does not verify.
    const KEYCLOAK_LIKE: &str = r#"{"keys":[
        {"kid":"sig-1","kty":"RSA","alg":"RS256","use":"sig","n":"AQAB","e":"AQAB","x5c":["MIIC"],"x5t":"abc"},
        {"kid":"enc-1","kty":"RSA","alg":"RSA-OAEP","use":"enc","n":"AQAB","e":"AQAB"},
        {"kid":"okp-1","kty":"OKP","crv":"Ed25519","x":"AQAB"},
        {"kid":"ec-1","kty":"EC","crv":"P-256","x":"AQAB","y":"AQAB"}
    ]}"#;

    #[test]
    fn keeps_signature_keys_it_can_use() {
        let set = KeySet::parse(KEYCLOAK_LIKE.as_bytes()).unwrap();
        assert_eq!(set.len(), 2);
        assert!(set.find(Some("sig-1")).is_some());
        assert!(set.find(Some("ec-1")).is_some());
        assert!(set.find(Some("enc-1")).is_none());
        assert!(set.find(Some("okp-1")).is_none());
        // two keys: a token without kid matches none
        assert!(set.find(None).is_none());
    }

    #[test]
    fn one_key_matches_a_token_without_kid() {
        let set = KeySet::parse(br#"{"keys":[{"kty":"EC","crv":"P-256","x":"AQAB","y":"AQAB"}]}"#)
            .unwrap();
        assert!(set.find(None).is_some());
        assert!(set.find(Some("other")).is_none());
    }

    #[test]
    fn refuses_what_is_no_key_set() {
        for text in ["", "{}", "[]", r#"{"keys":{}}"#] {
            assert!(KeySet::parse(text.as_bytes()).is_err(), "{text}");
        }
        assert!(KeySet::parse(br#"{"keys":[]}"#).unwrap().is_empty());
    }
}
