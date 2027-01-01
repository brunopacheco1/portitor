// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Compact JWS (RFC 7515): reading a token and checking its signature,
//! and what is signed ([`Unsigned`]). DCP tokens and credentials may use
//! only `ES256` and `PS256` ([`Jws::parse`]); OAuth 2.0 access tokens of
//! the operator's identity provider may also use `RS256`
//! ([`Jws::parse_allowing`], ADR 0034). Any other `alg`, including `none`
//! and every HMAC algorithm, is rejected before a key is even looked up.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::signature::{self, RsaPublicKeyComponents};
use serde::{Deserialize, Serialize};

use crate::{Error, Jwk};

/// JWS algorithms Portitor accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Alg {
    /// ECDSA P-256 with SHA-256.
    ES256,
    /// RSASSA-PSS with SHA-256 (used by Gaia-X examples).
    PS256,
    /// RSASSA-PKCS1-v1_5 with SHA-256. Only for OAuth 2.0 access tokens
    /// on the management APIs (ADR 0034): Keycloak's default. Never
    /// accepted by [`Jws::parse`].
    RS256,
}

/// The algorithms of DCP tokens, credentials and presentations.
pub const DCP_ALGORITHMS: &[Alg] = &[Alg::ES256, Alg::PS256];

/// The JOSE header of a token: what [`Jws::parse`] reads.
#[derive(Debug, Deserialize)]
pub(crate) struct Header {
    pub(crate) alg: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) kid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) typ: Option<String>,
    /// Whether the header has a `crit` member, whatever its value (even
    /// `null`): `false` when it is absent (`default`), `true` otherwise.
    #[serde(default, deserialize_with = "member_present")]
    pub(crate) crit: bool,
}

/// Reads a header member's value without keeping it, and says it was
/// there. Used for `crit`, which is refused whatever it holds.
fn member_present<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde::de::IgnoredAny::deserialize(deserializer)?;
    Ok(true)
}

/// A JWS before it is signed: its JOSE header members other than `alg`
/// and `kid`, and its payload. The domain code builds it (no key, no
/// I/O); a signer adds `alg: ES256` and the `kid` of the key version that
/// signs, signs [`Unsigned::signing_input`] and joins the signature with
/// [`Unsigned::compact`]. So the key may be in a file or in a key store
/// such as `OpenBao` (ADR 0033), and the domain code does not know which.
#[derive(Debug, Clone, PartialEq)]
pub struct Unsigned {
    /// Header members, without `alg` and `kid`.
    header: serde_json::Map<String, serde_json::Value>,
    /// The payload, as JSON bytes.
    payload: Vec<u8>,
}

impl Unsigned {
    /// A JWS of type `typ` (for example `JWT` or `vp+jwt`) over `payload`.
    ///
    /// # Errors
    /// The payload cannot be written as JSON.
    pub fn new(typ: &str, payload: &impl Serialize) -> Result<Self, Error> {
        let mut header = serde_json::Map::new();
        header.insert("typ".to_owned(), serde_json::Value::from(typ));
        Self::with_header(header, payload)
    }

    /// A JWS with the header members `header` (for example `typ`, `cty`
    /// and `iss`, as Gaia-X credentials need) over `payload`. An `alg` or
    /// `kid` in `header` is replaced when the JWS is signed.
    ///
    /// # Errors
    /// The payload cannot be written as JSON.
    pub fn with_header(
        mut header: serde_json::Map<String, serde_json::Value>,
        payload: &impl Serialize,
    ) -> Result<Self, Error> {
        header.remove("alg");
        header.remove("kid");
        let payload = serde_json::to_vec(payload).map_err(|_| Error::Malformed("claims"))?;
        Ok(Self { header, payload })
    }

    /// The payload, as JSON bytes.
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// What the signature covers when the key `kid` signs with ES256:
    /// `base64url(header).base64url(payload)`, the header with `alg` and
    /// `kid` added (RFC 7515, section 5.1).
    ///
    /// # Errors
    /// The header cannot be written as JSON.
    pub fn signing_input(&self, kid: &str) -> Result<String, Error> {
        let mut header = self.header.clone();
        header.insert("alg".to_owned(), serde_json::Value::from("ES256"));
        header.insert("kid".to_owned(), serde_json::Value::from(kid));
        let header_json = serde_json::to_vec(&header).map_err(|_| Error::Malformed("header"))?;
        Ok(format!(
            "{}.{}",
            B64.encode(header_json),
            B64.encode(&self.payload)
        ))
    }

