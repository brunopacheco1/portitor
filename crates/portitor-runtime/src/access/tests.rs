// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Tests of the management API access check and its audit line.

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::extract::Extension;
use axum::response::IntoResponse;
use axum::routing::get;
use portitor_dcp::{Jwk, SigningKey, Unsigned};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::*;
use crate::BoxFuture;

const ISSUER: &str = "https://idp.example/realms/acme";
const AUDIENCE: &str = "portitor-connector";
const KEY: &str = "0123456789abcdef0123456789abcdef-test-only";

/// The identity provider: its key, and the JWK Set it serves.
struct Provider {
    key: SigningKey,
    kid: &'static str,
}

impl Provider {
    fn new(kid: &'static str) -> Self {
        Self {
            key: SigningKey::generate().unwrap(),
            kid,
        }
    }

    fn key_set(&self) -> Value {
        let Jwk::EC { crv, x, y } = self.key.public_jwk() else {
            panic!("an EC key")
        };
        json!({"keys": [{"kid": self.kid, "kty": "EC", "use": "sig", "crv": crv, "x": x, "y": y}]})
    }

    /// An access token for `sub` with `scope`, valid for five minutes.
    fn token(&self, scope: &str) -> String {
        self.token_from(ISSUER, scope)
    }

    /// Like [`Provider::token`], with `iss` set to `issuer`.
    fn token_from(&self, issuer: &str, scope: &str) -> String {
        let claims = json!({
            "iss": issuer, "sub": "alice", "aud": AUDIENCE, "azp": "portitor-console",
            "exp": now_secs() + 300, "iat": now_secs(), "scope": scope
        });
        let mut header = serde_json::Map::new();
        header.insert("typ".to_owned(), Value::from("at+jwt"));
        let unsigned = Unsigned::with_header(header, &claims).unwrap();
        self.key.sign_unsigned(self.kid, &unsigned).unwrap()
    }
}

/// Serves one JWK Set (or fails), and counts the reads.
struct FakeJwks {
    answer: Mutex<Result<Value, String>>,
    reads: AtomicUsize,
}

impl FakeJwks {
    fn serving(answer: Result<Value, String>) -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(answer),
            reads: AtomicUsize::new(0),
        })
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn now_serves(&self, answer: Result<Value, String>) {
        *self.answer.lock().unwrap() = answer;
    }
}

impl Sender for FakeJwks {
    fn post<'a>(&'a self, _url: &'a str, _body: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async { Err("not used".to_owned()) })
    }

    fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<Value, String>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let answer = self.answer.lock().unwrap().clone();
        Box::pin(async move {
            // takes a moment, so that calls at the same time overlap
            tokio::time::sleep(Duration::from_millis(10)).await;
            answer
        })
    }
}

fn config() -> OAuth2Config {
    OAuth2Config {
        issuer: ISSUER.to_owned(),
        jwks_url: "https://idp.example/certs".to_owned(),
        jwks_cache: Duration::from_secs(300),
        audience: AUDIENCE.to_owned(),
    }
}

/// A router with one read route and one write route behind the guard;
/// the read route shows whether the caller may see a data address.
fn app(jwks: Arc<FakeJwks>) -> Router {
    let access = ManagementAccess {
        key: Some(ApiKey::new(KEY).unwrap()),
        tokens: Some(TokenCheck::new(config(), jwks)),
    };
    let guard = Arc::new(Guard::new(CONNECTOR_API, access));
    Router::new()
        .route(
            "/v1/transfers/{consumerPid}",
            get(
                |Extension(caller): Extension<ManagementCaller>| async move {
                    let mut response = format!("{}", caller.may_read_data_address).into_response();
                    if caller.may_read_data_address {
                        response.extensions_mut().insert(DataAddressShown);
                    }
                    response
                },
            ),
        )
        .route(
            "/v1/negotiations",
            axum::routing::post(|| async { "started" }),
        )
        .route(
            "/v1/catalog/request",
            axum::routing::post(|| async { "catalog" }),
        )
        // as the connector's catalog calls with additionalScopes
        .route(
            "/v1/catalog/dataset/request",
            axum::routing::post(
                |Extension(caller): Extension<ManagementCaller>| async move {
                    if !caller.may_write {
                        return write_needed("management-api");
                    }
                    let mut response = "dataset".into_response();
                    response.extensions_mut().insert(NeededWrite);
                    response
                },
            ),
        )
        .route_layer(axum::middleware::from_fn_with_state(guard, authorize))
}

