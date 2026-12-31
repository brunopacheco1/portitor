// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Checks the HTTP responses against the official DSP 2025-1 JSON Schemas,
//! the same schemas the DSP TCK registers for its catalog tests.
#![allow(clippy::unwrap_used, missing_docs)]

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use portitor_runtime::database::DatabaseSetting;
use serde_json::{Value, json};
use tower::ServiceExt as _;

mod common;
use common::{CONSUMER, NoSender, PROVIDER, authenticating, from};

const SCHEMAS: &[(&str, &str)] = &[
    (
        "common/context-schema.json",
        include_str!("../../portitor-dsp/tests/schemas/context-schema.json"),
    ),
    (
        "common/protocol-version-schema.json",
        include_str!("../../portitor-dsp/tests/schemas/protocol-version-schema.json"),
    ),
    (
        "catalog/catalog-schema.json",
        include_str!("../../portitor-dsp/tests/schemas/catalog-schema.json"),
    ),
    (
        "catalog/dataset-schema.json",
        include_str!("../../portitor-dsp/tests/schemas/dataset-schema.json"),
    ),
    (
        "catalog/catalog-error-schema.json",
        include_str!("../../portitor-dsp/tests/schemas/catalog-error-schema.json"),
    ),
    (
        "negotiation/contract-schema.json",
        include_str!("../../portitor-dsp/tests/schemas/contract-schema.json"),
    ),
];

/// Serves the bundled schemas by `$id`, so no network access is needed.
struct Local;

impl jsonschema::Retrieve for Local {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let path = uri
            .as_str()
            .strip_prefix("https://w3id.org/dspace/2025/1/")
            .ok_or("unknown schema")?;
        let raw = SCHEMAS
            .iter()
            .find(|(p, _)| *p == path)
            .ok_or("unknown schema")?
            .1;
        Ok(serde_json::from_str(raw)?)
    }
}

fn validator(path: &str) -> jsonschema::Validator {
    let raw = SCHEMAS.iter().find(|(p, _)| *p == path).unwrap().1;
    jsonschema::options()
        .with_retriever(Local)
        .build(&serde_json::from_str(raw).unwrap())
        .unwrap()
}

