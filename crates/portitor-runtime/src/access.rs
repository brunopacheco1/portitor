// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Who may call a management API, and what they may do (ADR 0034).
//!
//! Two ways in, both as `Authorization: Bearer <value>`:
//!
//! - the API key (`PORTITOR_MANAGEMENT_API_KEY_FILE`), which keeps every
//!   right, as in 1.0;
//! - an OAuth 2.0 access token of the participant's own identity
//!   provider (RFC 9068), when `PORTITOR_OAUTH2_ISSUER`,
//!   `PORTITOR_OAUTH2_JWKS_URL` and `PORTITOR_OAUTH2_AUDIENCE` are set.
//!   The token's `scope` claim says what the caller may do, in Eclipse
//!   EDC's grammar (`portitor_oauth2::scope`).
//!
//! [`authorize`] is the middleware in front of the protected routes. It
//! answers 401 for no key and no valid token, 403 for a valid token
//! without the scope the call needs, and otherwise puts the [`Caller`]
//! into the request for the handler. It writes the audit line
//! ([`crate::audit`]).
//!
//! Several replicas: each process keeps its own copy of the identity
//! provider's keys ([`JwksCache`]); the copy only saves requests, and a
//! token is checked the same way by every replica.

use std::ffi::OsString;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{FromRequestParts, MatchedPath, RawPathParams, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use portitor_oauth2::{Expected, KeySet, Level, UnverifiedToken};
// tokio's clock, so that a test can move it on (`tokio::time::advance`)
use tokio::time::Instant;

use crate::api_key::{ApiKey, problem};
use crate::audit::{self, AuditLine};
use crate::http::{Sender, bearer_token_in};
use crate::system::now_secs;

/// How long the identity provider's keys are kept unless
/// `PORTITOR_OAUTH2_JWKS_CACHE_SECONDS` says otherwise, as Eclipse EDC's
/// `edc.iam.oauth2.jwks.cache.validity` (5 minutes).
pub const DEFAULT_JWKS_CACHE_SECONDS: u64 = 300;

/// The keys are read at most once in this time, counted from the last
/// try: a token signed with a key that is not in the copy reads them
/// again (the provider may have added a key), but a caller with made-up
/// key ids, or a provider that is down, must not make us call it on each
/// request.
pub const MIN_JWKS_REFRESH: Duration = Duration::from_secs(10);

/// The OAuth 2.0 settings of a management API, read but not yet checked
/// (each value trimmed; empty is not set). [`OAuth2Settings::check`]
/// says whether they fit together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OAuth2Settings {
    /// `PORTITOR_OAUTH2_ISSUER`.
    pub issuer: Option<String>,
    /// `PORTITOR_OAUTH2_JWKS_URL`.
    pub jwks_url: Option<String>,
    /// `PORTITOR_OAUTH2_JWKS_CACHE_SECONDS`.
    pub jwks_cache_seconds: Option<String>,
    /// `PORTITOR_OAUTH2_AUDIENCE`.
    pub audience: Option<String>,
}

/// Checked OAuth 2.0 settings: tokens are accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuth2Config {
    /// The identity provider's issuer identifier; a token's `iss` must
    /// be exactly this.
    pub issuer: String,
    /// Where the identity provider serves its keys (its `jwks_uri`).
    pub jwks_url: String,
    /// How long the keys are kept.
    pub jwks_cache: Duration,
    /// This API's name at the identity provider; a token's `aud` must
    /// hold it.
    pub audience: String,
}

impl OAuth2Settings {
    /// Reads the four settings with `var`.
    pub fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Self {
        let text = |name: &str| crate::settings::text(&var, name);
        Self {
            issuer: text("PORTITOR_OAUTH2_ISSUER"),
            jwks_url: text("PORTITOR_OAUTH2_JWKS_URL"),
            jwks_cache_seconds: text("PORTITOR_OAUTH2_JWKS_CACHE_SECONDS"),
            audience: text("PORTITOR_OAUTH2_AUDIENCE"),
        }
    }