async fn call(app: &Router, method: &str, path: &str, bearer: Option<&str>) -> (u16, String) {
    let mut request = axum::http::Request::builder().method(method).uri(path);
    if let Some(bearer) = bearer {
        request = request.header("authorization", format!("Bearer {bearer}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), 1 << 16)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn the_key_keeps_every_right() {
    let app = app(FakeJwks::serving(Err("down".into())));
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(KEY)).await,
        (200, "true".to_owned())
    );
    assert_eq!(
        call(&app, "POST", "/v1/negotiations", Some(KEY)).await.0,
        200
    );
}

#[tokio::test]
async fn a_read_scope_reads_without_the_data_address_and_cannot_write() {
    let provider = Provider::new("k1");
    let app = app(FakeJwks::serving(Ok(provider.key_set())));
    let token = provider.token("openid management-api:read");
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&token)).await,
        (200, "false".to_owned())
    );
    // asking for a catalog only reads
    assert_eq!(
        call(&app, "POST", "/v1/catalog/request", Some(&token))
            .await
            .0,
        200
    );
    let (status, body) = call(&app, "POST", "/v1/negotiations", Some(&token)).await;
    assert_eq!(status, 403);
    assert!(body.contains("it needs management-api:write"), "{body}");
}

#[tokio::test]
async fn write_and_edrs_scopes() {
    let provider = Provider::new("k1");
    let app = app(FakeJwks::serving(Ok(provider.key_set())));
    let token = provider.token("management-api:write management-api:edrs:read");
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&token)).await,
        (200, "true".to_owned())
    );
    assert_eq!(
        call(&app, "POST", "/v1/negotiations", Some(&token)).await.0,
        200
    );
    // a scope of another API gives nothing here
    let other = provider.token("identity-api:admin");
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&other)).await.0,
        403
    );
}

#[tokio::test]
async fn no_or_wrong_credentials_are_401() {
    let provider = Provider::new("k1");
    let jwks = FakeJwks::serving(Ok(provider.key_set()));
    let app = app(Arc::clone(&jwks));
    assert_eq!(call(&app, "GET", "/v1/transfers/t1", None).await.0, 401);
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some("not-the-key"))
            .await
            .0,
        401
    );
    // a token of another provider: same kid, another key
    let stranger = Provider::new("k1").token("management-api:admin");
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&stranger))
            .await
            .0,
        401
    );
    // a refused text read no keys
    assert_eq!(jwks.reads(), 1);
}

#[tokio::test]
async fn keys_not_readable_is_503() {
    let provider = Provider::new("k1");
    let app = app(FakeJwks::serving(Err("connection refused".into())));
    let token = provider.token("management-api:read");
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&token)).await.0,
        503
    );
}

#[tokio::test]
async fn keys_are_kept_and_read_again_for_a_new_kid_at_most_every_ten_seconds() {
    let provider = Provider::new("k1");
    let jwks = FakeJwks::serving(Ok(provider.key_set()));
    let cache = JwksCache::new(
        Arc::clone(&jwks) as Arc<dyn Sender>,
        "https://idp.example/certs".into(),
        Duration::from_secs(300),
    );
    assert!(
        cache
            .keys_for(Some("k1"))
            .await
            .unwrap()
            .find(Some("k1"))
            .is_some()
    );
    assert!(cache.keys_for(Some("k1")).await.is_ok());
    assert_eq!(jwks.reads(), 1);
    // an unknown kid right after a read: the copy is used
    assert!(
        cache
            .keys_for(Some("k2"))
            .await
            .unwrap()
            .find(Some("k2"))
            .is_none()
    );
    assert_eq!(jwks.reads(), 1);
}

fn cache(jwks: &Arc<FakeJwks>, keep_for: Duration) -> JwksCache {
    JwksCache::new(
        Arc::clone(jwks) as Arc<dyn Sender>,
        "https://idp.example/certs".into(),
        keep_for,
    )
}

/// The paused clock of these tests is tokio's: `advance` moves it on.
#[tokio::test(start_paused = true)]
async fn keys_are_read_again_when_old() {
    let provider = Provider::new("k1");
    let jwks = FakeJwks::serving(Ok(provider.key_set()));
    let cache = cache(&jwks, Duration::from_secs(1));
    cache.keys_for(Some("k1")).await.unwrap();
    tokio::time::advance(Duration::from_secs(2)).await;
    // old, but read less than ten seconds ago
    cache.keys_for(Some("k1")).await.unwrap();
    assert_eq!(jwks.reads(), 1);
    tokio::time::advance(MIN_JWKS_REFRESH).await;
    cache.keys_for(Some("k1")).await.unwrap();
    assert_eq!(jwks.reads(), 2);
}