    /// The compact JWS: `signing_input` (from [`Unsigned::signing_input`])
    /// and the ES256 signature (`r || s`, 64 bytes, RFC 7518 section 3.4).
    #[must_use]
    pub fn compact(signing_input: &str, signature: &[u8]) -> String {
        format!("{signing_input}.{}", B64.encode(signature))
    }
}

/// A decoded, not yet verified compact JWS.
#[derive(Debug)]
pub struct Jws<'a> {
    signing_input: &'a str,
    signature: Vec<u8>,
    alg: Alg,
    kid: Option<String>,
    typ: Option<String>,
    payload: Vec<u8>,
}

impl<'a> Jws<'a> {
    /// Splits and decodes a compact JWS. Rejects any `alg` but ES256 and
    /// PS256, and any header with `crit`.
    ///
    /// # Errors
    /// Fails on malformed input, a disallowed algorithm or a `crit` header.
    pub fn parse(token: &'a str) -> Result<Self, Error> {
        Self::parse_allowing(token, DCP_ALGORITHMS)
    }

    /// Like [`Jws::parse`], accepting only the algorithms in `allowed`.
    /// `none` and the HMAC algorithms are never accepted: [`Alg`] has no
    /// variant for them.
    ///
    /// # Errors
    /// Fails on malformed input, an algorithm not in `allowed`, or a
    /// header with `crit` (RFC 7515, section 4.1.11: Portitor understands
    /// no extension).
    pub fn parse_allowing(token: &'a str, allowed: &[Alg]) -> Result<Self, Error> {
        // header.payload.signature; the signature covers "header.payload"
        let (signing_input, signature_b64) =
            token.rsplit_once('.').ok_or(Error::Malformed("segments"))?;
        let (header_b64, payload_b64) = signing_input
            .split_once('.')
            .ok_or(Error::Malformed("segments"))?;
        if payload_b64.contains('.') {
            return Err(Error::Malformed("segments"));
        }
        let header_json = B64
            .decode(header_b64)
            .map_err(|_| Error::Malformed("header b64"))?;
        let header: Header =
            serde_json::from_slice(&header_json).map_err(|_| Error::Malformed("header json"))?;
        // RFC 7515, section 4.1.11: a recipient that does not understand
        // an extension listed in `crit` MUST reject the JWS. Portitor
        // understands no extension, so any `crit` is refused (TD-87).
        if header.crit {
            return Err(Error::CriticalHeader);
        }
        let alg = match header.alg.as_str() {
            "ES256" => Alg::ES256,
            "PS256" => Alg::PS256,
            "RS256" => Alg::RS256,
            other => return Err(Error::AlgorithmNotAllowed(other.to_owned())),
        };
        if !allowed.contains(&alg) {
            return Err(Error::AlgorithmNotAllowed(header.alg));
        }
        let signature = B64
            .decode(signature_b64)
            .map_err(|_| Error::Malformed("signature b64"))?;
        let payload = B64
            .decode(payload_b64)
            .map_err(|_| Error::Malformed("payload b64"))?;
        Ok(Self {
            signing_input,
            signature,
            alg,
            kid: header.kid,
            typ: header.typ,
            payload,
        })
    }

    /// The `alg` header: one of those [`Jws::parse_allowing`] was given.
    #[must_use]
    pub fn alg(&self) -> Alg {
        self.alg
    }

    /// The `kid` header, if any.
    #[must_use]
    pub fn kid(&self) -> Option<&str> {
        self.kid.as_deref()
    }

    /// The `typ` header, if any (for example `vc+jwt`).
    #[must_use]
    pub fn typ(&self) -> Option<&str> {
        self.typ.as_deref()
    }

    /// The decoded payload bytes (unverified until [`Jws::verify`] succeeds).
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// The length of the decoded signature in bytes.
    pub(crate) fn signature_len(&self) -> usize {
        self.signature.len()
    }

