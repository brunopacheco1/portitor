// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The management API: API key, starting and reading negotiations and
//! transfers as consumer, and the generated `OpenAPI` description.
#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use portitor_connector::Config;
use portitor_connector::http_client::Sender;
use portitor_connector::management::{
    ApiKey, DEFAULT_MANAGEMENT_BIND, ManagementAccess, ManagementConfig, openapi_json, router,
};
use portitor_connector::store::ConnectorStore;
use portitor_runtime::BoxFuture;
use portitor_runtime::database::{DatabaseSetting, Executor as _, Value as DbValue};
use portitor_runtime::health::{HealthChecks, management_app};
use portitor_runtime::testing::access_tokens::{Needs, TestIdentityProvider, check_scope_table};
use portitor_runtime::testing::frozen;
use portitor_runtime::testing::management_calls::{
    Call, statuses_other_than, with_a_wrong_body, with_odd_paths_and_queries, without_the_key,
};
use serde_json::{Value, json};
use tower::ServiceExt as _;

mod common;
use common::{CONSUMER, authenticating};

const KEY: &str = "test-only-0123456789abcdef0123456789abcdef";

/// Acknowledges every request as a provider would.
struct Provider;

impl Sender for Provider {
    fn post<'a>(&'a self, _: &'a str, body: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            Ok(json!({
                "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
                "@type": "ContractNegotiation",
                "providerPid": "urn:uuid:p",
                "consumerPid": body["consumerPid"],
                "state": "REQUESTED"
            }))
        })
    }
}

fn app() -> Router {
    app_with(Arc::new(Provider))
}

/// Refuses every message, as a provider that will not negotiate.
struct Refuses;

impl Sender for Refuses {
    fn post<'a>(&'a self, _: &'a str, _: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async { Err("HTTP 400 Bad Request".to_owned()) })
    }
}

/// Answers nothing, as a provider that is down.
struct Down;

impl Sender for Down {
    fn post<'a>(&'a self, _: &'a str, _: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async { Err("connection refused".to_owned()) })
    }
}

/// The management API of a consumer whose messages go to `sender`.
fn app_with(sender: Arc<dyn Sender>) -> Router {
    app_with_access(sender, ApiKey::new(KEY).unwrap().into())
}

