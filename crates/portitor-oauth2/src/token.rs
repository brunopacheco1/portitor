// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! An OAuth 2.0 access token in JWT form, checked as RFC 9068, section 4
//! ("Validating JWT Access Tokens") says:
//!
//! 1. the header `typ`, when present, is `at+jwt` or `application/at+jwt`
//!    (section 2.1), so an ID token or another JWT is not taken for an
//!    access token;
//! 2. `iss` is exactly the configured issuer;
//! 3. `aud` holds the configured audience (the management API);
//! 4. the signature verifies with a key of the issuer's JWK Set, with
//!    `ES256`, `PS256` or `RS256`. `none` and the HMAC algorithms are
//!    refused (section 4: "MUST NOT" accept `none`);
//! 5. `exp` is in the future and `nbf`, when present, in the past, with a
//!    leeway of [`LEEWAY_SECONDS`].
//!
//! `sub` is required too: the audit line names the caller by `iss` and
//! `sub` (ADR 0025, TD-31). RFC 9068 also requires `client_id`, `iat`
//! and `jti`; they are not checked, because Keycloak's access tokens
//! have `azp` in place of `client_id` (ADR 0034), and Portitor does not
//! use them.
//!
//! The steps run in two parts. [`UnverifiedToken::parse`] does 1, 2, 3
//! and 5 on the decoded claims, so that a token for another service or
//! out of its time costs no key lookup; [`UnverifiedToken::verify`] then
//! checks the signature. The claims are used only after both.

use portitor_dcp::{Alg, Jws};
use serde::Deserialize;

use crate::jwks::KeySet;
use crate::scope::Scopes;

/// The algorithms an access token may be signed with: those of DCP, and
/// `RS256`, the default of Keycloak and most identity providers.
pub const ALGORITHMS: &[Alg] = &[Alg::ES256, Alg::PS256, Alg::RS256];

/// Allowed clock difference with the identity provider, in seconds.
pub const LEEWAY_SECONDS: u64 = 60;

/// The `typ` header values RFC 9068, section 2.1 allows.
const ACCESS_TOKEN_TYPES: &[&str] = &["at+jwt", "application/at+jwt"];

/// What a token is checked against.
#[derive(Debug, Clone, Copy)]
pub struct Expected<'a> {
    /// The identity provider's issuer identifier
    /// (`PORTITOR_OAUTH2_ISSUER`); `iss` must equal it.
    pub issuer: &'a str,
    /// This management API's audience (`PORTITOR_OAUTH2_AUDIENCE`); `aud`
    /// must hold it.
    pub audience: &'a str,
    /// The time now, in seconds since 1970.
    pub now: u64,
}

/// Why a token is refused. The text goes to the log, never to the
/// caller, who gets a plain 401.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// Not a compact JWS with JSON claims, or a claim of the wrong type.
    #[error("malformed token: {0}")]
    Malformed(String),
    /// The `typ` header is not that of an access token.
    #[error("typ {0:?} is not at+jwt")]
    Type(String),
    /// `iss` is not the configured issuer.
    #[error("issuer {0:?} is not the configured one")]
    Issuer(String),
    /// `aud` does not hold the configured audience.
    #[error("audience is not this API")]
    Audience,
    /// `exp` is in the past.
    #[error("expired")]
    Expired,
    /// `nbf` is in the future.
    #[error("not valid yet")]
    NotYetValid,
    /// No key of the JWK Set has the token's `kid`.
    #[error("no key {0:?} in the issuer's key set")]
    UnknownKey(Option<String>),
    /// The signature did not verify, or the key does not fit `alg`.
    #[error("bad signature: {0}")]
    BadSignature(String),
}

impl Refusal {
    /// A fixed word for the audit line: the text of a refusal may hold
    /// what the caller sent (an `iss`, a `typ`, a `kid`), which is not
    /// written to the audit line.
    #[must_use]
    pub fn category(&self) -> &'static str {
        match self {
            Self::Malformed(_) => "malformed",
            Self::Type(_) => "type",
            Self::Issuer(_) => "issuer",
            Self::Audience => "audience",
            Self::Expired => "expired",
            Self::NotYetValid => "not_yet_valid",
            Self::UnknownKey(_) => "key",
            Self::BadSignature(_) => "signature",
        }
    }
}

