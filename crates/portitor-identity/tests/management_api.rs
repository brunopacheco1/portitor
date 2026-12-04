// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The identity management API: API key, credential requests, credentials,
//! and the generated `OpenAPI` description.
#![allow(clippy::unwrap_used, missing_docs)]

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::*;
use portitor_identity::management::openapi_json;
use portitor_runtime::health::{HealthChecks, management_app};
use portitor_runtime::testing::access_tokens::{Needs, TestIdentityProvider, check_scope_table};
use portitor_runtime::testing::frozen;
use portitor_runtime::testing::management_calls::{
    Call, statuses_other_than, with_a_wrong_body, with_odd_paths_and_queries, without_the_key,
};
use serde_json::{Value, json};

fn authed(request: axum::http::request::Builder) -> axum::http::request::Builder {
    request.header(header::AUTHORIZATION, format!("Bearer {API_KEY}"))
}

fn new_request(body: &Value) -> Request<Body> {
    authed(Request::post("/v1/credential-requests"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn every_call_needs_the_key_except_the_description() {
    let world = World::new();
    for (method, path) in [
        ("POST", "/v1/credential-requests"),
        ("GET", "/v1/credentials"),
        ("DELETE", "/v1/credentials/c-1"),
        ("GET", "/v1/offers"),
        ("GET", "/v1/credential-requests"),
        ("GET", "/v1/credential-requests/h-1"),
        ("POST", "/v1/offers/request"),
        ("POST", "/v1/gaiax/compliance"),
        ("GET", "/v1/gaiax/compliance"),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, "Bearer wrong")
            .body(Body::empty())
            .unwrap();
        let (status, body) = call(&world.management, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(body["status"], 401);
    }
    let (status, spec) = call(
        &world.management,
        Request::get("/v1/openapi.json")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(spec["paths"]["/v1/credential-requests"].is_object());
}

#[tokio::test]
async fn credential_requests() {
    let world = World::new();
    let (status, body) = call(
        &world.management,
        new_request(&json!({"issuerDid": ISSUER, "holderPid": "h-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body, json!({"holderPid": "h-1"}));
    let (status, _) = call(
        &world.management,
        new_request(&json!({"issuerDid": ISSUER, "holderPid": "h-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = call(
        &world.management,
        new_request(&json!({"issuerDid": "did:web:untrusted.example"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = call(&world.management, new_request(&json!({"issuer": ISSUER}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// `gaiax:` holder ids are the identity's own (its Gaia-X credentials),
/// whether the request is only recorded or sent to the issuer.
#[tokio::test]
async fn gaiax_holder_pids_are_reserved() {
    let world = World::new();
    for body in [
        json!({"issuerDid": ISSUER, "holderPid": "gaiax:compliance"}),
        json!({"issuerDid": ISSUER, "holderPid": "gaiax:x", "credentialIds": ["membership"]}),
    ] {
        let (status, problem) = call(&world.management, new_request(&body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
        let detail = problem["detail"].as_str().unwrap_or_default();
        assert!(detail.contains("must not start with gaiax:"), "{problem}");
    }
}

#[tokio::test]
async fn list_and_delete_credentials() {
    let world = World::new();
    let pid = world.request_credentials().await;
    let jwt = world.issuer.vc20("MembershipCredential", HOLDER);
    let (status, _) = world
        .deliver(&pid, &[("vc20-bssl/jwt", "MembershipCredential", &jwt)])
        .await;
    assert_eq!(status, StatusCode::OK);

    let list = || {
        call(
            &world.management,
            authed(Request::get("/v1/credentials"))
                .body(Body::empty())
                .unwrap(),
        )
    };
    let (status, credentials) = list().await;
    assert_eq!(status, StatusCode::OK);
    let credential = &credentials[0];
    assert_eq!(credential["issuer"], ISSUER);
    assert_eq!(credential["profile"], "vc20-bssl/jwt");
    assert_eq!(credential["expiry"], "2099-01-01T00:00:00Z");
    // not checked yet (TD-20; the check is off in these tests)
    assert_eq!(credential["status"], Value::Null);
    assert_eq!(credential["statusCheckedAt"], Value::Null);
    assert_eq!(
        credential["types"],
        json!(["VerifiableCredential", "MembershipCredential"])
    );
    let id = credential["id"].as_str().unwrap().to_owned();

    let delete = |id: &str| {
        call(
            &world.management,
            authed(Request::delete(format!(
                "/v1/credentials/{}",
                urlencode(id)
            )))
            .body(Body::empty())
            .unwrap(),
        )
    };
    assert_eq!(delete(&id).await.0, StatusCode::NO_CONTENT);
    assert_eq!(delete(&id).await.0, StatusCode::NOT_FOUND);
    assert_eq!(list().await.1, json!([]));
}

/// `docs/api/identity-management-openapi.json` is what the code
/// generates. After changing the API, regenerate it:
/// `PORTITOR_UPDATE_OPENAPI=1 cargo test -p portitor-identity --test management_api`.
#[test]
fn published_description_is_current() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/api/identity-management-openapi.json"
    );
    let generated = format!("{}\n", openapi_json());
    if std::env::var_os("PORTITOR_UPDATE_OPENAPI").is_some() {
        std::fs::write(path, &generated).unwrap();
    }
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        committed == generated,
        "docs/api/identity-management-openapi.json is out of date; see this test's doc comment"
    );
    let spec: Value = serde_json::from_str(&generated).unwrap();
    assert!(spec["openapi"].as_str().unwrap().starts_with("3.1"));
    assert_eq!(
        spec["components"]["securitySchemes"]["api_key"]["scheme"],
        "bearer"
    );
    for path in [
        "/v1/credential-requests",
        "/v1/credential-requests/{holderPid}",
        "/v1/credentials",
        "/v1/credentials/{id}",
        "/v1/offers",
        "/v1/offers/request",
        "/v1/gaiax/compliance",
    ] {
        assert!(spec["paths"][path].is_object(), "{path}");
    }
}

/// Every route of the management API, with a body it accepts where it
/// reads one.
fn every_call() -> Vec<Call> {
    // without credential ids the request is only recorded, not sent
    let request = json!({"issuerDid": ISSUER, "credentialIds": [], "holderPid": "h-1"});
    let offered = json!({"issuerDid": ISSUER, "credentialIds": ["membership"]});
    vec![
        Call::post("/v1/credential-requests", request),
        Call::without_body("GET", "/v1/credential-requests"),
        Call::without_body("GET", "/v1/credential-requests/h-1"),
        Call::without_body("GET", "/v1/credentials"),
        Call::without_body("DELETE", "/v1/credentials/c-1"),
        Call::without_body("GET", "/v1/offers"),
        Call::post("/v1/offers/request", offered),
        Call::without_body("POST", "/v1/gaiax/compliance"),
        Call::without_body("GET", "/v1/gaiax/compliance"),
    ]
}

#[tokio::test]
async fn every_route_answers_401_without_the_key_and_never_403() {
    let world = World::new();
    let answers = without_the_key(&world.management, &every_call(), API_KEY).await;
    assert_eq!(answers.len(), 9 * 6);
    assert_eq!(statuses_other_than(&[401], &answers), "");
}

/// What is not answered 400 today. A `holderPid` that is empty or
/// only spaces is refused; one of 100 000 letters is kept as it is. `POST /v1/offers/request` looks the offer up before it
/// looks at the values, and finds none (404).
const WRONG_BODIES_NOT_ANSWERED_400: &str = "\
POST /v1/credential-requests, holderPid is very long: 201
POST /v1/offers/request, credentialIds holds an empty text: 404
POST /v1/offers/request, credentialIds holds a very long text: 404
POST /v1/offers/request, issuerDid is empty: 404
POST /v1/offers/request, issuerDid is only spaces: 404
POST /v1/offers/request, issuerDid is very long: 404
";

#[tokio::test]
async fn every_route_refuses_a_wrong_body_with_400() {
    let world = World::new();
    // the issuer's metadata is served: an issuer that cannot be read is
    // answered 502 (TD-77), and is not what this test is about
    world.directory.json.lock().unwrap().insert(
        "https://issuer.example/api/metadata".to_owned(),
        json!({
            "@context": ["https://w3id.org/dspace-dcp/v1.0/dcp.jsonld"],
            "type": "IssuerMetadata",
            "issuer": ISSUER,
            "credentialsSupported": []
        }),
    );
    let answers = with_a_wrong_body(&world.management, &every_call(), API_KEY).await;
    assert!(answers.len() > 40, "{}", answers.len());
    assert_eq!(
        statuses_other_than(&[400], &answers),
        WRONG_BODIES_NOT_ANSWERED_400
    );
}

#[tokio::test]
async fn odd_paths_and_queries_are_never_an_error_of_the_server() {
    let world = World::new();
    let answers = with_odd_paths_and_queries(&world.management, &every_call(), API_KEY).await;
    assert_eq!(answers.len(), 9 * 14);
    // 409: the good body of a credential request, sent a second time
    assert_eq!(
        statuses_other_than(&[200, 201, 204, 400, 404, 409], &answers),
        ""
    );
}

/// What each route of the identity's management port needs from an
/// access token (ADR 0034, decision 5). A route missing here fails
/// [`every_route_needs_the_scope_of_its_row`].
const SCOPES: &[(&str, Needs)] = &[
    ("GET /health", Needs::Nothing),
    ("GET /api/check/health", Needs::Nothing),
    ("GET /api/check/liveness", Needs::Nothing),
    ("GET /api/check/readiness", Needs::Nothing),
    ("GET /api/check/startup", Needs::Nothing),
    ("GET /v1/openapi.json", Needs::Nothing),
    ("GET /v1/credential-requests", Needs::Read),
    ("POST /v1/credential-requests", Needs::Write),
    ("GET /v1/credential-requests/{holderPid}", Needs::Read),
    ("GET /v1/credentials", Needs::Read),
    ("DELETE /v1/credentials/{id}", Needs::Write),
    ("GET /v1/offers", Needs::Read),
    ("POST /v1/offers/request", Needs::Write),
    ("GET /v1/gaiax/compliance", Needs::Read),
    ("POST /v1/gaiax/compliance", Needs::Write),
];

#[tokio::test]
async fn every_route_needs_the_scope_of_its_row() {
    let world = World::new();
    let provider = TestIdentityProvider::new();
    let api = portitor_identity::management::router(
        std::sync::Arc::clone(&world.identity),
        provider.access(None),
    );
    let port = management_app(std::sync::Arc::new(HealthChecks::new()), Some(api));
    let documented = frozen::documented_management_routes(&openapi_json()).unwrap();
    let checked = check_scope_table(&port, "identity-api", &provider, SCOPES, &documented);
    if let Err(problems) = checked.await {
        panic!("{problems}");
    }
}