    /// `None` when none of the issuer, the key URL and the audience is
    /// set: tokens are not accepted.
    ///
    /// # Errors
    /// Only some of the three are set (the text names the missing ones),
    /// the cache time is not a number from 1 to 86400, or the key URL is
    /// not `https://` (`http://` only with `allow_http`).
    pub fn check(&self, allow_http: bool) -> Result<Option<OAuth2Config>, String> {
        let (issuer, jwks_url, audience) = match (&self.issuer, &self.jwks_url, &self.audience) {
            (None, None, None) => return Ok(None),
            (Some(issuer), Some(jwks_url), Some(audience)) => (issuer, jwks_url, audience),
            _ => {
                let mut missing = Vec::new();
                for (name, value) in [
                    ("PORTITOR_OAUTH2_ISSUER", &self.issuer),
                    ("PORTITOR_OAUTH2_JWKS_URL", &self.jwks_url),
                    ("PORTITOR_OAUTH2_AUDIENCE", &self.audience),
                ] {
                    if value.is_none() {
                        missing.push(name);
                    }
                }
                return Err(format!(
                    "access tokens need PORTITOR_OAUTH2_ISSUER, PORTITOR_OAUTH2_JWKS_URL and PORTITOR_OAUTH2_AUDIENCE; missing: {}",
                    missing.join(", ")
                ));
            }
        };
        if !crate::http::outbound_url_allowed(jwks_url, allow_http) {
            return Err(format!(
                "PORTITOR_OAUTH2_JWKS_URL must be an https:// URL (http:// only with PORTITOR_ALLOW_HTTP), not {jwks_url:?}"
            ));
        }
        let seconds = crate::settings::bounded_number(
            "PORTITOR_OAUTH2_JWKS_CACHE_SECONDS",
            self.jwks_cache_seconds.as_deref(),
            1..=86_400,
            DEFAULT_JWKS_CACHE_SECONDS,
        )?;
        Ok(Some(OAuth2Config {
            issuer: issuer.clone(),
            jwks_url: jwks_url.clone(),
            jwks_cache: Duration::from_secs(seconds),
            audience: audience.clone(),
        }))
    }
}

/// The identity provider's keys, read from its key URL and kept for a
/// while. One per process; it only saves requests: every replica checks
/// a token the same way (ARCHITECTURE principle 14).
///
/// The keys are read at most once every [`MIN_JWKS_REFRESH`], counted
/// from the last try, whether it worked or not, and by one task at a
/// time: the others wait for it and then use what it read. A try that
/// fails keeps the old keys, so a known `kid` still verifies while the
/// identity provider is down.
pub struct JwksCache {
    sender: Arc<dyn Sender>,
    url: String,
    keep_for: Duration,
    /// The keys and the times of the last read and the last try. The lock
    /// is held only to copy or replace the values, never across an
    /// `.await`.
    copy: Mutex<KeyCopy>,
    /// Held by the one task that reads the keys (an async lock: it is
    /// held across the request).
    reading: tokio::sync::Mutex<()>,
}

/// What [`JwksCache`] keeps.
#[derive(Default)]
struct KeyCopy {
    /// The keys of the last read that worked, and when it was.
    keys: Option<(Arc<KeySet>, Instant)>,
    /// When the keys were last asked for, whether it worked or not.
    last_try: Option<Instant>,
}

impl std::fmt::Debug for JwksCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JwksCache")
            .field("url", &self.url)
            .field("keep_for", &self.keep_for)
            .finish_non_exhaustive()
    }
}

/// What [`JwksCache::keys_for`] does with the copy it has.
enum Choice {
    /// Use these keys.
    Use(Arc<KeySet>),
    /// No keys, and no read allowed yet.
    NoKeys,
    /// Read the keys.
    Read,
}

impl JwksCache {
    /// Keys read from `url` with `sender`, kept for `keep_for`.
    #[must_use]
    pub fn new(sender: Arc<dyn Sender>, url: String, keep_for: Duration) -> Self {
        Self {
            sender,
            url,
            keep_for,
            copy: Mutex::new(KeyCopy::default()),
            reading: tokio::sync::Mutex::new(()),
        }
    }

    /// The keys to check a token signed by `kid` with. They are read
    /// again when the copy is older than `keep_for` or lacks `kid`, and
    /// the last try was more than [`MIN_JWKS_REFRESH`] ago. Otherwise the
    /// copy is used, also when it lacks `kid` (the token is then refused
    /// with 401).
    ///
    /// # Errors
    /// There are no keys: they were never read, and could not be read
    /// now (or were tried less than [`MIN_JWKS_REFRESH`] ago).
    pub async fn keys_for(&self, kid: Option<&str>) -> Result<Arc<KeySet>, String> {
        if let Choice::Use(keys) = self.choose(kid) {
            return Ok(keys);
        }
        // one task reads; the others wait here, then find a recent try
        let _reading = self.reading.lock().await;
        match self.choose(kid) {
            Choice::Use(keys) => return Ok(keys),
            Choice::NoKeys => {
                return Err("the keys could not be read on the last try".to_owned());
            }
            Choice::Read => {}
        }
        self.lock().last_try = Some(Instant::now());
        let read = match self.sender.get(&self.url).await {
            Ok(answer) => KeySet::from_value(answer),
            Err(error) => Err(error),
        };
        let mut copy = self.lock();
        match read {
            Ok(keys) => {
                let keys = Arc::new(keys);
                copy.keys = Some((Arc::clone(&keys), Instant::now()));
                Ok(keys)
            }
            Err(error) => match &copy.keys {
                Some((old_keys, _)) => {
                    tracing::warn!(%error, "cannot read the identity provider's keys again (PORTITOR_OAUTH2_JWKS_URL); the keys read before are used");
                    Ok(Arc::clone(old_keys))
                }
                None => Err(error),
            },
        }
    }