/// A token whose claims passed the checks that need no key.
#[derive(Debug)]
pub struct UnverifiedToken<'a> {
    jws: Jws<'a>,
    claims: Claims,
}

/// A verified access token: who calls, and what it may do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessToken {
    /// `iss`: the identity provider.
    pub issuer: String,
    /// `sub`: the person or application, as the identity provider names
    /// it.
    pub subject: String,
    /// The `scope` claim; none when it is missing.
    pub scopes: Scopes,
}

/// `aud`: one string or an array of strings (RFC 7519, section 4.1.3).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    fn holds(&self, audience: &str) -> bool {
        match self {
            Self::One(one) => one == audience,
            Self::Many(many) => many.iter().any(|one| one == audience),
        }
    }
}

/// The claims Portitor reads. Others are ignored.
#[derive(Debug, Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Audience,
    exp: u64,
    #[serde(default)]
    nbf: Option<u64>,
    #[serde(default)]
    scope: Option<String>,
}

impl<'a> UnverifiedToken<'a> {
    /// Decodes `token` and checks the header `typ`, `iss`, `aud`, `exp`
    /// and `nbf` against `expected` (steps 1, 2, 3 and 5 above).
    ///
    /// # Errors
    /// The first check that fails.
    pub fn parse(token: &'a str, expected: &Expected<'_>) -> Result<Self, Refusal> {
        let jws = Jws::parse_allowing(token, ALGORITHMS)
            .map_err(|error| Refusal::Malformed(error.to_string()))?;
        if let Some(typ) = jws.typ()
            && !ACCESS_TOKEN_TYPES.contains(&typ.to_ascii_lowercase().as_str())
        {
            return Err(Refusal::Type(typ.to_owned()));
        }
        let claims: Claims = serde_json::from_slice(jws.payload())
            .map_err(|error| Refusal::Malformed(error.to_string()))?;
        if claims.iss != expected.issuer {
            return Err(Refusal::Issuer(claims.iss));
        }
        if !claims.aud.holds(expected.audience) {
            return Err(Refusal::Audience);
        }
        if claims.exp.saturating_add(LEEWAY_SECONDS) <= expected.now {
            return Err(Refusal::Expired);
        }
        if let Some(nbf) = claims.nbf
            && nbf > expected.now.saturating_add(LEEWAY_SECONDS)
        {
            return Err(Refusal::NotYetValid);
        }
        Ok(Self { jws, claims })
    }

    /// The header's `kid`: which key of the JWK Set signed the token.
    #[must_use]
    pub fn kid(&self) -> Option<&str> {
        self.jws.kid()
    }