#[tokio::test(start_paused = true)]
async fn many_unknown_kids_at_once_read_the_keys_once() {
    let provider = Provider::new("k1");
    let jwks = FakeJwks::serving(Ok(provider.key_set()));
    let cache = Arc::new(cache(&jwks, Duration::from_secs(300)));
    cache.keys_for(Some("k1")).await.unwrap();
    tokio::time::advance(MIN_JWKS_REFRESH).await;
    let mut calls = tokio::task::JoinSet::new();
    for number in 0..20 {
        let cache = Arc::clone(&cache);
        calls.spawn(async move { cache.keys_for(Some(&format!("made-up-{number}"))).await });
    }
    while let Some(keys) = calls.join_next().await {
        assert!(keys.unwrap().is_ok());
    }
    // the first read, and one for the twenty unknown kids
    assert_eq!(jwks.reads(), 2);
    // and none again within ten seconds
    cache.keys_for(Some("made-up-again")).await.unwrap();
    assert_eq!(jwks.reads(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_failed_read_is_not_tried_again_at_once() {
    let jwks = FakeJwks::serving(Err("connection refused".into()));
    let cache = cache(&jwks, Duration::from_secs(300));
    assert!(cache.keys_for(Some("k1")).await.is_err());
    assert!(cache.keys_for(Some("k1")).await.is_err());
    assert_eq!(jwks.reads(), 1);
    tokio::time::advance(MIN_JWKS_REFRESH).await;
    assert!(cache.keys_for(Some("k1")).await.is_err());
    assert_eq!(jwks.reads(), 2);
}

#[tokio::test(start_paused = true)]
async fn old_keys_serve_a_known_kid_while_the_provider_is_down() {
    let provider = Provider::new("k1");
    let jwks = FakeJwks::serving(Ok(provider.key_set()));
    let app = app(Arc::clone(&jwks));
    let token = provider.token("management-api:read");
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&token)).await.0,
        200
    );
    jwks.now_serves(Err("connection refused".into()));
    tokio::time::advance(Duration::from_secs(301)).await;
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&token)).await.0,
        200
    );
    assert_eq!(jwks.reads(), 2);
    // within ten seconds of that try: no read
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&token)).await.0,
        200
    );
    assert_eq!(jwks.reads(), 2);
}

#[tokio::test]
async fn an_unknown_kid_right_after_a_read_is_401_without_a_read() {
    let provider = Provider::new("k1");
    let jwks = FakeJwks::serving(Ok(provider.key_set()));
    let app = app(Arc::clone(&jwks));
    let token = provider.token("management-api:read");
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&token)).await.0,
        200
    );
    let stranger = Provider::new("k2").token("management-api:read");
    assert_eq!(
        call(&app, "GET", "/v1/transfers/t1", Some(&stranger))
            .await
            .0,
        401
    );
    assert_eq!(jwks.reads(), 1);
}

#[test]
fn settings_fit_together() {
    let read = |pairs: &'static [(&'static str, &'static str)]| {
        OAuth2Settings::from_vars(crate::testing::vars(pairs)).check(false)
    };
    assert_eq!(read(&[]), Ok(None));
    let all = read(&[
        ("PORTITOR_OAUTH2_ISSUER", ISSUER),
        ("PORTITOR_OAUTH2_JWKS_URL", " https://idp.example/certs "),
        ("PORTITOR_OAUTH2_AUDIENCE", AUDIENCE),
    ]);
    assert_eq!(all, Ok(Some(config())));
    let error = read(&[("PORTITOR_OAUTH2_ISSUER", ISSUER)]).unwrap_err();
    assert!(
        error.ends_with("missing: PORTITOR_OAUTH2_JWKS_URL, PORTITOR_OAUTH2_AUDIENCE"),
        "{error}"
    );
    let error = read(&[
        ("PORTITOR_OAUTH2_ISSUER", ISSUER),
        ("PORTITOR_OAUTH2_JWKS_URL", "http://idp.example/certs"),
        ("PORTITOR_OAUTH2_AUDIENCE", AUDIENCE),
    ])
    .unwrap_err();
    assert!(
        error.starts_with("PORTITOR_OAUTH2_JWKS_URL must be"),
        "{error}"
    );
    let error = read(&[
        ("PORTITOR_OAUTH2_ISSUER", ISSUER),
        ("PORTITOR_OAUTH2_JWKS_URL", "https://idp.example/certs"),
        ("PORTITOR_OAUTH2_AUDIENCE", AUDIENCE),
        ("PORTITOR_OAUTH2_JWKS_CACHE_SECONDS", "0"),
    ])
    .unwrap_err();
    assert!(
        error.starts_with("PORTITOR_OAUTH2_JWKS_CACHE_SECONDS has an invalid value"),
        "{error}"
    );
}