    /// Whether the copy serves a token signed by `kid`, or the keys are
    /// to be read.
    fn choose(&self, kid: Option<&str>) -> Choice {
        let copy = self.lock();
        let tried_recently = match copy.last_try {
            Some(at) => at.elapsed() < MIN_JWKS_REFRESH,
            None => false,
        };
        match &copy.keys {
            Some((keys, read_at)) => {
                let fresh = read_at.elapsed() < self.keep_for;
                let has_key = keys.find(kid).is_some();
                if (fresh && has_key) || tried_recently {
                    Choice::Use(Arc::clone(keys))
                } else {
                    Choice::Read
                }
            }
            None if tried_recently => Choice::NoKeys,
            None => Choice::Read,
        }
    }

    /// The copy. A lock poisoned by a panic still holds valid values
    /// (each is replaced whole), so it is used as it is.
    fn lock(&self) -> std::sync::MutexGuard<'_, KeyCopy> {
        match self.copy.lock() {
            Ok(copy) => copy,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

/// What a token is checked against, and where the keys come from.
#[derive(Debug)]
pub struct TokenCheck {
    issuer: String,
    audience: String,
    keys: JwksCache,
}

impl TokenCheck {
    /// The check of `config`, reading keys with `sender`.
    #[must_use]
    pub fn new(config: OAuth2Config, sender: Arc<dyn Sender>) -> Self {
        Self {
            keys: JwksCache::new(sender, config.jwks_url, config.jwks_cache),
            issuer: config.issuer,
            audience: config.audience,
        }
    }
}

/// The ways into one management API: its key, access tokens, or both.
#[derive(Debug, Default)]
pub struct ManagementAccess {
    /// The API key; it keeps every right.
    pub key: Option<ApiKey>,
    /// The access token check, when tokens are accepted.
    pub tokens: Option<TokenCheck>,
}

/// The key alone, as in 1.0.
impl From<ApiKey> for ManagementAccess {
    fn from(key: ApiKey) -> Self {
        Self {
            key: Some(key),
            tokens: None,
        }
    }
}

/// The scope names of one management API, and the calls that only read
/// although they are `POST`.
#[derive(Debug, Clone, Copy)]
pub struct ApiScopes {
    /// The component, as named in the audit line (`portitor-connector`).
    pub component: &'static str,
    /// The API in the scope grammar: `management-api`, `identity-api`
    /// or `issuer-admin-api`, as in Eclipse EDC.
    pub api: &'static str,
    /// Routes (as the router names them, for example
    /// `/v1/catalog/request`) whose `POST` only reads: they need `read`.
    pub posts_that_read: &'static [&'static str],
}

/// The connector's management API.
pub const CONNECTOR_API: ApiScopes = ApiScopes {
    component: "portitor-connector",
    api: "management-api",
    // asking a provider for its catalog or a dataset changes nothing here
    posts_that_read: &["/v1/catalog/request", "/v1/catalog/dataset/request"],
};

/// The identity component's management API.
pub const IDENTITY_API: ApiScopes = ApiScopes {
    component: "portitor-identity",
    api: "identity-api",
    posts_that_read: &[],
};

/// The issuer's management API.
pub const ISSUER_API: ApiScopes = ApiScopes {
    component: "portitor-issuer",
    api: "issuer-admin-api",
    posts_that_read: &[],
};

/// The resource of the connector's scope for a transfer's data address,
/// as Eclipse EDC names it: `management-api:edrs:read` (EDR, endpoint
/// data reference).
pub const DATA_ADDRESS_RESOURCE: &str = "edrs";

/// The state of [`authorize`]: one API's scopes and its ways in.
#[derive(Debug)]
pub struct Guard {
    scopes: ApiScopes,
    access: ManagementAccess,
}

impl Guard {
    /// The guard of the API named by `scopes`.
    #[must_use]
    pub fn new(scopes: ApiScopes, access: ManagementAccess) -> Self {
        Self { scopes, access }
    }
}

/// Who called, put into the request's extensions by [`authorize`]. Not
/// the caller of a DSP endpoint (`portitor_connector::auth::Caller`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagementCaller {
    /// The key or the token's `iss` and `sub`.
    pub who: Actor,
    /// Whether the caller may change things: the key, or a token with
    /// the API's `write` (or `admin`) scope. A handler checks it when a
    /// call whose route only reads asks for more (the connector's
    /// catalog calls with `additionalScopes`, ADR 0034, decision 5).
    pub may_write: bool,
    /// Whether the caller may see a transfer's data address: the key, or
    /// a token with `management-api:edrs:read` (ADR 0034).
    pub may_read_data_address: bool,
}

