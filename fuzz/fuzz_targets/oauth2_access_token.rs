// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Untrusted input on the management ports (ADR 0034): any caller can
//! send a bearer value that is read as an OAuth 2.0 access token, and
//! the identity provider's JWK Set and the token's scope claim are read
//! too. Parsing and checking must fail cleanly, never panic.
#![no_main]

use libfuzzer_sys::fuzz_target;
use portitor_oauth2::{Expected, KeySet, Level, Scopes, UnverifiedToken};

/// A key set with one EC and one RSA key, so that a token reaches the
/// signature check.
const KEYS: &str = r#"{"keys":[
    {"kid":"k1","kty":"EC","crv":"P-256","x":"f83OJ3D2xF1Bg8vub9tLe1gHMzV76e8Tus9uPHvRVEU","y":"x_FEzRu9m36HLN_tue659LNpXW6pCyStikYjKIWI5a0"},
    {"kid":"k2","kty":"RSA","use":"sig","n":"0vx7agoebGcQSuuPiLJXZptN9nndrQmbXEps2aiAFbWhM78LhWx4cbbfAAtVT86zwu1RK7aPFFxuhDR1L6tSoc_BJECPebWKRXjBZCiFV4n3oknjhMstn64tZ_2W-5JsGY4Hc5n9yBXArwl93lqt7_RN5w6Cf0h4QyQ5v-65YGjQR0_FDW2QvzqY368QQMicAtaSqzs8KJZgnYb9c7d0zgdAZHzu6qMQvRL5hajrn1n91CbOpbISD08qNLyrdkt-bFTWhAI4vMQFh6WeZu0fM4lFd2NcRwr3XPksINHaQ-G_xBniIqbw0Ls1jF44-csFCur-kEgU8awapJzKnqDKgw","e":"AQAB"}
]}"#;

fuzz_target!(|data: &[u8]| {
    let _ = KeySet::parse(data);
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let scopes = Scopes::from_claim(text);
    let _ = scopes.allow("management-api", Level::Write);
    let _ = scopes.allow_resource("management-api", "edrs", Level::Read);
    let expected = Expected {
        issuer: "https://idp.example/realms/acme",
        audience: "portitor-connector",
        now: 1_800_000_000,
    };
    if let Ok(token) = UnverifiedToken::parse(text, &expected) {
        let _ = token.kid();
        if let Ok(keys) = KeySet::parse(KEYS.as_bytes()) {
            let _ = token.verify(&keys);
        }
    }
});