    /// Checks the signature with the key of `keys` that has the token's
    /// `kid` (step 4), and returns the token's caller and scopes.
    ///
    /// # Errors
    /// No such key, or the signature does not verify.
    pub fn verify(self, keys: &KeySet) -> Result<AccessToken, Refusal> {
        let kid = self.kid();
        let Some(key) = keys.find(kid) else {
            return Err(Refusal::UnknownKey(kid.map(str::to_owned)));
        };
        self.jws
            .verify(key)
            .map_err(|error| Refusal::BadSignature(error.to_string()))?;
        let scopes = match &self.claims.scope {
            Some(claim) => Scopes::from_claim(claim),
            None => Scopes::default(),
        };
        Ok(AccessToken {
            issuer: self.claims.iss,
            subject: self.claims.sub,
            scopes,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::scope::Level;
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    use portitor_dcp::{Jwk, SigningKey, Unsigned};
    use serde_json::{Value, json};

    const ISSUER: &str = "https://idp.example/realms/acme";
    const AUDIENCE: &str = "portitor-connector";
    const NOW: u64 = 1_800_000_000;

    fn expected() -> Expected<'static> {
        Expected {
            issuer: ISSUER,
            audience: AUDIENCE,
            now: NOW,
        }
    }

    fn claims() -> Value {
        json!({
            "iss": ISSUER, "sub": "alice", "aud": ["account", AUDIENCE],
            "exp": NOW + 300, "iat": NOW, "nbf": NOW,
            "azp": "portitor-console",
            "scope": "openid management-api:read"
        })
    }

    /// An ES256 token with `kid` "k1" and `typ`, and the key set with
    /// its public key.
    fn signed(typ: Option<&str>, claims: &Value) -> (String, KeySet) {
        let key = SigningKey::generate().unwrap();
        let mut header = serde_json::Map::new();
        if let Some(typ) = typ {
            header.insert("typ".to_owned(), Value::from(typ));
        }
        let unsigned = Unsigned::with_header(header, claims).unwrap();
        let token = key.sign_unsigned("k1", &unsigned).unwrap();
        let Jwk::EC { crv, x, y } = key.public_jwk() else {
            panic!("an EC key")
        };
        let set = json!({"keys": [{"kid": "k1", "kty": "EC", "crv": crv, "x": x, "y": y}]});
        (token, KeySet::parse(set.to_string().as_bytes()).unwrap())
    }

    fn check(token: &str, keys: &KeySet) -> Result<AccessToken, Refusal> {
        UnverifiedToken::parse(token, &expected())?.verify(keys)
    }

    #[test]
    fn accepts_a_good_token() {
        for typ in [None, Some("at+jwt"), Some("application/at+jwt")] {
            let (token, keys) = signed(typ, &claims());
            let access = check(&token, &keys).unwrap();
            assert_eq!(access.issuer, ISSUER);
            assert_eq!(access.subject, "alice");
            assert!(access.scopes.allow("management-api", Level::Read));
            assert!(!access.scopes.allow("management-api", Level::Write));
        }
    }

    #[test]
    fn refuses_another_typ() {
        for typ in ["JWT", "vc+jwt", "dpop+jwt"] {
            let (token, keys) = signed(Some(typ), &claims());
            assert_eq!(check(&token, &keys), Err(Refusal::Type(typ.to_owned())));
        }
    }

    #[test]
    fn refuses_wrong_claims() {
        let cases: [(&str, Value, Refusal); 5] = [
            (
                "iss",
                json!("https://other.example"),
                Refusal::Issuer("https://other.example".to_owned()),
            ),
            ("aud", json!("portitor-identity"), Refusal::Audience),
            ("aud", json!(["account"]), Refusal::Audience),
            ("exp", json!(NOW - LEEWAY_SECONDS), Refusal::Expired),
            ("nbf", json!(NOW + LEEWAY_SECONDS + 1), Refusal::NotYetValid),
        ];
        for (name, value, refusal) in cases {
            let mut changed = claims();
            changed[name] = value;
            let (token, keys) = signed(None, &changed);
            assert_eq!(check(&token, &keys), Err(refusal), "{name}");
        }
    }

    #[test]
    fn refuses_a_kid_not_in_the_key_set() {
        let (token, _) = signed(None, &claims());
        assert_eq!(
            check(&token, &KeySet::default()),
            Err(Refusal::UnknownKey(Some("k1".to_owned())))
        );
    }

    #[test]
    fn a_leeway_of_one_minute() {
        let mut changed = claims();
        changed["exp"] = json!(NOW - LEEWAY_SECONDS + 1);
        changed["nbf"] = json!(NOW + LEEWAY_SECONDS);
        let (token, keys) = signed(None, &changed);
        assert!(check(&token, &keys).is_ok());
    }

    #[test]
    fn refuses_missing_claims() {
        for name in ["iss", "sub", "aud", "exp"] {
            let mut changed = claims();
            changed.as_object_mut().unwrap().remove(name);
            let (token, keys) = signed(None, &changed);
            assert!(
                matches!(check(&token, &keys), Err(Refusal::Malformed(_))),
                "{name}"
            );
        }
    }

    #[test]
    fn no_scope_claim_gives_no_right() {
        let mut changed = claims();
        changed.as_object_mut().unwrap().remove("scope");
        let (token, keys) = signed(None, &changed);
        let access = check(&token, &keys).unwrap();
        assert!(!access.scopes.allow("management-api", Level::Read));
    }

    #[test]
    fn refuses_a_signature_of_another_key() {
        let (token, _) = signed(None, &claims());
        let (_, other_keys) = signed(None, &claims());
        assert!(matches!(
            check(&token, &other_keys),
            Err(Refusal::BadSignature(_))
        ));
    }

    #[test]
    fn refuses_what_is_no_jws() {
        let (token, _) = signed(None, &claims());
        let parts: Vec<&str> = token.split('.').collect();
        for broken in [
            String::new(),
            "not a token".to_owned(),
            format!("{}.{}", parts[0], parts[1]),
            format!("{}.{}.{}.x", parts[0], parts[1], parts[2]),
            format!("{}.!!!.{}", parts[0], parts[2]),
            format!("{}.{}.{}", parts[0], B64.encode("not json"), parts[2]),
            format!("{}.{}.{}", parts[0], B64.encode("[1,2]"), parts[2]),
        ] {
            assert!(
                matches!(
                    UnverifiedToken::parse(&broken, &expected()),
                    Err(Refusal::Malformed(_))
                ),
                "{broken}"
            );
        }
    }

    #[test]
    fn refuses_claims_of_the_wrong_type() {
        for (name, value) in [
            ("exp", json!("tomorrow")),
            ("aud", json!(7)),
            ("iss", json!(["a"])),
            ("scope", json!(["management-api:read"])),
        ] {
            let mut changed = claims();
            changed[name] = value;
            let (token, keys) = signed(None, &changed);
            assert!(
                matches!(check(&token, &keys), Err(Refusal::Malformed(_))),
                "{name}"
            );
        }
    }

    #[test]
    fn refuses_a_changed_payload() {
        let (token, keys) = signed(None, &claims());
        let parts: Vec<&str> = token.split('.').collect();
        let mut changed = claims();
        changed["scope"] = json!("management-api:admin");
        let forged = format!(
            "{}.{}.{}",
            parts[0],
            B64.encode(changed.to_string()),
            parts[2]
        );
        assert!(matches!(
            check(&forged, &keys),
            Err(Refusal::BadSignature(_))
        ));
    }

    /// The audit line gets a fixed word, never the caller's text.
    #[test]
    fn each_refusal_has_a_fixed_category() {
        let cases = [
            (Refusal::Malformed("x\ny".into()), "malformed"),
            (Refusal::Type("x\ny".into()), "type"),
            (Refusal::Issuer("x\ny".into()), "issuer"),
            (Refusal::Audience, "audience"),
            (Refusal::Expired, "expired"),
            (Refusal::NotYetValid, "not_yet_valid"),
            (Refusal::UnknownKey(Some("x\ny".into())), "key"),
            (Refusal::BadSignature("x\ny".into()), "signature"),
        ];
        for (refusal, category) in cases {
            assert_eq!(refusal.category(), category);
        }
    }

    /// TEST ONLY key (PKCS#1 DER) of portitor-dcp's tests.
    const TEST_RSA_KEY: &[u8] =
        include_bytes!("../../portitor-dcp/tests/fixtures/test-only-rsa-2048.der");

    /// Keycloak's default: RS256 with `kid`.
    #[test]
    fn accepts_rs256() {
        use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair, RsaPublicKeyComponents};
        let pair = RsaKeyPair::from_der(TEST_RSA_KEY).unwrap();
        let header = B64.encode(r#"{"alg":"RS256","typ":"at+jwt","kid":"rsa-1"}"#);
        let input = format!("{header}.{}", B64.encode(claims().to_string()));
        let mut signature = vec![0; pair.public().modulus_len()];
        pair.sign(
            &RSA_PKCS1_SHA256,
            &ring::rand::SystemRandom::new(),
            input.as_bytes(),
            &mut signature,
        )
        .unwrap();
        let token = format!("{input}.{}", B64.encode(&signature));
        let public = RsaPublicKeyComponents::<Vec<u8>>::from(pair.public());
        let set = json!({"keys": [{
            "kid": "rsa-1", "kty": "RSA", "use": "sig",
            "n": B64.encode(&public.n), "e": B64.encode(&public.e)
        }]});
        let keys = KeySet::parse(set.to_string().as_bytes()).unwrap();
        assert_eq!(check(&token, &keys).unwrap().subject, "alice");
    }

    #[test]
    fn refuses_none_hmac_and_algorithms_not_allowed() {
        for alg in [
            "none", "None", "HS256", "HS384", "HS512", "RS384", "RS512", "ES384", "PS512", "EdDSA",
        ] {
            let header = B64.encode(format!(r#"{{"alg":"{alg}","typ":"at+jwt"}}"#));
            let payload = B64.encode(claims().to_string());
            let token = format!("{header}.{payload}.");
            assert!(
                matches!(
                    UnverifiedToken::parse(&token, &expected()),
                    Err(Refusal::Malformed(_))
                ),
                "{alg}"
            );
        }
    }
}