/// Like [`app_with`], with the ways in of `access`.
fn app_with_access(sender: Arc<dyn Sender>, access: ManagementAccess) -> Router {
    let config = Config {
        participant_id: CONSUMER.into(),
        public_url: "https://consumer.example".into(),
        datasets_file: None,
        datasets_url: None,
        allowed_sources: None,
        harvest_interval_seconds: 0,
        allow_http: false,
        database: DatabaseSetting::SqliteFile("unused.db".into()),
        data_token_seconds: 3_600,
        credential_types: portitor_dsp::policy::CredentialTypes::default(),
    };
    let ports = authenticating(common::ports(sender), CONSUMER);
    let (_, connector) = portitor_connector::build(&config, ports).unwrap();
    router(connector, access)
}

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Option<String>, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let content_type = res
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (
        status,
        content_type,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn authed(req: axum::http::request::Builder) -> axum::http::request::Builder {
    req.header(header::AUTHORIZATION, format!("Bearer {KEY}"))
}

fn start_body(dataset: &str) -> Value {
    json!({
        "counterPartyAddress": "https://provider.example/dsp/2025-1",
        "counterPartyId": "did:web:provider.example",
        "offer": {"@id": format!("{dataset}:offer"), "@type": "Offer", "target": dataset,
                  "permission": [{"action": "use"}]}
    })
}

fn start(body: &Value) -> Request<Body> {
    authed(Request::post("/v1/negotiations"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn get(uri: &str) -> Request<Body> {
    authed(Request::get(uri)).body(Body::empty()).unwrap()
}

#[tokio::test]
async fn every_call_needs_the_key() {
    let app = app();
    let wrong = format!("Bearer {KEY}x");
    for auth in [None, Some("Bearer"), Some(wrong.as_str()), Some(KEY)] {
        let mut req = Request::get("/v1/negotiations");
        if let Some(a) = auth {
            req = req.header(header::AUTHORIZATION, a);
        }
        let res = app
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{auth:?}");
        assert_eq!(res.headers()[header::WWW_AUTHENTICATE], "Bearer");
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
    }
    let (s, _, _) = call(
        &app,
        Request::post("/v1/negotiations")
            .body(Body::from(start_body("d").to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // the description and the health check are open
    let (s, _, spec) = call(
        &app,
        Request::get("/v1/openapi.json")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(spec["info"]["title"], "Portitor management API");
    let res = app
        .clone()
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn start_read_and_page() {
    let app = app();
    let mut pids = Vec::new();
    for dataset in ["d1", "d2", "d3"] {
        let (s, _, n) = call(&app, start(&start_body(dataset))).await;
        assert_eq!(s, StatusCode::CREATED, "{n}");
        assert_eq!(n["state"], "REQUESTED");
        assert_eq!(n["offer"]["target"], dataset);
        assert!(n.get("agreement").is_none());
        pids.push(n["consumerPid"].as_str().unwrap().to_owned());
    }
    pids.sort();

    let (s, _, n) = call(&app, get(&format!("/v1/negotiations/{}", pids[0]))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(n["consumerPid"], pids[0].as_str());
    assert_eq!(n["counterPartyId"], "did:web:provider.example");
    // when it started and last changed (TD-62); it has not ended
    for time in ["createdAt", "updatedAt"] {
        assert!(n[time].as_str().unwrap().ends_with('Z'), "{n}");
    }
    assert!(n.get("termination").is_none(), "{n}");

    let (s, ct, _) = call(&app, get("/v1/negotiations/unknown")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(ct.as_deref(), Some("application/problem+json"));

    // a catalog offer has no target: the dataset id comes separately
    let mut from_catalog = start_body("d4");
    from_catalog["offer"]
        .as_object_mut()
        .unwrap()
        .remove("target");
    from_catalog["datasetId"] = json!("d4");
    let (s, _, n) = call(&app, start(&from_catalog)).await;
    assert_eq!(s, StatusCode::CREATED, "{n}");
    assert_eq!(n["offer"]["target"], "d4");
    pids.push(n["consumerPid"].as_str().unwrap().to_owned());
    pids.sort();

    let (s, _, page) = call(&app, get("/v1/negotiations?limit=2")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(page["negotiations"].as_array().unwrap().len(), 2);
    assert_eq!(page["next"], pids[1].as_str());
    let (_, _, page) = call(
        &app,
        get(&format!("/v1/negotiations?limit=2&after={}", pids[1])),
    )
    .await;
    assert_eq!(page["negotiations"][0]["consumerPid"], pids[2].as_str());
    assert_eq!(page["next"], pids[3].as_str());
    let (_, _, page) = call(&app, get(&format!("/v1/negotiations?after={}", pids[3]))).await;
    assert_eq!(page["negotiations"], json!([]));
    assert!(page.get("next").is_none());
    let (_, _, page) = call(&app, get("/v1/negotiations")).await;
    assert_eq!(page["negotiations"].as_array().unwrap().len(), 4);
}

/// TD-62: a negotiation that ended shows why. A first request the
/// provider refuses, or that cannot reach it, ends it without a message;
/// the reason says which of the two.
#[tokio::test]
async fn a_negotiation_shows_why_it_ended() {
    let cases: [(Arc<dyn Sender>, &str); 2] = [
        (Arc::new(Refuses), "the provider refused our message"),
        (Arc::new(Down), "the provider could not be reached"),
    ];
    for (sender, reason) in cases {
        let app = app_with(sender);
        let (s, _, started) = call(&app, start(&start_body("d1"))).await;
        assert_eq!(s, StatusCode::CREATED, "{started}");
        let uri = format!(
            "/v1/negotiations/{}",
            started["consumerPid"].as_str().unwrap()
        );
        // a provider that is down is tried 4 times, over 3.5 seconds
        let mut ended = Value::Null;
        for _ in 0..1_000 {
            (_, _, ended) = call(&app, get(&uri)).await;
            if ended["state"] == "TERMINATED" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(ended["state"], "TERMINATED", "{ended}");
        assert_eq!(
            ended["termination"],
            json!({"by": "consumer", "reason": [reason]})
        );
        assert!(
            ended["updatedAt"].as_str().unwrap().ends_with('Z'),
            "{ended}"
        );
    }
}

#[tokio::test]
async fn bad_requests_are_problems() {
    let app = app();
    let mut http = start_body("d");
    http["counterPartyAddress"] = json!("http://provider.example/dsp/2025-1");
    let mut no_target = start_body("d");
    no_target["offer"].as_object_mut().unwrap().remove("target");
    let mut extra = start_body("d");
    extra["unknown"] = json!(1);
    let mut differ = start_body("d");
    differ["datasetId"] = json!("other");
    let mut not_a_did = start_body("d");
    not_a_did["counterPartyId"] = json!("provider");
    // the names before 0.13 are unknown members now: no alias
    let mut old_names = start_body("d");
    let fields = old_names.as_object_mut().unwrap();
    let address = fields.remove("counterPartyAddress").unwrap();
    let id = fields.remove("counterPartyId").unwrap();
    fields.insert("providerAddress".to_owned(), address);
    fields.insert("providerId".to_owned(), id);
    let (status, _, problem) = call(&app, start(&old_names)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let detail = problem["detail"].as_str().unwrap();
    assert!(
        detail.contains("unknown field `providerAddress`"),
        "{detail}"
    );
    for body in [http, no_target, extra, differ, not_a_did, json!({})] {
        let (s, ct, p) = call(&app, start(&body)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(ct.as_deref(), Some("application/problem+json"));
        assert_eq!(p["status"], 400);
        assert_ne!(p["detail"].as_str().unwrap(), "");
    }
    let (s, _, _) = call(&app, get("/v1/negotiations?limit=many")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn transfers_need_a_held_agreement() {
    // the full flow, agreement to data, is in tests/end_to_end.rs
    let app = app();
    let request = |body: Value| {
        authed(Request::post("/v1/transfers"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let (s, ct, p) = call(&app, request(json!({"agreementId": "urn:uuid:a"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(ct.as_deref(), Some("application/problem+json"));
    assert!(p["detail"].as_str().unwrap().contains("agreement"), "{p}");
    for body in [json!({}), json!({"agreementId": "a", "unknown": 1})] {
        let (s, _, _) = call(&app, request(body)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }

    let (s, _, page) = call(&app, get("/v1/transfers")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(page, json!({"transfers": []}));
    let (s, _, _) = call(&app, get("/v1/transfers?limit=many")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, p) = call(&app, get("/v1/transfers/unknown")).await;
    assert_eq!(
        (s, p["detail"].as_str()),
        (StatusCode::NOT_FOUND, Some("no such transfer"))
    );
    for step in ["completion", "termination", "suspension", "start"] {
        let req = authed(Request::post(format!("/v1/transfers/unknown/{step}")))
            .body(Body::empty())
            .unwrap();
        let (s, _, _) = call(&app, req).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{step}");
    }
}

#[test]
fn keys_and_configuration() {
    assert!(ApiKey::new("short").is_err());
    let dir = std::env::temp_dir().join(format!("portitor-mgmt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("key");
    std::fs::write(&file, format!("  {KEY}\n")).unwrap();
    assert!(format!("{:?}", ApiKey::read(&file).unwrap()).contains(".."));
    assert!(ApiKey::read(&dir.join("missing")).is_err());
    std::fs::remove_dir_all(&dir).unwrap();

    let vars = portitor_runtime::testing::vars;
    // no key file: the port is still bound, for the health checks
    let c = ManagementConfig::from_vars(DEFAULT_MANAGEMENT_BIND, vars(&[]));
    assert_eq!(c.bind, "127.0.0.1:8081");
    assert_eq!(c.api_key_file, None);
    let c = ManagementConfig::from_vars(
        DEFAULT_MANAGEMENT_BIND,
        vars(&[("PORTITOR_MANAGEMENT_API_KEY_FILE", "/run/key")]),
    );
    assert_eq!(c.bind, "127.0.0.1:8081");
    assert_eq!(c.api_key_file, Some(std::path::PathBuf::from("/run/key")));
    let c = ManagementConfig::from_vars(
        DEFAULT_MANAGEMENT_BIND,
        vars(&[
            ("PORTITOR_MANAGEMENT_API_KEY_FILE", "/run/key"),
            ("PORTITOR_MANAGEMENT_BIND", "0.0.0.0:9000"),
        ]),
    );
    assert_eq!(c.bind, "0.0.0.0:9000");
}

/// `docs/api/management-openapi.json` is the generated description, so the
/// website can publish it. Regenerate with
/// `PORTITOR_UPDATE_OPENAPI=1 cargo test -p portitor-connector --test management_api`.
#[test]
fn published_description_is_current() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/api/management-openapi.json"
    );
    let generated = format!("{}\n", openapi_json());
    if std::env::var_os("PORTITOR_UPDATE_OPENAPI").is_some() {
        std::fs::write(path, &generated).unwrap();
    }
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        committed == generated,
        "docs/api/management-openapi.json is out of date; see this test's doc comment"
    );
    let spec: Value = serde_json::from_str(&generated).unwrap();
    assert!(spec["openapi"].as_str().unwrap().starts_with("3.1"));
    assert_eq!(
        spec["components"]["securitySchemes"]["api_key"]["scheme"],
        "bearer"
    );
    for path in [
        "/v1/negotiations",
        "/v1/negotiations/{consumerPid}",
        "/v1/transfers",
        "/v1/transfers/{consumerPid}",
        "/v1/transfers/{consumerPid}/completion",
        "/v1/transfers/{consumerPid}/termination",
        "/v1/transfers/{consumerPid}/suspension",
        "/v1/transfers/{consumerPid}/start",
    ] {
        assert!(spec["paths"][path].is_object(), "{path}");
    }
}

/// A provider whose source changes from one run to the next: three runs,
/// the last one rejecting an entry. Returns its management router.
fn harvesting_app() -> Router {
    let good = json!({
        "@id": "d1", "@type": "Dataset",
        "hasPolicy": [{"@id": "d1:offer", "@type": "Offer", "permission": [{"action": "use"}]}],
        "distribution": [{"@type": "Distribution", "format": "HttpData-PULL"}]
    });
    let mut broken = good.clone();
    broken["@id"] = json!("d2");
    broken["hasPolicy"] = json!([]);
    let config = Config {
        participant_id: "did:web:provider.example".into(),
        public_url: "https://provider.example".into(),
        datasets_file: None,
        datasets_url: None,
        allowed_sources: None,
        harvest_interval_seconds: 0,
        allow_http: false,
        database: DatabaseSetting::SqliteFile("unused.db".into()),
        data_token_seconds: 3_600,
        credential_types: portitor_dsp::policy::CredentialTypes::default(),
    };
    let store = Arc::new(portitor_connector::store::ConnectorStore::in_memory().unwrap());
    // three starts on one store: three jobs, the newest with a rejection
    let mut connector = None;
    for entries in [vec![], vec![good.clone()], vec![good, broken]] {
        let mut ports = authenticating(common::ports(Arc::new(Provider)), CONSUMER);
        ports.use_database(&store);
        ports.harvest.source = Some(Arc::new(portitor_connector::harvest::FixedSource::new(
            entries,
        )));
        connector = Some(portitor_connector::build(&config, ports).unwrap().1);
    }
    router(connector.unwrap(), ApiKey::new(KEY).unwrap())
}

#[tokio::test]
async fn harvest_jobs_are_listed_newest_first_a_page_at_a_time() {
    let app = harvesting_app();
    let (s, _, page) = call(&app, get("/v1/harvest-jobs")).await;
    assert_eq!(s, StatusCode::OK);
    let jobs = page["jobs"].as_array().unwrap();
    let ids: Vec<u64> = jobs.iter().map(|j| j["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, vec![3, 2, 1]);
    assert_eq!(page.get("next"), None);
    let newest = &jobs[0];
    assert_eq!(newest["trigger"], "start");
    assert_eq!(newest["source"], "fixed");
    assert_eq!(newest["outcome"], "partial");
    assert_eq!(
        newest["counts"],
        json!({"seen": 2, "added": 0, "updated": 0, "unchanged": 1, "withdrawn": 0, "rejected": 1})
    );
    assert!(newest["summary"].as_str().unwrap().contains("1 rejected"));
    assert!(newest["startedAt"].as_str().unwrap().ends_with('Z'));
    assert_eq!(newest["snapshotSha256"].as_str().unwrap().len(), 64);
    assert_eq!(jobs[1]["counts"]["added"], 1);

    let (_, _, first) = call(&app, get("/v1/harvest-jobs?limit=2")).await;
    assert_eq!(first["jobs"].as_array().unwrap().len(), 2);
    assert_eq!(first["next"], 2);
    let (_, _, second) = call(&app, get("/v1/harvest-jobs?limit=2&after=2")).await;
    assert_eq!(second["jobs"][0]["id"], 1);
    assert_eq!(second.get("next"), None);
    let (s, _, _) = call(&app, get("/v1/harvest-jobs?after=x")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

/// The job detail has no pages: a job stores at most the first 1000
/// errors (as its description says), and the counts have the total.
#[tokio::test]
async fn a_harvest_job_shows_at_most_the_first_errors() {
    let config = Config {
        participant_id: "did:web:provider.example".into(),
        public_url: "https://provider.example".into(),
        datasets_file: None,
        datasets_url: None,
        allowed_sources: None,
        harvest_interval_seconds: 0,
        allow_http: false,
        database: DatabaseSetting::SqliteFile("unused.db".into()),
        data_token_seconds: 3_600,
        credential_types: portitor_dsp::policy::CredentialTypes::default(),
    };
    let not_objects = vec![json!(1); 1_001];
    let mut ports = authenticating(common::ports(Arc::new(Provider)), CONSUMER);
    ports.harvest.source = Some(Arc::new(portitor_connector::harvest::FixedSource::new(
        not_objects,
    )));
    let connector = portitor_connector::build(&config, ports).unwrap().1;
    let app = router(connector, ApiKey::new(KEY).unwrap());
    let (s, _, job) = call(&app, get("/v1/harvest-jobs/1")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(job["counts"]["rejected"], 1_001);
    let errors = job["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1_000);
    assert_eq!(errors.len(), portitor_connector::harvest::MAX_STORED_ERRORS);
    assert_eq!(errors[999]["position"], 999);
    assert!(
        job["summary"]
            .as_str()
            .unwrap()
            .contains("only the first 1000 errors are stored"),
        "{job}"
    );
}

#[tokio::test]
async fn a_harvest_job_shows_its_entry_errors() {
    let app = harvesting_app();
    let (s, _, job) = call(&app, get("/v1/harvest-jobs/3")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(job["id"], 3);
    assert_eq!(job["outcome"], "partial");
    assert_eq!(
        job["errors"],
        json!([{"position": 1, "datasetId": "d2", "check": "dsp",
                "message": "dataset \"d2\" has no offer (hasPolicy)"}])
    );
    let (s, content_type, _) = call(&app, get("/v1/harvest-jobs/99")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(content_type.as_deref(), Some("application/problem+json"));
    let (s, _, _) = call(&app, get("/v1/harvest-jobs/abc")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // read only, and behind the key
    for method in ["POST", "PUT", "DELETE"] {
        let req = authed(Request::builder().method(method).uri("/v1/harvest-jobs"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::METHOD_NOT_ALLOWED);
    }
    let req = Request::get("/v1/harvest-jobs")
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(&app, req).await.0, StatusCode::UNAUTHORIZED);
    // in the generated description
    let spec: Value = serde_json::from_str(&openapi_json()).unwrap();
    let detail = spec["components"]["schemas"]["HarvestJobDetail"].to_string();
    assert!(
        detail.contains("errors") && detail.contains("HarvestJobView"),
        "{detail}"
    );
}

/// Every route of the management API, with a body it accepts where it
/// reads one. The provider of these tests acknowledges a negotiation,
/// so `POST /v1/negotiations` with its good body starts one.
fn every_call() -> Vec<Call> {
    let catalog = json!({
        "counterPartyAddress": "https://provider.example/dsp/2025-1",
        "counterPartyId": "did:web:provider.example",
        "protocol": "dataspace-protocol-http:2025-1",
        "additionalScopes": ["org.eclipse.dspace.dcp.vc.type:MembershipCredential:read"]
    });
    let dataset = json!({
        "@id": "urn:uuid:dataset-1",
        "counterPartyAddress": "https://provider.example/dsp/2025-1",
        "counterPartyId": "did:web:provider.example",
        "protocol": "dataspace-protocol-http:2025-1"
    });
    // as from a catalog: the offer has no target, the dataset id is apart
    let mut negotiation = start_body("d");
    negotiation["offer"] =
        json!({"@id": "d:offer", "@type": "Offer", "permission": [{"action": "use"}]});
    negotiation["datasetId"] = json!("d");
    let transfer = json!({"agreementId": "urn:uuid:a", "format": "HttpData-PULL"});
    let with_old_names = |path, body| Call {
        old_names: &OLD_NAMES,
        ..Call::post(path, body)
    };
    vec![
        with_old_names("/v1/catalog/request", catalog),
        with_old_names("/v1/catalog/dataset/request", dataset),
        with_old_names("/v1/negotiations", negotiation),
        Call::without_body("GET", "/v1/negotiations"),
        Call::without_body("GET", "/v1/negotiations/urn:uuid:1"),
        Call::post("/v1/transfers", transfer),
        Call::without_body("GET", "/v1/transfers"),
        Call::without_body("GET", "/v1/transfers/urn:uuid:1"),
        Call::without_body("POST", "/v1/transfers/urn:uuid:1/completion"),
        Call::without_body("POST", "/v1/transfers/urn:uuid:1/termination"),
        Call::without_body("POST", "/v1/transfers/urn:uuid:1/suspension"),
        Call::without_body("POST", "/v1/transfers/urn:uuid:1/start"),
        Call::without_body("GET", "/v1/provided-transfers"),
        Call::without_body("GET", "/v1/provided-transfers/urn:uuid:1"),
        Call::without_body("POST", "/v1/provided-transfers/urn:uuid:1/termination"),
        Call::without_body("POST", "/v1/provided-transfers/urn:uuid:1/suspension"),
        Call::without_body("POST", "/v1/provided-transfers/urn:uuid:1/start"),
        Call::without_body("POST", "/v1/provided-transfers/urn:uuid:1/completion"),
        Call::without_body("GET", "/v1/harvest-jobs"),
        Call::without_body("GET", "/v1/harvest-jobs/1"),
    ]
}

/// The names of 0.12 that 0.13 replaced.
const OLD_NAMES: [(&str, &str); 2] = [
    ("counterPartyAddress", "providerAddress"),
    ("counterPartyId", "providerId"),
];

#[tokio::test]
async fn every_route_answers_401_without_the_key_and_never_403() {
    let answers = without_the_key(&app(), &every_call(), KEY).await;
    assert_eq!(answers.len(), 20 * 6);
    assert_eq!(statuses_other_than(&[401], &answers), "");
}

/// What is not refused today. No member has a longest length of its
/// own (only the request as a whole has one, `PORTITOR_MAX_REQUEST_BYTES`),
/// so a very long dataset id or scope is taken and sent on: 502 here,
/// because the provider of these tests gives no catalog. A
/// `datasetId` that is empty or only spaces is refused.
const WRONG_BODIES_NOT_REFUSED: &str = "\
POST /v1/catalog/request, additionalScopes holds a very long text: 502
POST /v1/catalog/dataset/request, @id is very long: 502
POST /v1/negotiations, datasetId is very long: 201
";

#[tokio::test]
async fn every_route_refuses_a_wrong_body_with_400() {
    let answers = with_a_wrong_body(&app(), &every_call(), KEY).await;
    assert!(answers.len() > 100, "{}", answers.len());
    assert_eq!(
        statuses_other_than(&[400], &answers),
        WRONG_BODIES_NOT_REFUSED
    );
}

/// 502 is the answer of the two catalog calls with their good body: the
/// provider of these tests gives no catalog. The query is not read.
#[tokio::test]
async fn odd_paths_and_queries_are_never_an_error_of_the_server() {
    let answers = with_odd_paths_and_queries(&app(), &every_call(), KEY).await;
    assert_eq!(answers.len(), 20 * 14);
    assert_eq!(
        statuses_other_than(&[200, 201, 400, 404, 502], &answers),
        ""
    );
    let catalog_calls: Vec<_> = answers
        .iter()
        .filter(|answer| answer.status == 502)
        .map(|answer| answer.call.split(',').next().unwrap_or_default())
        .collect();
    for call in catalog_calls {
        assert!(call.starts_with("POST /v1/catalog/"), "{call}");
    }
}

/// A provider for the suspend and start-again tests: records each
/// message it gets and acknowledges it, except that a message whose URL
/// ends with `hold` is never answered (it stays on its way).
#[derive(Default)]
struct RecordingProvider {
    sent: std::sync::Mutex<Vec<(String, Value)>>,
    hold: Option<&'static str>,
}

impl Sender for RecordingProvider {
    fn post<'a>(&'a self, url: &'a str, body: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            self.sent
                .lock()
                .unwrap()
                .push((url.to_owned(), body.clone()));
            if self.hold.is_some_and(|h| url.ends_with(h)) {
                std::future::pending::<()>().await;
            }
            Ok(Value::Null)
        })
    }
}

const TRANSFER: &str = "urn:uuid:ct-1";

/// The management API of a consumer that holds one transfer, `TRANSFER`,
/// in `state`, with a data address, as if the provider had started it.
fn app_with_transfer(
    state: portitor_dsp::transfer::TransferState,
    provider: &Arc<RecordingProvider>,
) -> Router {
    let store = Arc::new(ConnectorStore::in_memory().unwrap());
    app_with_transfer_in(state, provider, &store)
}

/// [`app_with_transfer`], keeping everything in `store`.
fn app_with_transfer_in(
    state: portitor_dsp::transfer::TransferState,
    provider: &Arc<RecordingProvider>,
    store: &Arc<ConnectorStore>,
) -> Router {
    let access = ApiKey::new(KEY).unwrap().into();
    app_with_transfer_and_access(state, provider, store, access)
}

/// [`app_with_transfer_in`], with the ways in of `access`.
fn app_with_transfer_and_access(
    state: portitor_dsp::transfer::TransferState,
    provider: &Arc<RecordingProvider>,
    store: &Arc<ConnectorStore>,
    access: ManagementAccess,
) -> Router {
    use portitor_dsp::transfer::consumer::{ConsumerTransfer, ConsumerTransferStore as _};
    let ports = authenticating(
        portitor_connector::Ports::new(Arc::clone(provider) as Arc<dyn Sender>, store),
        CONSUMER,
    );
    let address = serde_json::from_value(json!({
        "@type": "DataAddress",
        "endpointType": "https://w3id.org/idsa/v4.1/HTTP",
        "endpoint": "https://provider.example/data/urn:uuid:pt-1",
        "endpointProperties": [
            {"@type": "EndpointProperty", "name": "authorization", "value": "token-1"},
            {"@type": "EndpointProperty", "name": "authType", "value": "bearer"}
        ]
    }))
    .unwrap();
    let transfer = ConsumerTransfer {
        consumer_pid: TRANSFER.to_owned(),
        provider_pid: Some("urn:uuid:pt-1".to_owned()),
        state,
        provider_address: "https://provider.example/dsp/2025-1".to_owned(),
        provider_id: "did:web:provider.example".to_owned(),
        agreement_id: "urn:uuid:agreement-1".to_owned(),
        format: "HttpData-PULL".to_owned(),
        data_address: Some(address),
        pending: None,
        version: 0,
        termination: None,
        times: None,
    };
    ports.consumer_transfers.store.insert(&transfer).unwrap();
    let config = Config {
        participant_id: CONSUMER.into(),
        public_url: "https://consumer.example".into(),
        datasets_file: None,
        datasets_url: None,
        allowed_sources: None,
        harvest_interval_seconds: 0,
        allow_http: false,
        database: DatabaseSetting::SqliteFile("unused.db".into()),
        data_token_seconds: 3_600,
        credential_types: portitor_dsp::policy::CredentialTypes::default(),
    };
    let (_, connector) = portitor_connector::build(&config, ports).unwrap();
    router(connector, access)
}

/// `POST /v1/transfers/{TRANSFER}/{step}` with the key.
async fn step(app: &Router, step: &str) -> (StatusCode, Value) {
    let req = authed(Request::post(format!("/v1/transfers/{TRANSFER}/{step}")))
        .body(Body::empty())
        .unwrap();
    let (status, _, body) = call(app, req).await;
    (status, body)
}

/// Polls the transfer until it is in `state`, for up to two seconds.
async fn wait_for_state(app: &Router, state: &str) -> Value {
    for _ in 0..200 {
        let (_, _, transfer) = call(app, get(&format!("/v1/transfers/{TRANSFER}"))).await;
        if transfer["state"] == state {
            return transfer;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("never {state}");
}

/// Suspend, then start again: each step is answered 202 at once, its
/// message goes to the provider, and the state changes once the provider
/// acknowledged it. The data address (with the same token) is kept.
#[tokio::test]
async fn a_transfer_is_suspended_and_started_again() {
    use portitor_dsp::transfer::TransferState;
    let provider = Arc::new(RecordingProvider::default());
    let app = app_with_transfer(TransferState::Started, &provider);

    // only a STARTED transfer can be suspended, only a SUSPENDED one started
    let (s, p) = step(&app, "start").await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{p}");

    let (s, view) = step(&app, "suspension").await;
    assert_eq!(s, StatusCode::ACCEPTED, "{view}");
    assert_eq!(view["consumerPid"], TRANSFER);
    let suspended = wait_for_state(&app, "SUSPENDED").await;
    let token = &suspended["dataAddress"]["endpointProperties"][0]["value"];
    assert_eq!(token, "token-1");
    {
        let sent = provider.sent.lock().unwrap();
        let (url, body) = sent.last().unwrap();
        assert_eq!(
            url,
            "https://provider.example/dsp/2025-1/transfers/urn:uuid:pt-1/suspension"
        );
        assert_eq!(body["@type"], "TransferSuspensionMessage");
        assert_eq!(body["consumerPid"], TRANSFER);
    }

    for wrong in ["suspension", "completion"] {
        let (s, p) = step(&app, wrong).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{wrong}: {p}");
        assert_eq!(p["status"], 400, "{wrong}: {p}");
    }

    let (s, view) = step(&app, "start").await;
    assert_eq!(s, StatusCode::ACCEPTED, "{view}");
    let started = wait_for_state(&app, "STARTED").await;
    assert_eq!(started["dataAddress"], suspended["dataAddress"]);
    let sent = provider.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    let (url, body) = &sent[1];
    assert!(url.ends_with("/transfers/urn:uuid:pt-1/start"), "{url}");
    assert_eq!(body["@type"], "TransferStartMessage");
    // a pull transfer started again by the consumer carries no address
    assert!(body.get("dataAddress").is_none(), "{body}");
}

/// TD-81: a transfer shows when it was stored and last changed, and,
/// once our termination is acknowledged, why it ended, in the read and
/// in the list.
#[tokio::test]
async fn a_transfer_shows_why_and_when_it_ended() {
    use portitor_dsp::transfer::TransferState;
    let provider = Arc::new(RecordingProvider::default());
    let store = Arc::new(ConnectorStore::in_memory().unwrap());
    let app = app_with_transfer_in(TransferState::Started, &provider, &store);
    let (_, _, started) = call(&app, get(&format!("/v1/transfers/{TRANSFER}"))).await;
    assert!(started.get("termination").is_none(), "{started}");
    assert!(started["createdAt"].as_str().unwrap().ends_with('Z'));
    // the row as if it was written long ago (1 second after 1970), so a
    // change of `updatedAt` shows even within the same second
    let changed = store
        .database()
        .execute(
            "UPDATE consumer_transfer SET created_at = 1, updated_at = 1 WHERE consumer_pid = $1",
            &[DbValue::Text(TRANSFER.to_owned())],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let created = "1970-01-01T00:00:01Z";

    let (s, view) = step(&app, "termination").await;
    assert_eq!(s, StatusCode::ACCEPTED, "{view}");
    let ended = wait_for_state(&app, "TERMINATED").await;
    assert_eq!(
        ended["termination"],
        json!({"by": "consumer", "reason": ["terminated by the consumer"]})
    );
    assert_eq!(ended["createdAt"], created, "kept: {ended}");
    let updated = ended["updatedAt"].as_str().unwrap();
    assert!(updated.ends_with('Z') && updated > created, "{ended}");
    let (_, _, page) = call(&app, get("/v1/transfers")).await;
    assert_eq!(page["transfers"][0]["termination"], ended["termination"]);
}

/// The provider suspended the transfer: the consumer may start it again
/// (DSP 2025-1 lets either party do so).
#[tokio::test]
async fn a_transfer_the_provider_suspended_can_be_started_again() {
    use portitor_dsp::transfer::TransferState;
    let provider = Arc::new(RecordingProvider::default());
    let app = app_with_transfer(TransferState::Suspended, &provider);
    let (s, view) = step(&app, "start").await;
    assert_eq!(s, StatusCode::ACCEPTED, "{view}");
    wait_for_state(&app, "STARTED").await;
    let sent = provider.sent.lock().unwrap().clone();
    assert!(sent[0].0.ends_with("/start"), "{sent:?}");
}

/// While our message is on its way, no other step is taken.
#[tokio::test]
async fn no_step_while_a_message_is_on_its_way() {
    use portitor_dsp::transfer::TransferState;
    let provider = Arc::new(RecordingProvider {
        hold: Some("/suspension"),
        ..RecordingProvider::default()
    });
    let app = app_with_transfer(TransferState::Started, &provider);
    let (s, _) = step(&app, "suspension").await;
    assert_eq!(s, StatusCode::ACCEPTED);
    for next in ["suspension", "start", "completion", "termination"] {
        let (s, p) = step(&app, next).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{next}: {p}");
        assert!(
            p["detail"].as_str().unwrap().contains("still on its way"),
            "{next}: {p}"
        );
    }
    // the provider never acknowledged: still STARTED
    let (_, _, transfer) = call(&app, get(&format!("/v1/transfers/{TRANSFER}"))).await;
    assert_eq!(transfer["state"], "STARTED");
}

/// What each route of the connector's management port needs from an
/// access token (ADR 0034, decision 5). A route missing here fails
/// [`every_route_needs_the_scope_of_its_row`].
const SCOPES: &[(&str, Needs)] = &[
    ("GET /health", Needs::Nothing),
    ("GET /api/check/health", Needs::Nothing),
    ("GET /api/check/liveness", Needs::Nothing),
    ("GET /api/check/readiness", Needs::Nothing),
    ("GET /api/check/startup", Needs::Nothing),
    ("GET /v1/openapi.json", Needs::Nothing),
    // they only ask a provider; with additionalScopes they need write
    // (`additional_scopes_need_write`)
    ("POST /v1/catalog/request", Needs::Read),
    ("POST /v1/catalog/dataset/request", Needs::Read),
    ("GET /v1/negotiations", Needs::Read),
    ("POST /v1/negotiations", Needs::Write),
    ("GET /v1/negotiations/{consumerPid}", Needs::Read),
    // the data address in a transfer needs management-api:edrs:read too
    // (`the_data_address_needs_edrs_read`)
    ("GET /v1/transfers", Needs::Read),
    ("POST /v1/transfers", Needs::Write),
    ("GET /v1/transfers/{consumerPid}", Needs::Read),
    ("POST /v1/transfers/{consumerPid}/completion", Needs::Write),
    ("POST /v1/transfers/{consumerPid}/termination", Needs::Write),
    ("POST /v1/transfers/{consumerPid}/suspension", Needs::Write),
    ("POST /v1/transfers/{consumerPid}/start", Needs::Write),
    ("GET /v1/provided-transfers", Needs::Read),
    ("GET /v1/provided-transfers/{providerPid}", Needs::Read),
    (
        "POST /v1/provided-transfers/{providerPid}/termination",
        Needs::Write,
    ),
    (
        "POST /v1/provided-transfers/{providerPid}/suspension",
        Needs::Write,
    ),
    (
        "POST /v1/provided-transfers/{providerPid}/start",
        Needs::Write,
    ),
    (
        "POST /v1/provided-transfers/{providerPid}/completion",
        Needs::Write,
    ),
    ("GET /v1/harvest-jobs", Needs::Read),
    ("GET /v1/harvest-jobs/{id}", Needs::Read),
];

#[tokio::test]
async fn every_route_needs_the_scope_of_its_row() {
    let provider = TestIdentityProvider::new();
    let api = app_with_access(Arc::new(Provider), provider.access(None));
    let port = management_app(Arc::new(HealthChecks::new()), Some(api));
    let documented = frozen::documented_management_routes(&openapi_json()).unwrap();
    let checked = check_scope_table(&port, "management-api", &provider, SCOPES, &documented);
    if let Err(problems) = checked.await {
        panic!("{problems}");
    }
}

/// `additionalScopes` let the provider read more of our credentials, so
/// a catalog or dataset request with them needs management-api:write
/// (ADR 0034, decision 5); without them, read is enough.
#[tokio::test]
async fn additional_scopes_need_write() {
    let provider = TestIdentityProvider::new();
    let key = ApiKey::new(KEY).unwrap();
    let app = app_with_access(Arc::new(Provider), provider.access(Some(key)));
    let reader = provider.token("management-api:read");
    let writer = provider.token("management-api:write");
    let mut catalog = json!({
        "counterPartyAddress": "https://provider.example/dsp/2025-1",
        "counterPartyId": "did:web:provider.example",
        "protocol": "dataspace-protocol-http:2025-1"
    });
    let mut dataset = catalog.clone();
    dataset["@id"] = json!("urn:uuid:dataset-1");
    let ask = |path: &str, token: &str, body: &Value| {
        Request::post(path)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    for (path, body) in [
        ("/v1/catalog/request", &mut catalog),
        ("/v1/catalog/dataset/request", &mut dataset),
    ] {
        // without additionalScopes, read is enough (the provider of these
        // tests gives no catalog: 502)
        let (status, _, problem) = call(&app, ask(path, &reader, body)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{path}: {problem}");
        body["additionalScopes"] = json!([]);
        let (status, _, _) = call(&app, ask(path, &reader, body)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{path}");
        body["additionalScopes"] =
            json!(["org.eclipse.dspace.dcp.vc.type:MembershipCredential:read"]);
        let (status, _, problem) = call(&app, ask(path, &reader, body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {problem}");
        assert!(
            problem["detail"]
                .as_str()
                .unwrap()
                .ends_with("it needs management-api:write"),
            "{problem}"
        );
        let (status, _, problem) = call(&app, ask(path, &writer, body)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{path}: {problem}");
        // the key keeps every right
        let (status, _, problem) = call(&app, ask(path, KEY, body)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{path}: {problem}");
    }
}

/// A transfer's data address is shown only to a token with
/// management-api:edrs:read (ADR 0034, decision 6); the whole API's
/// scope does not give it.
#[tokio::test]
async fn the_data_address_needs_edrs_read() {
    use portitor_dsp::transfer::TransferState;
    let identity_provider = TestIdentityProvider::new();
    let store = Arc::new(ConnectorStore::in_memory().unwrap());
    let app = app_with_transfer_and_access(
        TransferState::Started,
        &Arc::new(RecordingProvider::default()),
        &store,
        identity_provider.access(None),
    );
    for (scope, shown) in [
        ("management-api:read", false),
        ("management-api:admin", false),
        ("management-api:read management-api:edrs:read", true),
    ] {
        let token = identity_provider.token(scope);
        for path in [
            format!("/v1/transfers/{TRANSFER}"),
            "/v1/transfers".to_owned(),
        ] {
            let request = Request::get(&path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap();
            let (status, _, body) = call(&app, request).await;
            assert_eq!(status, StatusCode::OK, "{scope} {path}: {body}");
            let text = body.to_string();
            assert_eq!(
                text.contains("dataAddress"),
                shown,
                "{scope} {path}: {text}"
            );
            assert_eq!(text.contains("token-1"), shown, "{scope} {path}: {text}");
        }
    }
}
