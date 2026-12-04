// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Access tokens for the tests of the three management APIs (ADR 0034):
//! an identity provider in memory ([`TestIdentityProvider`]) and the
//! table test of scopes ([`check_scope_table`]).
//!
//! The table test walks every route of a management port. Each binary
//! lists its routes with the scope each needs; a route of the port that
//! is not in the list, or a row for a route the port does not have,
//! fails the test, so a new route cannot be added without saying who
//! may call it.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use portitor_dcp::{Jwk, SigningKey, Unsigned};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::BoxFuture;
use crate::access::{ManagementAccess, OAuth2Config, TokenCheck};
use crate::api_key::ApiKey;
use crate::http::Sender;
use crate::system::now_secs;
use crate::testing::frozen::Names;

/// The issuer of the test tokens.
pub const ISSUER: &str = "https://idp.example/realms/test";

/// The audience of the test tokens.
pub const AUDIENCE: &str = "portitor-test";

/// An identity provider in memory: one EC key, served as a JWK Set to
/// the token check, and tokens signed with it.
pub struct TestIdentityProvider {
    key: SigningKey,
}

impl std::fmt::Debug for TestIdentityProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestIdentityProvider")
            .finish_non_exhaustive()
    }
}

/// Serves the provider's key set.
struct KeySetSender(Value);

impl Sender for KeySetSender {
    fn post<'a>(&'a self, _url: &'a str, _body: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async { Err("not used".to_owned()) })
    }

    fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<Value, String>> {
        let answer = self.0.clone();
        Box::pin(async move { Ok(answer) })
    }
}

impl TestIdentityProvider {
    /// A provider with a new key.
    ///
    /// # Panics
    /// The key cannot be made.
    #[must_use]
    pub fn new() -> Self {
        match SigningKey::generate() {
            Ok(key) => Self { key },
            Err(e) => panic!("cannot make a test key: {e}"),
        }
    }

    /// The ways into a management API: `key` (if any) and tokens of this
    /// provider.
    #[must_use]
    pub fn access(&self, key: Option<ApiKey>) -> ManagementAccess {
        let Jwk::EC { crv, x, y } = self.key.public_jwk() else {
            unreachable!("SigningKey is an EC key")
        };
        let key_set = json!({"keys": [{"kid": "test-1", "kty": "EC", "use": "sig", "crv": crv, "x": x, "y": y}]});
        let config = OAuth2Config {
            issuer: ISSUER.to_owned(),
            jwks_url: "https://idp.example/certs".to_owned(),
            jwks_cache: Duration::from_secs(300),
            audience: AUDIENCE.to_owned(),
        };
        ManagementAccess {
            key,
            tokens: Some(TokenCheck::new(config, Arc::new(KeySetSender(key_set)))),
        }
    }

    /// An access token with `scope` (scope values separated by spaces),
    /// valid for five minutes.
    ///
    /// # Panics
    /// The token cannot be signed.
    #[must_use]
    pub fn token(&self, scope: &str) -> String {
        let claims = json!({
            "iss": ISSUER, "sub": "tester", "aud": AUDIENCE,
            "exp": now_secs() + 300, "iat": now_secs(), "scope": scope
        });
        let mut header = serde_json::Map::new();
        header.insert("typ".to_owned(), Value::from("at+jwt"));
        let signed = match Unsigned::with_header(header, &claims) {
            Ok(unsigned) => self.key.sign_unsigned("test-1", &unsigned),
            Err(e) => panic!("claims as JSON: {e}"),
        };
        match signed {
            Ok(token) => token,
            Err(e) => panic!("cannot sign a test token: {e}"),
        }
    }
}

impl Default for TestIdentityProvider {
    fn default() -> Self {
        Self::new()
    }
}

/// What a route of a management port needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    /// Nothing: the health checks and the `OpenAPI` description.
    Nothing,
    /// The API's `read` scope.
    Read,
    /// The API's `write` scope.
    Write,
}