    /// Verifies the signature with a JWK. The key type must match `alg`.
    ///
    /// # Errors
    /// Fails if the key does not fit the algorithm or the signature is wrong.
    pub fn verify(&self, jwk: &Jwk) -> Result<(), Error> {
        let msg = self.signing_input.as_bytes();
        match (self.alg, jwk) {
            (Alg::ES256, Jwk::EC { crv, x, y }) => {
                if crv != "P-256" {
                    return Err(Error::Key("curve"));
                }
                let mut point = vec![0x04];
                point.extend(B64.decode(x).map_err(|_| Error::Key("x"))?);
                point.extend(B64.decode(y).map_err(|_| Error::Key("y"))?);
                if point.len() != 65 {
                    return Err(Error::Key("point length"));
                }
                signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, point)
                    .verify(msg, &self.signature)
                    .map_err(|_| Error::BadSignature)
            }
            (Alg::PS256 | Alg::RS256, Jwk::RSA { n, e }) => {
                let padding = if self.alg == Alg::PS256 {
                    &signature::RSA_PSS_2048_8192_SHA256
                } else {
                    &signature::RSA_PKCS1_2048_8192_SHA256
                };
                let key = RsaPublicKeyComponents {
                    n: B64.decode(n).map_err(|_| Error::Key("n"))?,
                    e: B64.decode(e).map_err(|_| Error::Key("e"))?,
                };
                key.verify(padding, msg, &self.signature)
                    .map_err(|_| Error::BadSignature)
            }
            _ => Err(Error::Key("key type does not match alg")),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn unsigned_sets_alg_and_kid_when_signed() {
        let mut header = serde_json::Map::new();
        header.insert("typ".to_owned(), serde_json::Value::from("vc+jwt"));
        header.insert("alg".to_owned(), serde_json::Value::from("none"));
        header.insert("kid".to_owned(), serde_json::Value::from("wrong"));
        let unsigned = Unsigned::with_header(header, &serde_json::json!({"a": 1})).unwrap();
        let input = unsigned.signing_input("did:web:x#k").unwrap();
        let token = Unsigned::compact(&input, &[0; 64]);
        let jws = Jws::parse(&token).unwrap();
        assert_eq!(jws.alg(), Alg::ES256);
        assert_eq!(jws.kid(), Some("did:web:x#k"));
        assert_eq!(jws.typ(), Some("vc+jwt"));
        assert_eq!(jws.payload(), br#"{"a":1}"#);
        assert_eq!(unsigned.payload(), br#"{"a":1}"#);
    }

    #[test]
    fn rejects_alg_none_and_hs256() {
        for alg in ["none", "HS256"] {
            let h = B64.encode(format!(r#"{{"alg":"{alg}"}}"#));
            let t = format!("{h}.e30.");
            assert!(matches!(Jws::parse(&t), Err(Error::AlgorithmNotAllowed(_))));
            let every = [Alg::ES256, Alg::PS256, Alg::RS256];
            assert!(matches!(
                Jws::parse_allowing(&t, &every),
                Err(Error::AlgorithmNotAllowed(_))
            ));
        }
    }

    /// TD-87, RFC 7515 section 4.1.11: Portitor understands no
    /// extension, so a header with `crit` is refused, whatever `crit`
    /// holds, by `parse` (DCP) and `parse_allowing` (access tokens).
    #[test]
    fn a_crit_header_is_refused() {
        for crit in [r#"["exp"]"#, r#"["b64"]"#, "[]", "null", r#""exp""#] {
            for alg in ["ES256", "RS256"] {
                let h = B64.encode(format!(r#"{{"alg":"{alg}","crit":{crit},"exp":1}}"#));
                let t = format!("{h}.e30.");
                assert_eq!(
                    Jws::parse_allowing(&t, &[Alg::ES256, Alg::RS256]).err(),
                    Some(Error::CriticalHeader),
                    "{alg} with crit {crit}"
                );
            }
        }
        let h = B64.encode(r#"{"alg":"ES256","crit":["exp"],"exp":1}"#);
        assert_eq!(
            Jws::parse(&format!("{h}.e30.")).err(),
            Some(Error::CriticalHeader)
        );
        // without crit, the same header is read; other members are ignored
        let h = B64.encode(r#"{"alg":"ES256","exp":1}"#);
        assert!(Jws::parse(&format!("{h}.e30.")).is_ok());
    }

    #[test]
    fn rs256_only_where_allowed() {
        let h = B64.encode(r#"{"alg":"RS256"}"#);
        let t = format!("{h}.e30.");
        // DCP never takes RS256
        assert!(matches!(Jws::parse(&t), Err(Error::AlgorithmNotAllowed(_))));
        let jws = Jws::parse_allowing(&t, &[Alg::RS256]).unwrap();
        assert_eq!(jws.alg(), Alg::RS256);
        // and an access token check that allows ES256 only refuses it
        assert!(matches!(
            Jws::parse_allowing(&t, &[Alg::ES256]),
            Err(Error::AlgorithmNotAllowed(_))
        ));
    }
}