fn assert_valid(path: &str, body: &Value) {
    let v = validator(path);
    let errors: Vec<String> = v.iter_errors(body).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{path}: {errors:?}\n{body:#}");
}

/// The TCK's datasets file.
const TCK_DATASETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tck/datasets.json");

/// The TCK's datasets, as JSON entries.
fn tck_entries() -> Vec<Value> {
    serde_json::from_slice(&std::fs::read(TCK_DATASETS).unwrap()).unwrap()
}

/// A provider configuration that harvests `datasets_file`.
fn provider_config(datasets_file: Option<&str>) -> portitor_connector::Config {
    portitor_connector::Config {
        participant_id: "did:web:provider.example".into(),
        public_url: "https://provider.example".into(),
        datasets_file: datasets_file.map(Into::into),
        datasets_url: None,
        allowed_sources: None,
        harvest_interval_seconds: 0,
        allow_http: false,
        database: DatabaseSetting::SqliteFile("unused.db".into()),
        data_token_seconds: 3_600,
        credential_types: portitor_dsp::policy::CredentialTypes::default(),
    }
}

fn ports() -> portitor_connector::Ports {
    authenticating(common::ports(std::sync::Arc::new(NoSender)), PROVIDER)
}

fn app() -> axum::Router {
    portitor_connector::router(&provider_config(Some(TCK_DATASETS)), ports()).unwrap()
}

/// [`app`] with object storage and a push bucket: it has the receiving
/// route of push transfers (1.1). Nothing calls the store.
fn app_with_object_storage() -> axum::Router {
    let mut ports = ports();
    ports.object_storage = Some(std::sync::Arc::new(common::fake_s3::client(
        "http://127.0.0.1:9",
    )));
    portitor_connector::router(&provider_config(Some(TCK_DATASETS)), ports).unwrap()
}

async fn call(req: Request<Body>) -> (StatusCode, Value) {
    let res = app().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn post(uri: &str, body: &Value) -> Request<Body> {
    from(Request::post(uri), CONSUMER)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn met_01_01_version_endpoint() {
    let (s, body) = call(
        Request::get("/.well-known/dspace-version")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_valid("common/protocol-version-schema.json", &body);
    assert_eq!(body["protocolVersions"][0]["version"], "2025-1");
    assert_eq!(body["protocolVersions"][0]["auth"]["protocol"], "DCP");
}

#[tokio::test]
async fn the_catalog_needs_an_authenticated_caller() {
    let msg = json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "CatalogRequestMessage"});
    let anonymous = Request::post("/dsp/2025-1/catalog/request")
        .header("content-type", "application/json")
        .body(Body::from(msg.to_string()))
        .unwrap();
    let (s, body) = call(anonymous).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_valid("catalog/catalog-error-schema.json", &body);
    assert!(
        body["reason"].to_string().contains("unauthorized"),
        "{body}"
    );
    let dataset = Request::get("/dsp/2025-1/catalog/datasets/CAT0102");
    let (s, _) = call(dataset.body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

/// The DCP TCK asks for the catalog in expanded JSON-LD.
#[tokio::test]
async fn expanded_catalog_requests_are_understood() {
    let msg = json!({
        "@type": "https://w3id.org/dspace/2025/1/CatalogRequestMessage",
        "https://w3id.org/dspace/2025/1/filter": {}
    });
    let (s, body) = call(post("/dsp/2025-1/catalog/request", &msg)).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_valid("catalog/catalog-schema.json", &body);
}

#[tokio::test]
async fn cat_01_01_catalog_request() {
    let msg = json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "CatalogRequestMessage", "filter": []});
    let (s, body) = call(post("/dsp/2025-1/catalog/request", &msg)).await;
    assert_eq!(s, StatusCode::OK);
    assert_valid("catalog/catalog-schema.json", &body);
    assert!(
        body["dataset"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["@id"] == "CAT0101")
    );
}

#[tokio::test]
async fn cat_01_02_dataset_request() {
    let (s, body) = call(
        from(
            Request::get("/dsp/2025-1/catalog/datasets/CAT0102"),
            CONSUMER,
        )
        .body(Body::empty())
        .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_valid("catalog/dataset-schema.json", &body);
    assert_eq!(body["@id"], "CAT0102");
}

#[tokio::test]
async fn cat_01_03_dataset_not_found() {
    let (s, body) = call(
        from(Request::get("/dsp/2025-1/catalog/datasets/nope"), CONSUMER)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_valid("catalog/catalog-error-schema.json", &body);
}

/// EDC v1.0.0-RC9 sends its `QuerySpec` as the filter even when it wants
/// the whole catalog: `JsonObjectFromQuerySpecTransformer` writes `@type`,
/// `limit`, `offset`, `sortOrder` and an empty `filterExpression` in the
/// EDC namespace, and the DSP context compacts `filter` as a set (an
/// array). Such a request gets the whole catalog; one with a filter
/// expression gets 400; a filter that is one object, not an array, is not
/// the DSP shape and gets 400 too.
#[tokio::test]
async fn edc_query_specs_over_http() {
    const EDC: &str = "https://w3id.org/edc/v0.0.1/ns/";
    let query_spec = |expressions: Value| {
        json!({"@type": format!("{EDC}QuerySpec"), format!("{EDC}limit"): 50,
            format!("{EDC}offset"): 0, format!("{EDC}sortOrder"): "ASC",
            format!("{EDC}filterExpression"): expressions})
    };
    let message = |filter: Value| {
        json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
            "@type": "CatalogRequestMessage", "filter": filter})
    };
    // also with EDC's prefix instead of the full IRIs
    let prefixed = json!({"@type": "edc:QuerySpec", "edc:limit": 50, "edc:offset": 0,
        "edc:sortOrder": "ASC", "edc:filterExpression": []});
    for whole in [json!([query_spec(json!([]))]), json!([prefixed])] {
        let (s, body) = call(post("/dsp/2025-1/catalog/request", &message(whole))).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_valid("catalog/catalog-schema.json", &body);
        assert!(
            body["dataset"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["@id"] == "CAT0101"),
            "the whole catalog"
        );
    }
    let expression = json!([{"@type": format!("{EDC}Criterion"),
        format!("{EDC}operandLeft"): "id", format!("{EDC}operator"): "=",
        format!("{EDC}operandRight"): "CAT0101"}]);
    let (s, body) = call(post(
        "/dsp/2025-1/catalog/request",
        &message(json!([query_spec(expression)])),
    ))
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    assert_valid("catalog/catalog-error-schema.json", &body);
    assert!(
        body.to_string()
            .contains("filter expressions are not supported"),
        "{body}"
    );
    // one object instead of an array: refused as malformed
    let (s, body) = call(post(
        "/dsp/2025-1/catalog/request",
        &message(query_spec(json!([]))),
    ))
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    assert_valid("catalog/catalog-error-schema.json", &body);
}

/// The catalog request EDC v1.0.0-RC9's catalog crawler sends for the
/// datasets from `offset`: `PagingCatalogFetcher` asks for batches of 100
/// (`DspCatalogFetcher`, `BATCH_SIZE`), and
/// `JsonObjectFromQuerySpecTransformer` writes the `QuerySpec`.
fn edc_crawler_request(offset: &Value) -> Value {
    json!({
        "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
        "@type": "CatalogRequestMessage",
        "filter": [{
            "@type": "https://w3id.org/edc/v0.0.1/ns/QuerySpec",
            "https://w3id.org/edc/v0.0.1/ns/limit": 100,
            "https://w3id.org/edc/v0.0.1/ns/offset": offset,
            "https://w3id.org/edc/v0.0.1/ns/sortOrder": "ASC",
            "https://w3id.org/edc/v0.0.1/ns/filterExpression": []
        }]
    })
}

/// 250 datasets every member may see, and 30 no caller sees (their access
/// policy ended in 2020), between them in id order.
fn more_than_two_batches() -> Vec<Value> {
    let template = tck_entries().remove(0);
    let mut entries = Vec::new();
    for number in 0..280 {
        let mut entry = template.clone();
        entry["@id"] = json!(format!("dataset-{number:03}"));
        if (50..80).contains(&number) {
            entry["portitor:accessPolicy"] = json!({"permission": [{"action": "use",
                "constraint": [{"leftOperand": "dateTime", "operator": "lt",
                    "rightOperand": "2020-01-01T00:00:00Z"}]}]});
        }
        entries.push(entry);
    }
    entries
}

/// The answer of `app` to a catalog request with this body.
async fn catalog_answer(app: &axum::Router, message: &Value) -> (StatusCode, Value) {
    let res = app
        .clone()
        .oneshot(post("/dsp/2025-1/catalog/request", message))
        .await
        .unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// EDC's catalog crawler stops, with each dataset once. Without a `Link`
/// header it asks again, from the number of datasets it has, for as long
/// as an answer holds 100 datasets or more (`fetchNextPages`). Until 1.7.1
/// Portitor ignored `offset`, so the crawler never stopped.
#[tokio::test]
async fn edcs_catalog_crawler_stops_with_each_dataset_once() {
    let (app, connector) = harvested(more_than_two_batches());
    assert_eq!(connector.harvest.catalog_size().unwrap(), 280);
    let whole = catalog_ids(&app).await;
    assert_eq!(whole.len(), 250, "the 30 hidden datasets are left out");

    let mut crawled: Vec<String> = Vec::new();
    let mut requests = 0;
    loop {
        requests += 1;
        assert!(requests <= 5, "the crawler does not stop");
        let message = edc_crawler_request(&json!(crawled.len()));
        let (status, body) = catalog_answer(&app, &message).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_valid("catalog/catalog-schema.json", &body);
        let page = body["dataset"].as_array().cloned().unwrap_or_default();
        for dataset in &page {
            crawled.push(dataset["@id"].as_str().unwrap().to_owned());
        }
        if page.len() < 100 {
            break;
        }
    }
    assert_eq!(crawled, whole);
    // `limit` is ignored: the first answer has every dataset
    assert_eq!(requests, 2);
}

/// Past the last dataset the caller may see, the answer is a catalog
/// without a `dataset` entry, whether or not hidden datasets exist: it
/// does not tell that there are any.
#[tokio::test]
async fn an_offset_past_the_end_gets_a_catalog_without_datasets() {
    let entries = more_than_two_batches();
    let mut only_visible = entries.clone();
    only_visible.retain(|entry| entry.get("portitor:accessPolicy").is_none());
    let (with_hidden, _connector) = harvested(entries);
    let (without_hidden, _connector) = harvested(only_visible);
    for offset in [0, 49, 50, 249, 250, 251, 280, i32::MAX] {
        let message = edc_crawler_request(&json!(offset));
        let (status, body) = catalog_answer(&with_hidden, &message).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_valid("catalog/catalog-schema.json", &body);
        assert_eq!(body.get("dataset").is_none(), offset >= 250, "{offset}");
        let same = catalog_answer(&without_hidden, &message).await;
        assert_eq!((status, body), same, "offset {offset}");
    }
}

#[tokio::test]
async fn an_offset_that_is_not_a_whole_number_from_0_gets_a_catalog_error() {
    for offset in [
        json!(-1),
        json!(1.5),
        json!("100"),
        json!(null),
        json!([100]),
    ] {
        let message = edc_crawler_request(&offset);
        let (status, body) = call(post("/dsp/2025-1/catalog/request", &message)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{offset}: {body}");
        assert_valid("catalog/catalog-error-schema.json", &body);
        assert!(body["reason"].to_string().contains("offset"), "{body}");
    }
}

#[tokio::test]
async fn bad_requests_get_catalog_errors() {
    for msg in [
        json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "Catalog"}),
        json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "CatalogRequestMessage", "filter": [{"x": 1}]}),
        json!({"@type": "CatalogRequestMessage"}),
    ] {
        let (s, body) = call(post("/dsp/2025-1/catalog/request", &msg)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{msg}");
        assert_valid("catalog/catalog-error-schema.json", &body);
    }
}

#[test]
fn schema_check_is_not_vacuous() {
    // a catalog without participantId and with a dataset lacking hasPolicy must fail
    let bad = json!({
        "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
        "@id": "c", "@type": "Catalog",
        "dataset": [{"@id": "d", "distribution": [{"format": "f", "accessService": "s"}]}]
    });
    assert!(!validator("catalog/catalog-schema.json").is_valid(&bad));
    let missing_policy = json!({
        "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
        "@id": "c", "@type": "Catalog", "participantId": "p",
        "dataset": [{"@id": "d", "distribution": [{"format": "f", "accessService": "s"}]}]
    });
    assert!(!validator("catalog/catalog-schema.json").is_valid(&missing_policy));
}

#[tokio::test]
async fn ids_are_stable_and_distributions_point_to_the_service() {
    let msg = json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "CatalogRequestMessage"});
    let (_, first) = call(post("/dsp/2025-1/catalog/request", &msg)).await;
    let (_, second) = call(post("/dsp/2025-1/catalog/request", &msg)).await;
    assert_eq!(first["@id"], "https://provider.example/dsp/2025-1/catalog");
    assert_eq!(first["@id"], second["@id"]);
    let service = &first["service"][0]["@id"];
    assert_eq!(service, "https://provider.example/dsp/2025-1");
    for d in first["dataset"].as_array().unwrap() {
        assert_eq!(&d["distribution"][0]["accessService"], service);
    }
}