/// The audit lines written while `run` runs, as JSON.
async fn audit_lines(run: impl std::future::Future<Output = ()>) -> Vec<Value> {
    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    // see `keep_a_second_subscriber`: tests run in parallel
    crate::telemetry::testing::keep_a_second_subscriber();
    let buffer = Buffer::default();
    let writer = buffer.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(move || writer.clone())
        .finish();
    {
        let _default = tracing::subscriber::set_default(subscriber);
        run.await;
    }
    let text = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    text.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["target"] == crate::audit::AUDIT)
        .collect()
}

#[tokio::test]
async fn audit_lines_name_the_caller_and_never_the_token() {
    let provider = Provider::new("k1");
    let app = app(FakeJwks::serving(Ok(provider.key_set())));
    let reader = provider.token("management-api:read");
    let stranger = provider.token_from("https://evil.example/\nforged", "management-api:read");
    let lines = audit_lines(async {
        // a read without data address: no line
        call(&app, "GET", "/v1/transfers/t1", Some(&reader)).await;
        // a refused write
        call(&app, "POST", "/v1/negotiations", Some(&reader)).await;
        // a read with the data address, by the key
        call(&app, "GET", "/v1/transfers/t2", Some(KEY)).await;
        // a write by the key
        call(&app, "POST", "/v1/negotiations", Some(KEY)).await;
        // no credentials
        call(&app, "GET", "/v1/transfers/t3", None).await;
        // a token of another issuer, with text of the caller's choosing
        call(&app, "GET", "/v1/transfers/evil", Some(&stranger)).await;
    })
    .await;
    assert_eq!(lines.len(), 5, "{lines:#?}");
    let fields: Vec<&Value> = lines.iter().map(|line| &line["fields"]).collect();
    assert_eq!(fields[0]["result"], 403);
    assert_eq!(fields[0]["actor"], "token");
    assert_eq!(fields[0]["issuer"], ISSUER);
    assert_eq!(fields[0]["subject"], "alice");
    assert_eq!(fields[0]["route"], "/v1/negotiations");
    assert_eq!(fields[0]["reason"], "scope");
    assert_eq!(fields[0]["processIds"], Value::Null);
    assert_eq!(fields[1]["actor"], "api-key");
    assert_eq!(fields[1]["dataAddress"], true);
    assert_eq!(fields[1]["processIds"], "consumerPid=t2");
    assert_eq!(fields[1]["route"], "/v1/transfers/{consumerPid}");
    assert_eq!(fields[2]["method"], "POST");
    assert_eq!(fields[2]["result"], 200);
    assert_eq!(fields[3]["result"], 401);
    assert_eq!(fields[3]["actor"], "none");
    assert_eq!(fields[3]["reason"], "no_credentials");
    // no ids from the path of a caller without a valid key or token
    assert_eq!(fields[3]["processIds"], Value::Null);
    assert_eq!(fields[4]["result"], 401);
    assert_eq!(fields[4]["reason"], "issuer");
    assert_eq!(fields[4]["processIds"], Value::Null);
    for line in &lines {
        let text = line.to_string();
        assert!(!text.contains(&reader) && !text.contains(KEY), "{text}");
        assert!(!text.contains("evil"), "{text}");
    }
}

#[tokio::test]
async fn a_read_route_that_needed_write_is_audited() {
    let provider = Provider::new("k1");
    let app = app(FakeJwks::serving(Ok(provider.key_set())));
    let reader = provider.token("management-api:read");
    let writer = provider.token("management-api:write");
    let lines = audit_lines(async {
        let (status, body) = call(&app, "POST", "/v1/catalog/dataset/request", Some(&reader)).await;
        assert_eq!(status, 403);
        assert!(body.ends_with("it needs management-api:write\"}"), "{body}");
        assert_eq!(
            call(&app, "POST", "/v1/catalog/dataset/request", Some(&writer))
                .await
                .0,
            200
        );
        // a read that needed no more: no line
        call(&app, "POST", "/v1/catalog/request", Some(&reader)).await;
    })
    .await;
    assert_eq!(lines.len(), 2, "{lines:#?}");
    assert_eq!(lines[0]["fields"]["result"], 403);
    assert_eq!(lines[0]["fields"]["reason"], "scope");
    assert_eq!(lines[0]["fields"]["subject"], "alice");
    assert_eq!(lines[1]["fields"]["result"], 200);
    assert_eq!(lines[1]["fields"]["reason"], Value::Null);
}