impl ManagementCaller {
    /// The API key holder: every right.
    #[must_use]
    pub fn api_key() -> Self {
        Self {
            who: Actor::ApiKey,
            may_write: true,
            may_read_data_address: true,
        }
    }
}

/// Who a call is from, as the audit line names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    /// The holder of the API key.
    ApiKey,
    /// The person or application of an access token.
    Token {
        /// `iss`.
        issuer: String,
        /// `sub`.
        subject: String,
    },
}

/// A handler puts this into its response when the response holds a
/// transfer's data address, so the read is written to the audit log.
#[derive(Debug, Clone, Copy)]
pub struct DataAddressShown;

/// A handler puts this into its response when the call needed `write`
/// although its route only reads (ADR 0034, decision 5): the call is
/// written to the audit log, and a 403 with the reason `scope`.
#[derive(Debug, Clone, Copy)]
pub struct NeededWrite;

/// The level a call needs: `GET` and the `POST`s of
/// [`ApiScopes::posts_that_read`] read; every other method writes.
#[must_use]
pub fn needed_level(method: &Method, route: &str, scopes: &ApiScopes) -> Level {
    if method == Method::GET
        || method == Method::HEAD
        || (method == Method::POST && scopes.posts_that_read.contains(&route))
    {
        Level::Read
    } else {
        Level::Write
    }
}

/// The scope `level` of `api`, as a token would hold it
/// (`management-api:write`).
#[must_use]
pub fn scope_name(api: &str, level: Level) -> String {
    match level {
        Level::Read => format!("{api}:read"),
        Level::Write => format!("{api}:write"),
    }
}

/// 403 for a valid token without `scope`; the detail names the scope
/// needed (RFC 6750, section 3.1), so that the console can show it.
#[must_use]
pub fn forbidden(scope: &str) -> Response {
    problem(
        StatusCode::FORBIDDEN,
        &format!("the access token's scopes do not allow this call: it needs {scope}"),
    )
}

/// What a handler answers when `caller` lacks `write` on `api` for a
/// call whose route only reads: 403, marked [`NeededWrite`] for the
/// audit line.
#[must_use]
pub fn write_needed(api: &str) -> Response {
    let mut response = forbidden(&scope_name(api, Level::Write));
    response.extensions_mut().insert(NeededWrite);
    response
}

/// Middleware: lets a call through with the API key, or with an access
/// token whose scopes allow it; writes the audit line. Use it as
/// `route_layer(from_fn_with_state(Arc<Guard>, authorize))`, so that
/// the route is known.
pub async fn authorize(State(guard): State<Arc<Guard>>, request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();
    let route = parts
        .extensions
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned())
        .unwrap_or_default();
    let method = parts.method.clone();
    let mut line = AuditLine {
        component: guard.scopes.component,
        method: method.as_str().to_owned(),
        route: route.clone(),
        process_ids: String::new(),
        who: None,
        result: 0,
        data_address: false,
        reason: None,
    };
    let caller = match identify(&guard, &parts.headers, &method, &route).await {
        Ok(caller) => caller,
        Err(rejection) => {
            // the ids from the path of a caller without a valid key or
            // token are not written: anyone could put any text there
            if rejection.who.is_some() {
                line.process_ids = process_ids_of(&mut parts).await;
            }
            line.who = rejection.who;
            line.result = rejection.response.status().as_u16();
            line.reason = Some(rejection.reason);
            audit::write(&line);
            return rejection.response;
        }
    };
    line.process_ids = process_ids_of(&mut parts).await;
    line.who = Some(caller.who.clone());
    parts.extensions.insert(caller);
    let response = next.run(Request::from_parts(parts, body)).await;
    line.result = response.status().as_u16();
    line.data_address = response.extensions().get::<DataAddressShown>().is_some();
    let needed_write = response.extensions().get::<NeededWrite>().is_some();
    if needed_write && response.status() == StatusCode::FORBIDDEN {
        line.reason = Some(reason::SCOPE);
    }
    let is_write = needed_level(&method, &route, &guard.scopes) == Level::Write;
    // reads that show no data address are not audited (ADR 0034,
    // decision 8)
    if line.data_address || is_write || needed_write {
        audit::write(&line);
    }
    response
}