/// Checks `table` (each route as `METHOD path`, for example `POST
/// /v1/offers`, and what it needs) against `port`, the whole management
/// port of a binary whose API accepts the tokens of `provider`:
///
/// - the routes of `table` are exactly `documented` (the routes the port
///   serves, `frozen::documented_management_routes`);
/// - a route that needs nothing answers without a token, not 401 or 403;
/// - a route that needs `read` answers 403 to a token without the
///   API's scopes, and not 401 or 403 to a token with `<api>:read`;
/// - a route that needs `write` answers 403 to a token with
///   `<api>:read`, naming `<api>:write`, and not 401 or 403 to a token
///   with `<api>:write`.
///
/// Each `{name}` in a path is asked for with the value `x`, without a
/// body: a route may refuse that with 400 or 404, which is fine.
///
/// # Errors
/// Every difference, one per line.
pub async fn check_scope_table(
    port: &Router,
    api: &str,
    provider: &TestIdentityProvider,
    table: &[(&str, Needs)],
    documented: &Names,
) -> Result<(), String> {
    let mut problems = Vec::new();
    let mut listed = Names::new();
    for (route, _) in table {
        if !listed.insert((*route).to_owned()) {
            problems.push(format!("{route}: twice in the table"));
        }
    }
    for route in documented.difference(&listed) {
        problems.push(format!(
            "{route}: served, but not in the table (say which scope it needs)"
        ));
    }
    for route in listed.difference(documented) {
        problems.push(format!("{route}: in the table, but not served"));
    }
    let no_scope = provider.token("openid profile");
    let read = provider.token(&format!("openid {api}:read"));
    let write = provider.token(&format!("openid {api}:write"));
    for (route, needs) in table {
        let (status_low, status_high, detail) = match needs {
            Needs::Nothing => (call(port, route, None).await?, None, None),
            Needs::Read => (
                call(port, route, Some(&no_scope)).await?,
                Some(call(port, route, Some(&read)).await?),
                None,
            ),
            Needs::Write => {
                let (status, body) = call_with_body(port, route, Some(&read)).await?;
                (
                    status,
                    Some(call(port, route, Some(&write)).await?),
                    Some(body),
                )
            }
        };
        let refused = [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN];
        match needs {
            Needs::Nothing if refused.contains(&status_low) => {
                problems.push(format!("{route}: needs nothing, but answered {status_low}"));
            }
            Needs::Read | Needs::Write if status_low != StatusCode::FORBIDDEN => {
                problems.push(format!(
                    "{route}: answered {status_low}, not 403, to a token without the scope it needs"
                ));
            }
            _ => {}
        }
        if let Some(status) = status_high
            && refused.contains(&status)
        {
            problems.push(format!(
                "{route}: answered {status} to a token with the scope it needs"
            ));
        }
        if let Some(body) = detail {
            let needed = format!("{api}:write");
            if !body.contains(&needed) {
                problems.push(format!("{route}: the 403 does not name {needed}: {body}"));
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// The status of `route` called with `bearer`.
async fn call(port: &Router, route: &str, bearer: Option<&str>) -> Result<StatusCode, String> {
    Ok(call_with_body(port, route, bearer).await?.0)
}

/// The status and body of `route` called with `bearer`.
async fn call_with_body(
    port: &Router,
    route: &str,
    bearer: Option<&str>,
) -> Result<(StatusCode, String), String> {
    let Some((method, path)) = route.split_once(' ') else {
        return Err(format!("\"{route}\" is not \"METHOD path\""));
    };
    let mut request = Request::builder()
        .method(method)
        .uri(super::frozen::with_placeholders_filled(path));
    if let Some(bearer) = bearer {
        request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    let request = request
        .body(Body::empty())
        .map_err(|error| format!("{route}: {error}"))?;
    let response = port
        .clone()
        .oneshot(request)
        .await
        .map_err(|error| format!("{route}: {error}"))?;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .map_err(|error| format!("{route}: {error}"))?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}