#[tokio::test]
async fn example_datasets_file_is_valid() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/datasets.json");
    let mut config = provider_config(Some(path));
    config.public_url = "https://provider.example/".into();
    let (app, connector) = portitor_connector::build(&config, ports()).unwrap();
    let jobs = connector.harvest.jobs(None, 10).unwrap();
    assert_eq!(jobs[0].record.counts.rejected, 0, "{jobs:?}");
    let msg = json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "CatalogRequestMessage"});
    let res = app
        .oneshot(post("/dsp/2025-1/catalog/request", &msg))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap();
    assert_valid("catalog/catalog-schema.json", &body);
    assert_eq!(body["dataset"].as_array().unwrap().len(), 3);
    let weather = body["dataset"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["@id"] == "weather-stations")
        .unwrap();
    assert_eq!(weather["dct:title"], "Weather stations");
}

/// The catalog of a provider whose datasets come from `entries`, and its
/// handle.
fn harvested(entries: Vec<Value>) -> (axum::Router, portitor_connector::Connector) {
    let mut ports = ports();
    ports.harvest.source = Some(std::sync::Arc::new(
        portitor_connector::harvest::FixedSource::new(entries),
    ));
    portitor_connector::build(&provider_config(None), ports).unwrap()
}

/// The ids of the datasets in `app`'s catalog.
async fn catalog_ids(app: &axum::Router) -> Vec<String> {
    let msg = json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "CatalogRequestMessage"});
    let res = app
        .clone()
        .oneshot(post("/dsp/2025-1/catalog/request", &msg))
        .await
        .unwrap();
    let body: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap();
    let mut ids = Vec::new();
    // an empty catalog has no `dataset` entry
    let datasets = body["dataset"].as_array().cloned().unwrap_or_default();
    for dataset in &datasets {
        ids.push(dataset["@id"].as_str().unwrap().to_owned());
    }
    ids
}