/// The ids in the path of the request of `parts`, for the audit line.
async fn process_ids_of(parts: &mut axum::http::request::Parts) -> String {
    match RawPathParams::from_request_parts(parts, &()).await {
        Ok(params) => audit::process_ids(&params),
        Err(_) => String::new(),
    }
}

/// The reasons of a refused call in the audit line: fixed words, never
/// a text the caller sent.
pub mod reason {
    /// No `Authorization: Bearer` value.
    pub const NO_CREDENTIALS: &str = "no_credentials";
    /// Not the API key, and access tokens are not accepted.
    pub const NOT_THE_KEY: &str = "not_the_key";
    /// The token's scopes do not allow the call.
    pub const SCOPE: &str = "scope";
    /// The identity provider's keys could not be read.
    pub const KEYS_UNAVAILABLE: &str = "keys_unavailable";
}

/// Why a call was not let through. Returned in a `Box`: it holds a whole
/// answer, and boxing keeps the `Result` small.
struct Rejection {
    /// 401, 403 or 503.
    response: Response,
    /// For the audit line, never for the caller: one of [`reason`] or
    /// [`portitor_oauth2::Refusal::category`].
    reason: &'static str,
    /// The token's caller, when the token was valid (a 403).
    who: Option<Actor>,
}

/// The caller of a request with `headers`, or why it is refused.
async fn identify(
    guard: &Guard,
    headers: &axum::http::HeaderMap,
    method: &Method,
    route: &str,
) -> Result<ManagementCaller, Box<Rejection>> {
    let Some(presented) = bearer_token_in(headers) else {
        return Err(unauthorized(reason::NO_CREDENTIALS));
    };
    if let Some(key) = &guard.access.key
        && key.matches(presented.as_bytes())
    {
        return Ok(ManagementCaller::api_key());
    }
    let Some(tokens) = &guard.access.tokens else {
        return Err(unauthorized(reason::NOT_THE_KEY));
    };
    let expected = Expected {
        issuer: &tokens.issuer,
        audience: &tokens.audience,
        now: now_secs(),
    };
    let token = UnverifiedToken::parse(presented, &expected)
        .map_err(|refusal| unauthorized(refusal.category()))?;
    let keys = match tokens.keys.keys_for(token.kid()).await {
        Ok(keys) => keys,
        Err(error) => {
            tracing::warn!(%error, "cannot read the identity provider's keys (PORTITOR_OAUTH2_JWKS_URL)");
            return Err(Box::new(Rejection {
                response: problem(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "cannot check access tokens now: the identity provider's keys cannot be read",
                ),
                reason: reason::KEYS_UNAVAILABLE,
                who: None,
            }));
        }
    };
    let access = token
        .verify(&keys)
        .map_err(|refusal| unauthorized(refusal.category()))?;
    let who = Actor::Token {
        issuer: access.issuer.clone(),
        subject: access.subject.clone(),
    };
    let api = guard.scopes.api;
    let needed = needed_level(method, route, &guard.scopes);
    if !access.scopes.allow(api, needed) {
        return Err(Box::new(Rejection {
            response: forbidden(&scope_name(api, needed)),
            reason: reason::SCOPE,
            who: Some(who),
        }));
    }
    Ok(ManagementCaller {
        who,
        may_write: access.scopes.allow(api, Level::Write),
        may_read_data_address: access.scopes.allow_resource(
            api,
            DATA_ADDRESS_RESOURCE,
            Level::Read,
        ),
    })
}

/// 401 with `WWW-Authenticate: Bearer`; the reason goes to the audit
/// line only.
fn unauthorized(reason: &'static str) -> Box<Rejection> {
    let mut response = problem(
        StatusCode::UNAUTHORIZED,
        "missing or wrong API key or access token",
    );
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    Box::new(Rejection {
        response,
        reason,
        who: None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