/// Until 0.6 a broken definition stopped the start; since 0.7 (ADR 0020)
/// that dataset is rejected, with the same message, and the others are
/// served.
#[tokio::test]
async fn a_broken_definition_is_rejected_and_the_others_are_served() {
    let mut entries = tck_entries();
    entries[0]["hasPolicy"] = json!([]);
    let broken = entries[0]["@id"].as_str().unwrap().to_owned();
    let (app, connector) = harvested(entries.clone());
    let ids = catalog_ids(&app).await;
    assert_eq!(ids.len(), entries.len() - 1);
    assert!(!ids.contains(&broken));
    let jobs = connector.harvest.jobs(None, 10).unwrap();
    assert_eq!(jobs[0].record.outcome.name(), "partial");
    let (_, errors) = connector.harvest.job(jobs[0].id).unwrap().unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].position, Some(0));
    assert_eq!(errors[0].dataset_id.as_deref(), Some(broken.as_str()));
    assert!(errors[0].message.contains("no offer"), "{errors:?}");
}

/// A dataset's source is read, taken out of the dataset, and never
/// shown in the catalog; a source that is not an HTTP URL rejects that
/// dataset only.
#[tokio::test]
async fn sources_are_read_but_never_shown() {
    let mut entries = tck_entries();
    entries[0]["portitor:source"] = json!("https://upstream.internal/secret.csv");
    entries[1]["portitor:source"] = json!("file:///etc/passwd");
    let refused = entries[1]["@id"].as_str().unwrap().to_owned();
    let (app, connector) = harvested(entries.clone());
    let msg = json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "CatalogRequestMessage"});
    let res = app
        .clone()
        .oneshot(post("/dsp/2025-1/catalog/request", &msg))
        .await
        .unwrap();
    let shown =
        String::from_utf8(to_bytes(res.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap();
    assert!(!shown.contains("upstream.internal"), "{shown}");
    assert!(!shown.contains("portitor:source"), "{shown}");
    let ids = catalog_ids(&app).await;
    assert_eq!(ids.len(), entries.len() - 1);
    assert!(!ids.contains(&refused));
    let jobs = connector.harvest.jobs(None, 10).unwrap();
    let (_, errors) = connector.harvest.job(jobs[0].id).unwrap().unwrap();
    assert_eq!(errors[0].kind.name(), "dsp");
    assert!(errors[0].message.contains("portitor:source"), "{errors:?}");
}

/// A file in the example folder.
fn example(name: &str) -> String {
    format!("{}/../../examples/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// The datasets file may hold a DSP `Catalog` in JSON-LD instead of an
/// array (ADR 0041). The catalog served is the same with both, and
/// nothing of the document around the datasets reaches it.
#[tokio::test]
async fn a_catalog_document_is_served_like_the_array() {
    let document: Value =
        serde_json::from_slice(&std::fs::read(example("datasets-catalog.json")).unwrap()).unwrap();
    let array: Value =
        serde_json::from_slice(&std::fs::read(example("datasets.json")).unwrap()).unwrap();
    assert_eq!(document["dataset"], array, "the two example files differ");

    let msg = json!({"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "CatalogRequestMessage"});
    let mut served = Vec::new();
    for name in ["datasets.json", "datasets-catalog.json"] {
        let mut config = provider_config(Some(&example(name)));
        // not the participantId of the document
        config.participant_id = "did:web:own.example".into();
        let (app, connector) = portitor_connector::build(&config, ports()).unwrap();
        let job = connector.harvest.jobs(None, 1).unwrap().remove(0).record;
        assert_eq!(job.outcome.name(), "succeeded", "{name}: {job:?}");
        let request = post("/dsp/2025-1/catalog/request", &msg);
        let res = app.oneshot(request).await.unwrap();
        let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_valid("catalog/catalog-schema.json", &body);
        served.push(body);
    }
    assert_eq!(served[0]["dataset"].as_array().unwrap().len(), 3);
    assert_eq!(served[0]["dataset"], served[1]["dataset"]);
    assert_eq!(served[1]["participantId"], "did:web:own.example");
    assert_eq!(served[1].get("dct:title"), None);
    assert_ne!(served[1]["@id"], document["@id"]);
}

/// The example document is a DSP `Catalog` but for `accessService`, which
/// the connector sets: with it, the document passes the DSP 2025-1 schema.
#[test]
fn the_example_catalog_document_follows_the_dsp_schema() {
    let mut document: Value =
        serde_json::from_slice(&std::fs::read(example("datasets-catalog.json")).unwrap()).unwrap();
    for dataset in document["dataset"].as_array_mut().unwrap() {
        for distribution in dataset["distribution"].as_array_mut().unwrap() {
            distribution["accessService"] = json!("urn:example:service");
        }
    }
    assert_valid("catalog/catalog-schema.json", &document);
}

/// A datasets file that cannot be read, or is in neither form, does not
/// stop the start: the run fails and the catalog is empty (first start).
#[tokio::test]
async fn unreadable_or_malformed_files_leave_an_empty_catalog() {
    let dir = std::env::temp_dir().join(format!("portitor-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.json");
    std::fs::write(&bad, r#"{"@id": "x", "@type": "Catalog"}"#).unwrap();
    for file in ["/nonexistent/datasets.json", bad.to_str().unwrap()] {
        let (app, connector) =
            portitor_connector::build(&provider_config(Some(file)), ports()).unwrap();
        assert_eq!(catalog_ids(&app).await, Vec::<String>::new());
        let jobs = connector.harvest.jobs(None, 10).unwrap();
        assert_eq!(jobs[0].record.outcome.name(), "failed");
        assert!(jobs[0].record.summary.contains("datasets file"), "{jobs:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The two connector settings without a default (from 0.13).
const ID: (&str, &str) = ("PORTITOR_PARTICIPANT_ID", "did:web:p.example");
const URL: (&str, &str) = ("PORTITOR_PUBLIC_URL", "https://p.example");

/// The connector's configuration from [`ID`], [`URL`] and then `more`
/// (a name given again in `more` wins).
fn config_with(
    more: &[(&str, &str)],
) -> Result<portitor_connector::Config, portitor_connector::ConfigError> {
    let mut all = vec![ID, URL];
    all.extend_from_slice(more);
    portitor_connector::Config::from_vars(portitor_runtime::testing::vars(&all))
}

/// The id must be a did:web DID and the URL an http(s) URL, as for the
/// identity component and the issuer: a wrong one would only fail later,
/// in front of a partner. A switch is `true` or `false`.
#[test]
fn a_wrong_id_url_or_switch_stops_the_start() {
    for (name, value) in [
        ("PORTITOR_PARTICIPANT_ID", "p.example"),
        ("PORTITOR_PARTICIPANT_ID", "did:key:z6Mk"),
        ("PORTITOR_PUBLIC_URL", "p.example"),
        ("PORTITOR_PUBLIC_URL", "ftp://p.example"),
        ("PORTITOR_PUBLIC_URL", "https://p.example/dsp?x=1"),
        ("PORTITOR_PUBLIC_URL", "https://p.example#x"),
        ("PORTITOR_ALLOW_HTTP", "1"),
        ("PORTITOR_ALLOW_HTTP", "yes"),
    ] {
        let error = config_with(&[(name, value)]).unwrap_err();
        assert!(
            matches!(&error, portitor_connector::ConfigError::Refused(n, _) if *n == name),
            "{name}={value}: {error}"
        );
        assert!(error.to_string().starts_with(name), "{error}");
    }
    for (name, value) in [
        ("PORTITOR_PUBLIC_URL", "http://localhost:8080/base/"),
        ("PORTITOR_PARTICIPANT_ID", "did:web:p.example:connector"),
        ("PORTITOR_ALLOW_HTTP", "False"),
    ] {
        assert!(config_with(&[(name, value)]).is_ok(), "{name}={value}");
    }
}

/// The datasets may come from a URL (ADR 0041, decisions 3 to 5): with the
/// list of allowed sources, never together with the file, and a token file
/// only with the URL. No error shows the URL, whose query may be a secret.
#[test]
fn the_datasets_url_needs_the_list_and_excludes_the_file() {
    const URL: (&str, &str) = (
        "PORTITOR_DATASETS_URL",
        "https://catalogue.example/c?key=secret",
    );
    const LIST: (&str, &str) = ("PORTITOR_DATASETS_ALLOWED_SOURCES", "data.example.com");
    const TOKEN: (&str, &str) = ("PORTITOR_DATASETS_URL_TOKEN_FILE", "/run/token");
    assert_eq!(config_with(&[LIST]).unwrap().datasets_url, None);
    let config = config_with(&[URL, LIST, TOKEN]).unwrap();
    let url = config.datasets_url.unwrap();
    assert_eq!(url.shown(), "https://catalogue.example/c");
    let http = ("PORTITOR_DATASETS_URL", "http://catalogue.example/c");
    assert!(config_with(&[http, LIST, ("PORTITOR_ALLOW_HTTP", "true")]).is_ok());
    for (wrong, named) in [
        (vec![URL], LIST.0),
        (
            vec![URL, LIST, ("PORTITOR_DATASETS_FILE", "/d.json")],
            URL.0,
        ),
        (vec![TOKEN], TOKEN.0),
        (vec![http, LIST], URL.0),
    ] {
        let error = config_with(&wrong).unwrap_err().to_string();
        assert!(error.starts_with(named), "{wrong:?}: {error}");
        assert!(!error.contains("secret"), "{error}");
    }
}

/// The setting reaches the harvest: the catalog is what the URL answered.
#[tokio::test]
async fn the_datasets_are_read_from_the_url() {
    let (config, server) = provider_with_catalogue(&["200 OK"]);
    let (app, connector) = portitor_connector::build(&config, ports()).unwrap();
    server.join().unwrap();
    assert!(!connector.harvest.retry_failed_start(&config).unwrap());
    assert_eq!(
        catalog_ids(&app).await,
        ["air-quality", "member-directory", "weather-stations"]
    );
    let job = connector.harvest.jobs(None, 1).unwrap().remove(0).record;
    let url = config.datasets_url.unwrap();
    assert_eq!(job.source, format!("url:{}", url.shown()));
}

/// A URL that fails at the start is tried again soon, not at the next
/// interval (ADR 0041, decision 7); here there is none. A file is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_datasets_url_that_fails_at_the_start_is_tried_again() {
    let (config, server) = provider_with_catalogue(&["503 Service Unavailable", "200 OK"]);
    let (app, connector) = portitor_connector::build(&config, ports()).unwrap();
    assert_eq!(catalog_ids(&app).await, Vec::<String>::new());
    assert!(connector.harvest.retry_failed_start(&config).unwrap());
    let ended = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while catalog_ids(&app).await.is_empty() {
        assert!(tokio::time::Instant::now() < ended, "no retry");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(catalog_ids(&app).await.len(), 3);
    server.join().unwrap();

    let missing = provider_config(Some("/nonexistent/datasets.json"));
    let (_, connector) = portitor_connector::build(&missing, ports()).unwrap();
    assert!(!connector.harvest.retry_failed_start(&missing).unwrap());
}

/// A provider whose datasets come from a URL, and the catalogue there: it
/// answers one request with each of `statuses` and the example catalog. It
/// runs on a thread of its own, as `build` blocks until the first harvest
/// ran.
fn provider_with_catalogue(
    statuses: &[&str],
) -> (portitor_connector::Config, std::thread::JoinHandle<()>) {
    use std::io::{Read as _, Write as _};
    let body = std::fs::read_to_string(example("datasets-catalog.json")).unwrap();
    let mut answers = Vec::new();
    for status in statuses {
        let length = body.len();
        answers.push(format!(
            "HTTP/1.1 {status}\r\ncontent-length: {length}\r\n\r\n{body}"
        ));
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/catalog", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            assert!(stream.read(&mut request).unwrap() > 0);
            // the connector may close first when the status is enough
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    let mut config = provider_config(None);
    config.allow_http = true;
    config.datasets_url =
        Some(portitor_connector::harvest::DatasetsUrl::new(&url, None, true).unwrap());
    let allowed = vec!["127.0.0.1:9105".to_owned()];
    config.allowed_sources =
        Some(portitor_connector::harvest::AllowedSources::from_items(&allowed).unwrap());
    (config, server)
}

/// The setting reaches the harvest: a dataset with another source is not
/// in the catalog, one without a source is.
#[tokio::test]
async fn a_dataset_with_a_source_that_is_not_allowed_is_not_offered() {
    let mut config = provider_config(Some(&example("datasets.json")));
    let (app, _) = portitor_connector::build(&config, ports()).unwrap();
    assert!(
        catalog_ids(&app)
            .await
            .contains(&"weather-stations".to_owned())
    );
    let allowed = vec!["data.example.com".to_owned()];
    config.allowed_sources =
        Some(portitor_connector::harvest::AllowedSources::from_items(&allowed).unwrap());
    let (app, _) = portitor_connector::build(&config, ports()).unwrap();
    assert_eq!(catalog_ids(&app).await, ["air-quality", "member-directory"]);
}

/// Where the datasets' data may come from (ADR 0041, decision 5): not set
/// means anywhere; a list that names nothing, or an item that is neither
/// a host nor a bucket, stops the start.
#[test]
fn the_allowed_sources_are_hosts_and_buckets() {
    const NAME: &str = "PORTITOR_DATASETS_ALLOWED_SOURCES";
    assert_eq!(config_with(&[]).unwrap().allowed_sources, None);
    let config = config_with(&[(NAME, "data.example.com, files.internal:8443,s3://bucket")]);
    let allowed = config.unwrap().allowed_sources.unwrap();
    assert!(allowed.check("https://data.example.com/a").is_ok());
    assert!(allowed.check("s3://other/a").is_err());
    for wrong in [",", "https://data.example.com", "ok.example,*.example.com"] {
        let error = config_with(&[(NAME, wrong)]).unwrap_err();
        assert!(error.to_string().starts_with(NAME), "{wrong}: {error}");
    }
}

/// The `SQLite` file a configuration names, or `None` for PostgreSQL.
fn sqlite_file(config: &portitor_connector::Config) -> Option<std::path::PathBuf> {
    match &config.database {
        DatabaseSetting::SqliteFile(file) => Some(file.clone()),
        DatabaseSetting::Postgres(_) => None,
    }
}

/// PostgreSQL instead of the `SQLite` file: `PORTITOR_DATABASE_URL`, never
/// together with `PORTITOR_DB_FILE`.
#[test]
fn the_database_is_a_url_or_a_file() {
    let url = (
        "PORTITOR_DATABASE_URL",
        "postgresql://portitor@db.example/portitor",
    );
    let config = config_with(&[url]).unwrap();
    let DatabaseSetting::Postgres(settings) = &config.database else {
        panic!("{:?}", config.database);
    };
    assert_eq!(
        settings.shown(),
        "postgresql://portitor@db.example/portitor"
    );
    let error = config_with(&[url, ("PORTITOR_DB_FILE", "/data/x.db")]).unwrap_err();
    assert!(error.to_string().contains("not both"), "{error}");
    let password = ("PORTITOR_DATABASE_PASSWORD_FILE", "/run/secrets/db");
    let error = config_with(&[password]).unwrap_err();
    assert!(
        error.to_string().contains("without PORTITOR_DATABASE_URL"),
        "{error}"
    );
}

/// The rule of every setting: spaces around a value are dropped, and an
/// empty value means "not set", so the default is used.
#[test]
fn an_empty_setting_is_not_set_and_values_are_trimmed() {
    let read = config_with;
    let defaults = read(&[]).unwrap();
    let trimmed = read(&[
        ("PORTITOR_PARTICIPANT_ID", " did:web:q.example "),
        ("PORTITOR_DB_FILE", " /data/y.db\n"),
        ("PORTITOR_DATA_TOKEN_SECONDS", " 60 "),
        ("PORTITOR_ALLOW_HTTP", " true "),
    ])
    .unwrap();
    assert_eq!(trimmed.participant_id, "did:web:q.example");
    assert_eq!(sqlite_file(&trimmed), Some("/data/y.db".into()));
    assert_eq!(trimmed.data_token_seconds, 60);
    assert!(trimmed.allow_http);
    let empty = read(&[
        ("PORTITOR_DATASETS_FILE", ""),
        ("PORTITOR_DB_FILE", "  "),
        ("PORTITOR_HARVEST_INTERVAL_SECONDS", ""),
        ("PORTITOR_DATA_TOKEN_SECONDS", " "),
        ("PORTITOR_ALLOW_HTTP", ""),
        ("PORTITOR_POLICY_CREDENTIALS", ""),
        // a removed name that is empty is not set either
        ("PORTITOR_DATASETS", ""),
    ])
    .unwrap();
    assert_eq!(empty.datasets_file, None);
    assert_eq!(sqlite_file(&empty), sqlite_file(&defaults));
    assert_eq!(empty.harvest_interval_seconds, 3_600);
    assert_eq!(empty.data_token_seconds, 3_600);
    assert!(!empty.allow_http);
    assert_eq!(empty.credential_types, defaults.credential_types);
}

#[test]
fn config_from_variables() {
    use portitor_runtime::testing::vars;
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/datasets.json");

    let read = config_with;

    // the id and the URL are required: nothing is assumed for them
    for (given, missing) in [
        (vec![], "PORTITOR_PARTICIPANT_ID"),
        (vec![URL], "PORTITOR_PARTICIPANT_ID"),
        (vec![ID], "PORTITOR_PUBLIC_URL"),
        (
            vec![ID, ("PORTITOR_PUBLIC_URL", " ")],
            "PORTITOR_PUBLIC_URL",
        ),
    ] {
        let error = portitor_connector::Config::from_vars(vars(&given)).unwrap_err();
        let expected = format!("{missing}: required");
        assert!(error.to_string().starts_with(&expected), "{error}");
    }

    let defaults = read(&[]).unwrap();
    assert_eq!(defaults.participant_id, "did:web:p.example");
    assert_eq!(defaults.public_url, "https://p.example");
    assert_eq!(defaults.datasets_file, None);
    assert_eq!(defaults.harvest_interval_seconds, 3_600);
    assert!(!defaults.allow_http);
    assert_eq!(sqlite_file(&defaults), Some("portitor.db".into()));

    let set = read(&[
        ("PORTITOR_DATASETS_FILE", file),
        ("PORTITOR_HARVEST_INTERVAL_SECONDS", "0"),
        ("PORTITOR_ALLOW_HTTP", "TRUE"),
        ("PORTITOR_DB_FILE", "/data/x.db"),
    ])
    .unwrap();
    assert_eq!(set.participant_id, "did:web:p.example");
    assert!(set.allow_http);
    assert_eq!(sqlite_file(&set), Some("/data/x.db".into()));
    assert_eq!(set.datasets_file, Some(std::path::PathBuf::from(file)));
    assert_eq!(set.harvest_interval_seconds, 0);

    let removed = read(&[("PORTITOR_DATASETS", "a,b")]).unwrap_err();
    assert!(removed.to_string().contains("PORTITOR_DATASETS_FILE"));
    // renamed in 0.13: the old name stops the start and names the new one
    let renamed = read(&[("PORTITOR_ALLOW_HTTP_CALLBACKS", "true")]).unwrap_err();
    assert_eq!(
        renamed.to_string(),
        "PORTITOR_ALLOW_HTTP_CALLBACKS was renamed in 0.13; set PORTITOR_ALLOW_HTTP instead"
    );

    // above one year: refused, as a schedule that far ahead overflows the
    // clock (and would abort the connector) instead of a config error
    let too_large = ["31536001", "18446744073709551615"];
    for bad in ["hourly", "-1", "1 h"].into_iter().chain(too_large) {
        for name in [
            "PORTITOR_HARVEST_INTERVAL_SECONDS",
            "PORTITOR_DATA_TOKEN_SECONDS",
        ] {
            let invalid = read(&[(name, bad)]).unwrap_err();
            assert!(
                invalid.to_string().contains(name),
                "{name}={bad}: {invalid}"
            );
        }
    }
    let one_year = read(&[
        ("PORTITOR_HARVEST_INTERVAL_SECONDS", "31536000"),
        ("PORTITOR_DATA_TOKEN_SECONDS", "31536000"),
    ])
    .unwrap();
    assert_eq!(
        one_year.harvest_interval_seconds,
        portitor_connector::MAX_SETTING_SECONDS
    );
    assert_eq!(one_year.data_token_seconds, 31_536_000);
    // a token must live at least one second
    assert!(read(&[("PORTITOR_DATA_TOKEN_SECONDS", "0")]).is_err());

    // the file is read by the harvest, not here: a missing file is no
    // configuration error (since 0.7)
    let missing = read(&[("PORTITOR_DATASETS_FILE", "/nonexistent.json")]).unwrap();
    assert!(missing.datasets_file.is_some());
}

/// Every operation in docs/api/openapi.json is routed: the router answers
/// neither 405 nor its own empty 404.
#[tokio::test]
async fn openapi_paths_are_served() {
    let raw = include_str!("../../../docs/api/openapi.json");
    let spec: Value = serde_json::from_str(raw).unwrap();
    let app = app_with_object_storage();
    let mut count = 0;
    for (path, ops) in spec["paths"].as_object().unwrap() {
        let uri = path
            .replace("{id}", "CAT0101")
            .replace("{providerPid}", "urn:uuid:x")
            .replace("{consumerPid}", "urn:uuid:y");
        for method in ops.as_object().unwrap().keys() {
            let req = Request::builder()
                .method(method.to_uppercase().as_str())
                .uri(&uri)
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
            assert_ne!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
            assert!(
                status != StatusCode::NOT_FOUND || !bytes.is_empty(),
                "{method} {path} is not routed"
            );
            count += 1;
        }
    }
    assert_eq!(count, 29);
}
