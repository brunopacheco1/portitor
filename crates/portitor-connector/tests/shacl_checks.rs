// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The bundle's rules through HTTP (ADR 0005, ADR 0020): the HealthDCAT-AP
//! release 9 shapes and the DCAT-AP shapes they import, as in the demo
//! bundle (`examples/bundle/healthdcat-ap-r9/`), check the harvested
//! datasets, written with full IRIs; the catalog serves `dct:conformsTo` and the plain DSP
//! `@context`; a small
//! ODRL rule checks DSP messages in both directions.
//!
//! The bundles are built in process with `portitor_dcp::bundle` (digests
//! only): loading a signed bundle is tested in `tests/bundle_source.rs`.
#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use portitor_connector::bundle_harvest::BundleCopy;
use portitor_connector::harvest::{CheckedDataset, DatasetCheck, EntryFailure, FixedSource};
use portitor_connector::http_client::Sender;
use portitor_connector::management::{ApiKey, router as management_router};
use portitor_connector::ports::Retry;
use portitor_connector::shacl::BundleRules;
use portitor_connector::{Config, Connector, Ports};
use portitor_dcp::bundle::{self, FileEntry, Manifest, MediaType, Role, VerifiedBundle};
use portitor_dsp::CONTEXT;
use portitor_dsp::negotiation::NegotiationState;
use portitor_runtime::BoxFuture;
use portitor_runtime::database::DatabaseSetting;
use serde_json::{Value, json};
use tower::ServiceExt as _;

mod common;
use common::{CONSUMER, PROVIDER, authenticating, bearer};

const PUBLIC: &str = "http://publications.europa.eu/resource/authority/access-right/PUBLIC";
const PROFILE: &str = "https://healthdcat-ap.example/release-9";
const KEY: &str = "test-only-0123456789abcdef0123456789abcdef";
const DSP: &str = "/dsp/2025-1";

/// Every permission of an ODRL offer or agreement needs a constraint: a
/// small dataspace ODRL rule. (Permissions are blank nodes without a type
/// in DSP messages, and class targets select only typed nodes, so the
/// rule starts from the typed offer or agreement.)
const ODRL_RULE: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix odrl: <http://www.w3.org/ns/odrl/2/> .
<urn:rules:Policy> a sh:NodeShape ; sh:targetClass odrl:Offer, odrl:Agreement ;
  sh:property [ sh:path odrl:permission ; sh:node <urn:rules:ConstrainedPermission> ;
                sh:message \"Every permission needs a constraint (dataspace ODRL rule).\" ] .
<urn:rules:ConstrainedPermission> a sh:NodeShape ;
  sh:property [ sh:path odrl:constraint ; sh:minCount 1 ] .";

/// A file under `portitor-shacl/tests/data/`.
fn data(file: &str) -> String {
    let path = format!(
        "{}/../portitor-shacl/tests/data/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

/// One file of a test bundle.
struct File {
    path: String,
    media_type: MediaType,
    role: Role,
    text: String,
}

/// The public profile of HealthDCAT-AP release 9 (`public_profile`).
fn health_files() -> Vec<File> {
    let shapes = "../../../../examples/bundle/healthdcat-ap-r9/shapes";
    public_profile(
        &format!("{shapes}/healthdcat-ap-r9"),
        &format!("{shapes}/dcat-ap-3.0.1"),
    )
}

/// A public profile: the HealthDCAT-AP files in `health` and the DCAT-AP
/// files they import, in `dcat_ap` (folders under
/// `portitor-shacl/tests/data/`), as dataset shapes for `PUBLIC`, and a
/// few code-list triples.
fn public_profile(health: &str, dcat_ap: &str) -> Vec<File> {
    let mut files = Vec::new();
    for (path, folder, name) in [
        ("health/shapes.ttl", health, "public-shapes.ttl"),
        (
            "health/recommended.ttl",
            health,
            "public-shapes_recommended.ttl",
        ),
        ("health/range.ttl", health, "range.ttl"),
        (
            "health/vocabularies.ttl",
            health,
            "mdr-vocabularies.shape.ttl",
        ),
        ("dcat-ap/shapes.ttl", dcat_ap, "shapes.ttl"),
        ("dcat-ap/range.ttl", dcat_ap, "range.ttl"),
        ("dcat-ap/recommended.ttl", dcat_ap, "shapes_recommended.ttl"),
    ] {
        files.push(File {
            path: path.to_owned(),
            media_type: MediaType::Turtle,
            role: Role::Datasets {
                access_rights: vec![PUBLIC.to_owned()],
            },
            text: data(&format!("{folder}/{name}")),
        });
    }
    files.push(File {
        path: "codelists.nt".to_owned(),
        media_type: MediaType::NTriples,
        role: Role::Vocabulary {},
        text: data("samples/codelists-sample.nt"),
    });
    files
}

fn messages_file(text: &str) -> File {
    File {
        path: "messages.ttl".to_owned(),
        media_type: MediaType::Turtle,
        role: Role::Messages {},
        text: text.to_owned(),
    }
}

/// A bundle of `files` whose digests are checked, as `check_files` makes it.
fn bundle_of(version: &str, files: Vec<File>) -> VerifiedBundle {
    let mut entries = Vec::new();
    let mut bytes = BTreeMap::new();
    for file in files {
        entries.push(FileEntry {
            path: file.path.clone(),
            sha256: bundle::sha256_hex(file.text.as_bytes()),
            media_type: file.media_type,
            role: file.role,
        });
        bytes.insert(file.path, file.text.into_bytes());
    }
    let manifest = Manifest {
        version: version.to_owned(),
        issued: "2026-11-14T00:00:00Z".to_owned(),
        authority: "did:web:authority.example".to_owned(),
        profile: PROFILE.to_owned(),
        files: entries,
    };
    bundle::check_files(manifest, bytes).unwrap()
}

fn rules(bundle: &VerifiedBundle) -> BundleRules {
    BundleRules::from_bundle(bundle).unwrap()
}

/// Writes every key and `@type` that uses one of `prefixes` as a full IRI.
fn expand(value: &mut Value, prefixes: &serde_json::Map<String, Value>) {
    let full = |text: &str| -> Option<String> {
        let (prefix, rest) = text.split_once(':')?;
        Some(format!("{}{rest}", prefixes.get(prefix)?.as_str()?))
    };
    match value {
        Value::Object(fields) => {
            let old = std::mem::take(fields);
            for (key, mut item) in old {
                if key == "@type"
                    && let Some(name) = item.as_str().and_then(full)
                {
                    item = json!(name);
                }
                expand(&mut item, prefixes);
                fields.insert(full(&key).unwrap_or(key), item);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| expand(item, prefixes)),
        _ => {}
    }
}

/// A valid HealthDCAT-AP public dataset as a datasets file entry: the
/// engine's DSP JSON-LD sample with full IRIs for every term outside the
/// DSP context (the catalog serves the DSP context only), without its
/// `@context`, with `id`, and with its distribution's access service left
/// for the connector to fill.
fn health_entry(id: &str) -> Value {
    let mut entry: Value = serde_json::from_str(&data("samples/public-valid-dsp.jsonld")).unwrap();
    // the sample's own prefixes: the second entry of its @context
    let prefixes = entry["@context"][1].as_object().unwrap().clone();
    let fields = entry.as_object_mut().unwrap();
    fields.remove("@context");
    expand(&mut entry, &prefixes);
    let fields = entry.as_object_mut().unwrap();
    fields.insert("@id".to_owned(), json!(id));
    entry["hasPolicy"][0]["@id"] = json!(format!("{id}:offer"));
    entry["distribution"][0]
        .as_object_mut()
        .unwrap()
        .remove("accessService");
    entry
}

/// A HealthDCAT-AP dataset with two known faults: no health data access
/// body, and an age that is not a number.
fn invalid_entry(id: &str) -> Value {
    let mut entry = health_entry(id);
    entry
        .as_object_mut()
        .unwrap()
        .remove("https://data.health.europa.eu/healthdcat-ap/ns/health/hdab");
    entry["https://data.health.europa.eu/healthdcat-ap/ns/health/minTypicalAge"] =
        json!({"@value": "eighteen", "@type": "xsd:nonNegativeInteger"});
    entry
}

fn without_access_rights(id: &str) -> Value {
    let mut entry = health_entry(id);
    entry.as_object_mut().unwrap().remove("dct:accessRights");
    entry
}

fn config(participant: &str, public_url: &str) -> Config {
    Config {
        participant_id: participant.to_owned(),
        public_url: public_url.to_owned(),
        datasets_file: None,
        datasets_url: None,
        allowed_sources: None,
        harvest_interval_seconds: 0,
        allow_http: false,
        database: DatabaseSetting::SqliteFile("unused.db".into()),
        data_token_seconds: 3_600,
        credential_types: portitor_dsp::policy::CredentialTypes::default(),
    }
}

/// Records every POST and answers like a counter-party that took it.
#[derive(Default)]
struct Recorder(Mutex<Vec<(String, Value)>>);

impl Recorder {
    fn sent(&self) -> Vec<(String, Value)> {
        self.0.lock().unwrap().clone()
    }
}

impl Sender for Recorder {
    fn post<'a>(&'a self, url: &'a str, body: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        self.0.lock().unwrap().push((url.to_owned(), body.clone()));
        Box::pin(async move {
            Ok(json!({
                "@context": [CONTEXT], "@type": "ContractNegotiation",
                "providerPid": "urn:uuid:p", "consumerPid": body["consumerPid"],
                "state": "REQUESTED"
            }))
        })
    }
}

/// The provider's ports: the recorder as network, `entries` as source,
/// the rules of `bundle` if any, quick retries.
fn provider_ports(
    sender: &Arc<Recorder>,
    entries: Vec<Value>,
    bundle: Option<&BundleRules>,
) -> Ports {
    let mut ports = authenticating(
        common::ports(Arc::clone(sender) as Arc<dyn Sender>),
        PROVIDER,
    );
    ports.harvest.source = Some(Arc::new(FixedSource::new(entries)));
    ports.retry = Retry {
        attempts: 1,
        first_delay: Duration::from_millis(1),
    };
    if let Some(rules) = bundle {
        ports.use_bundle_rules(&BundleCopy::new(rules.clone()));
    }
    ports
}

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), 1 << 22).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn dsp_post(uri: &str, body: &Value) -> Request<Body> {
    Request::post(uri)
        .header(header::AUTHORIZATION, bearer(CONSUMER))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn catalog(app: &Router) -> Value {
    let request = json!({"@context": [CONTEXT], "@type": "CatalogRequestMessage"});
    let (status, catalog) = call(app, dsp_post(&format!("{DSP}/catalog/request"), &request)).await;
    assert_eq!(status, StatusCode::OK, "{catalog}");
    catalog
}

fn dataset_ids(catalog: &Value) -> Vec<String> {
    match catalog.get("dataset") {
        Some(Value::Array(datasets)) => datasets
            .iter()
            .map(|d| d["@id"].as_str().unwrap().to_owned())
            .collect(),
        _ => Vec::new(),
    }
}

async fn management_get(app: &Router, uri: &str) -> Value {
    let req = Request::get(uri)
        .header(header::AUTHORIZATION, format!("Bearer {KEY}"))
        .body(Body::empty())
        .unwrap();
    let (status, body) = call(app, req).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test]
async fn valid_datasets_are_served_with_the_profile_and_invalid_ones_are_rejected() {
    let rules = rules(&bundle_of("2026.11.0", health_files()));
    let entries = vec![
        health_entry("urn:example:health-1"),
        invalid_entry("urn:example:health-2"),
        without_access_rights("urn:example:health-3"),
        health_entry("urn:example:health-4"),
    ];
    let sender = Arc::new(Recorder::default());
    let ports = provider_ports(&sender, entries, Some(&rules));
    let config = config(PROVIDER, "https://provider.example");
    let (app, connector) = portitor_connector::build(&config, ports).unwrap();

    // the connector runs; the valid datasets are served
    let catalog = catalog(&app).await;
    assert_eq!(
        dataset_ids(&catalog),
        ["urn:example:health-1", "urn:example:health-4"]
    );
    // the DSP context only: the DSP JSON Schema allows URL strings only
    assert_eq!(catalog["@context"], json!([CONTEXT]));
    let served = &catalog["dataset"][0];
    assert_eq!(
        served["dct:conformsTo"],
        json!({"@id": PROFILE, "@type": "dct:Standard"})
    );
    assert_eq!(
        served["https://data.health.europa.eu/healthdcat-ap/ns/health/healthCategory"]["@id"],
        "https://hdeu-dcat.data.health.europa.eu/resource/authority/healthcategories/HRAD"
    );
    // a dataset request answers with the same @context
    let req = Request::get(format!("{DSP}/catalog/datasets/urn:example:health-1"))
        .header(header::AUTHORIZATION, bearer(CONSUMER))
        .body(Body::empty())
        .unwrap();
    let (status, dataset) = call(&app, req).await;
    assert_eq!(status, StatusCode::OK, "{dataset}");
    assert_eq!(dataset["@context"], catalog["@context"]);
    assert_eq!(
        dataset["dct:conformsTo"],
        json!({"@id": PROFILE, "@type": "dct:Standard"})
    );

    // the rejections, with the SHACL report, in the harvest job
    let management = management_router(connector, ApiKey::new(KEY).unwrap());
    let job = management_get(&management, "/v1/harvest-jobs/1").await;
    assert_eq!(job["outcome"], "partial");
    assert_eq!(job["counts"]["added"], 2);
    assert_eq!(job["counts"]["rejected"], 2);
    let errors = job["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2, "{errors:#?}");
    let invalid = &errors[0];
    assert_eq!(invalid["datasetId"], "urn:example:health-2");
    assert_eq!(invalid["position"], 1);
    assert_eq!(invalid["check"], "shacl");
    let message = invalid["message"].as_str().unwrap();
    assert!(
        message.starts_with(
            "2 SHACL violations in dataset \"urn:example:health-2\" against the shapes for dct:accessRights http://publications.europa.eu/resource/authority/access-right/PUBLIC (bundle 2026.11.0)"
        ),
        "{message}"
    );
    let report = &invalid["report"];
    assert_eq!(report["hasViolations"], true);
    let mut paths: Vec<&str> = report["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|result| result["severity"] == "Violation")
        .map(|result| result["resultPath"].as_str().unwrap())
        .collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        [
            "https://data.health.europa.eu/healthdcat-ap/ns/health/hdab",
            "https://data.health.europa.eu/healthdcat-ap/ns/health/minTypicalAge"
        ]
    );
    let no_access = &errors[1];
    assert_eq!(no_access["datasetId"], "urn:example:health-3");
    assert_eq!(no_access["check"], "shacl");
    assert_eq!(
        no_access["message"],
        "dataset \"urn:example:health-3\" has no dct:accessRights IRI, which chooses the shapes to check it with; bundle 2026.11.0 has shapes for: http://publications.europa.eu/resource/authority/access-right/PUBLIC"
    );
    assert_eq!(no_access.get("report"), None);
}

/// The violations' paths of a refused dataset, sorted.
fn violation_paths(checked: Result<CheckedDataset, EntryFailure>) -> Vec<String> {
    let report = checked.unwrap_err().report.unwrap();
    let mut paths = Vec::new();
    for result in report["results"].as_array().unwrap() {
        if result["severity"] == "Violation" {
            paths.push(result["resultPath"].as_str().unwrap_or("none").to_owned());
        }
    }
    paths.sort_unstable();
    paths
}

/// No component knows the HealthDCAT-AP namespace: an authority may stay
/// on its release 8 bundle (ADR 0040, decision 4). Its members then write
/// the namespace of that release.
#[test]
fn an_authority_may_stay_on_its_release_8_bundle() {
    const RELEASE_9: &str = "https://data.health.europa.eu/healthdcat-ap/ns/health/";
    const RELEASE_8: &str = "http://healthdataportal.eu/ns/health#";
    let files = public_profile("healthdcat-ap-r8", "dcat-ap-3.0.0");
    let bundle = BundleCopy::new(rules(&bundle_of("2026.11.0", files)));

    let entry = health_entry("urn:example:health-1");
    let release_8: Value =
        serde_json::from_str(&entry.to_string().replace(RELEASE_9, RELEASE_8)).unwrap();
    let checked = DatasetCheck::check(&bundle, &release_8).unwrap();
    assert_eq!(checked.conforms_to.as_deref(), Some(PROFILE));

    // a release 9 description lacks the terms release 8 requires
    assert_eq!(
        violation_paths(DatasetCheck::check(&bundle, &entry)),
        [
            format!("{RELEASE_8}hasStructuredData"),
            format!("{RELEASE_8}hdab"),
            format!("{RELEASE_8}healthCategory"),
        ]
    );
}

/// The demo bundle's files, as its `bundle.json` lists them.
fn demo_bundle_files() -> Vec<File> {
    let folder = "../../../../examples/bundle/healthdcat-ap-r9";
    let list: Value = serde_json::from_str(&data(&format!("{folder}/bundle.json"))).unwrap();
    let mut files = Vec::new();
    for file in list["files"].as_array().unwrap() {
        let path = file["path"].as_str().unwrap();
        files.push(File {
            path: path.to_owned(),
            media_type: match path.rsplit_once('.') {
                Some((_, "nt")) => MediaType::NTriples,
                _ => MediaType::Turtle,
            },
            role: serde_json::from_value(file["role"].clone()).unwrap(),
            text: data(&format!("{folder}/{path}")),
        });
    }
    files
}

/// What `bed-occupancy` lacks. A path is there twice when two shapes ask
/// for it: HealthDCAT-AP's and our EHDS shape, or the dataset's and its
/// distribution's (the legislation, so the distribution breaks its shape
/// too).
const BED_OCCUPANCY: [&str; 19] = [
    "http://data.europa.eu/930/custodian",
    "http://data.europa.eu/r5r/applicableLegislation",
    "http://data.europa.eu/r5r/applicableLegislation",
    "http://purl.org/dc/terms/description",
    "http://purl.org/dc/terms/description",
    "http://purl.org/dc/terms/language",
    "http://purl.org/dc/terms/provenance",
    "http://purl.org/dc/terms/publisher",
    "http://purl.org/dc/terms/type",
    "http://www.w3.org/ns/dcat#contactPoint",
    "http://www.w3.org/ns/dcat#distribution",
    "http://www.w3.org/ns/dcat#keyword",
    "http://www.w3.org/ns/prov#wasGeneratedBy",
    "https://data.health.europa.eu/healthdcat-ap/ns/health/hasStructuredData",
    "https://data.health.europa.eu/healthdcat-ap/ns/health/hasStructuredData",
    "https://data.health.europa.eu/healthdcat-ap/ns/health/hdab",
    "https://data.health.europa.eu/healthdcat-ap/ns/health/healthCategory",
    "https://data.health.europa.eu/healthdcat-ap/ns/health/healthCategory",
    "https://data.health.europa.eu/healthdcat-ap/ns/health/healthTheme",
];

/// Every dataset of the demos passes the demo bundle, code lists
/// included, but `bed-occupancy`, which is meant to fail.
#[test]
fn the_demo_datasets_pass_the_demo_bundle() {
    let bundle = BundleCopy::new(rules(&bundle_of("demo", demo_bundle_files())));
    let mut passed = 0;
    for file in [
        "examples/healthdcat-datasets.json",
        "scenarios/data-permits/datasets/biobank.json",
        "scenarios/hdab-intermediary/datasets/biobank.json",
        "scenarios/hdab-intermediary/datasets/hdab.json",
        "scenarios/edc-interop/config/portitor-datasets.json",
    ] {
        let entries: Vec<Value> =
            serde_json::from_str(&data(&format!("../../../../{file}"))).unwrap();
        for entry in entries {
            let checked = DatasetCheck::check(&bundle, &entry);
            if entry["dct:identifier"] == "bed-occupancy" {
                assert_eq!(violation_paths(checked), BED_OCCUPANCY);
                continue;
            }
            assert!(checked.is_ok(), "{file}: {:?}", checked.unwrap_err());
            passed += 1;
        }
    }
    assert_eq!(passed, 8);
}

/// The types of personal data are asked of `NON_PUBLIC` datasets only
/// (ADR 0040, decision 3): the public and restricted demo datasets pass
/// without them.
#[test]
fn a_non_public_dataset_names_its_personal_data() {
    const PERSONAL_DATA: &str = "https://w3id.org/dpv#hasPersonalData";
    let bundle = BundleCopy::new(rules(&bundle_of("demo", demo_bundle_files())));
    let file = data("../../../../examples/healthdcat-datasets.json");
    let entries: Vec<Value> = serde_json::from_str(&file).unwrap();
    let mut extract = entries[1].clone();
    assert_eq!(extract["dct:identifier"], "cancer-registry-extract");
    let removed = extract.as_object_mut().unwrap().remove(PERSONAL_DATA);
    assert!(removed.is_some());
    assert_eq!(
        violation_paths(DatasetCheck::check(&bundle, &extract)),
        [PERSONAL_DATA]
    );
}

#[tokio::test]
async fn without_a_bundle_the_catalog_is_as_before() {
    let entries = vec![
        health_entry("urn:example:health-1"),
        invalid_entry("urn:example:health-2"),
        without_access_rights("urn:example:health-3"),
    ];
    let sender = Arc::new(Recorder::default());
    let ports = provider_ports(&sender, entries, None);
    let app =
        portitor_connector::router(&config(PROVIDER, "https://provider.example"), ports).unwrap();
    let catalog = catalog(&app).await;
    // DSP rules only: all three pass, with the plain context and no profile
    assert_eq!(dataset_ids(&catalog).len(), 3);
    assert_eq!(catalog["@context"], json!([CONTEXT]));
    assert_eq!(catalog["dataset"][0].get("dct:conformsTo"), None);
}

/// A contract request for `dataset` whose offer has `permission`.
fn contract_request(dataset: &str, permission: &Value) -> Value {
    json!({
        "@context": [CONTEXT],
        "@type": "ContractRequestMessage",
        "consumerPid": "urn:uuid:consumer-1",
        "offer": {"@id": format!("{dataset}:offer"), "@type": "Offer", "target": dataset,
                  "permission": [permission]},
        "callbackAddress": "https://consumer.example/dsp/2025-1/callback"
    })
}

fn constrained() -> Value {
    json!({"action": "use", "constraint": [
        {"leftOperand": "dateTime", "operator": "lteq", "rightOperand": "2099-12-31T00:00:00Z"}
    ]})
}

/// A plain DSP dataset with one offer whose permission is `permission`.
fn plain_entry(id: &str, permission: &Value) -> Value {
    json!({
        "@id": id, "@type": "Dataset",
        "hasPolicy": [{"@id": format!("{id}:offer"), "@type": "Offer", "permission": [permission]}],
        "distribution": [{"@type": "Distribution", "format": "HttpData-PULL"}]
    })
}

async fn wait_for_sent(sender: &Recorder, n: usize) {
    for _ in 0..500 {
        if sender.sent().len() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("expected {n} messages, got {:?}", sender.sent());
}

#[tokio::test]
async fn an_inbound_message_that_breaks_the_message_shapes_is_answered_400() {
    let rules = rules(&bundle_of("2026.11.0", vec![messages_file(ODRL_RULE)]));
    let entries = vec![
        plain_entry("urn:example:open", &json!({"action": "use"})),
        plain_entry("urn:example:dated", &constrained()),
    ];
    let sender = Arc::new(Recorder::default());
    let ports = provider_ports(&sender, entries, Some(&rules));
    let app =
        portitor_connector::router(&config(PROVIDER, "https://provider.example"), ports).unwrap();
    // a bundle with message shapes only: datasets are not checked with
    // SHACL, messages are
    let request = contract_request("urn:example:open", &json!({"action": "use"}));
    let (status, error) = call(
        &app,
        dsp_post(&format!("{DSP}/negotiations/request"), &request),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["@type"], "ContractNegotiationError");
    assert_eq!(error["consumerPid"], "urn:uuid:consumer-1");
    let reason = error["reason"][0].as_str().unwrap();
    assert!(
        reason.starts_with("message rejected: SHACL: Every permission needs a constraint (dataspace ODRL rule). (focus node urn:example:open:offer, path http://www.w3.org/ns/odrl/2/permission, value _:"),
        "{reason}"
    );
    // no negotiation was made: nothing is sent, and the next request,
    // which follows the rule, starts the first negotiation
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(sender.sent(), Vec::<(String, Value)>::new());
    let request = contract_request("urn:example:dated", &constrained());
    let (status, ack) = call(
        &app,
        dsp_post(&format!("{DSP}/negotiations/request"), &request),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{ack}");
    // the agreement (with the constraint) passes the guard outbound too
    wait_for_sent(&sender, 1).await;
    assert_eq!(sender.sent()[0].1["@type"], "ContractAgreementMessage");
}

#[tokio::test]
async fn an_outbound_message_that_breaks_the_message_shapes_is_not_sent() {
    let rules = rules(&bundle_of("2026.11.0", vec![messages_file(ODRL_RULE)]));
    let sender = Arc::new(Recorder::default());
    let mut ports = authenticating(
        common::ports(Arc::clone(&sender) as Arc<dyn Sender>),
        CONSUMER,
    );
    ports.retry = Retry {
        attempts: 1,
        first_delay: Duration::from_millis(1),
    };
    ports.use_bundle_rules(&BundleCopy::new(rules.clone()));
    let (_, consumer) =
        portitor_connector::build(&config(CONSUMER, "https://consumer.example"), ports).unwrap();
    let offer = |permission: Value| -> portitor_dsp::Offer {
        serde_json::from_value(json!({
            "@id": "urn:example:open:offer", "@type": "Offer", "target": "urn:example:open",
            "permission": [permission]
        }))
        .unwrap()
    };
    let provider_address = "https://provider.example/dsp/2025-1";
    let refused = consumer
        .negotiations
        .start(provider_address, PROVIDER, offer(json!({"action": "use"})))
        .unwrap();
    let ended = until(
        &consumer,
        &refused.consumer_pid,
        NegotiationState::Terminated,
    )
    .await;
    assert_eq!(ended.state, NegotiationState::Terminated);
    assert!(sender.sent().is_empty(), "{:?}", sender.sent());
    // an offer that follows the rule is sent
    consumer
        .negotiations
        .start(provider_address, PROVIDER, offer(constrained()))
        .unwrap();
    wait_for_sent(&sender, 1).await;
    assert_eq!(sender.sent()[0].1["@type"], "ContractRequestMessage");
}

/// Waits until the consumer's negotiation `pid` is in `state`.
async fn until(
    consumer: &Connector,
    pid: &str,
    state: NegotiationState,
) -> portitor_dsp::negotiation::consumer::ConsumerNegotiation {
    for _ in 0..500 {
        let negotiation = consumer.negotiations.get(pid).unwrap();
        if negotiation.state == state {
            return negotiation;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("still {:?}", consumer.negotiations.get(pid).unwrap());
}

/// A real HTTP server holding the dataset's data; returns its URL.
#[cfg(feature = "data-plane")]
async fn upstream() -> String {
    let app = Router::new().route(
        "/data.csv",
        axum::routing::get(|| async { ([("content-type", "text/csv")], "age,count\n18,3\n") }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/data.csv", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// Requests a transfer under `agreement_id`, waits until it is started,
/// and fetches its data from `provider` (at `provider_url`): the status
/// and the body.
#[cfg(feature = "data-plane")]
async fn transfer_and_fetch(
    consumer: &Connector,
    agreement_id: &str,
    provider: &Router,
    provider_url: &str,
) -> (StatusCode, Vec<u8>) {
    use portitor_dsp::transfer::TransferState;
    let t = consumer
        .transfers
        .request(agreement_id, "HttpData-PULL")
        .unwrap();
    let mut transfer = consumer.transfers.get(&t.consumer_pid).unwrap();
    for _ in 0..500 {
        if transfer.state == TransferState::Started {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
        transfer = consumer.transfers.get(&t.consumer_pid).unwrap();
    }
    assert_eq!(transfer.state, TransferState::Started, "{transfer:?}");
    let address = transfer.data_address.unwrap();
    let endpoint = address.endpoint.as_deref().unwrap();
    let path = endpoint.strip_prefix(provider_url).unwrap().to_owned();
    let token = address.property("authorization").unwrap();
    let req = Request::get(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let res = provider.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let body = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (status, body.to_vec())
}

/// The public profile plus one more rule: every dataset needs
/// a `dct:spatial`, which the sample lacks.
#[cfg(feature = "data-plane")]
fn stricter_files() -> Vec<File> {
    let mut files = health_files();
    files.push(File {
        path: "new-rule.ttl".to_owned(),
        media_type: MediaType::Turtle,
        role: Role::Datasets {
            access_rights: vec![PUBLIC.to_owned()],
        },
        text: "@prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix dcat: <http://www.w3.org/ns/dcat#> .
            <urn:rules:NewRule> a sh:NodeShape ; sh:targetClass dcat:Dataset ;
              sh:property [ sh:path <http://purl.org/dc/terms/spatial> ; sh:minCount 1 ] ."
            .to_owned(),
    });
    files
}

/// ADR 0020, step 8: a provider restarted with a new bundle version checks
/// its stored datasets again. A dataset that fails the new shapes is
/// hidden (out of the catalog), and a transfer under an agreement made
/// before still works, data included.
#[cfg(feature = "data-plane")]
#[tokio::test]
async fn a_new_bundle_version_hides_a_failing_dataset_and_keeps_its_transfers() {
    use common::network::Network;
    use portitor_connector::store::ConnectorStore;

    const PROVIDER_URL: &str = "https://provider.example";
    const CONSUMER_URL: &str = "https://consumer.example";
    let mut entry = health_entry("urn:example:health-1");
    entry["portitor:source"] = json!(upstream().await);
    let network = Arc::new(Network::default());
    let store = Arc::new(ConnectorStore::in_memory().unwrap());
    let provider_config = config(PROVIDER, PROVIDER_URL);
    // the provider with a bundle version; on `store`, so a restart keeps its copy
    let start_provider = |version: &str, files: Vec<File>| {
        let rules = rules(&bundle_of(version, files));
        let mut ports = authenticating(
            common::ports(Arc::clone(&network) as Arc<dyn Sender>),
            PROVIDER,
        );
        ports.use_database(&store);
        ports.harvest.source = Some(Arc::new(FixedSource::new(vec![entry.clone()])));
        ports.use_bundle_rules(&BundleCopy::new(rules.clone()));
        let (app, connector) = portitor_connector::build(&provider_config, ports).unwrap();
        network.join(PROVIDER_URL, app.clone());
        (app, connector)
    };
    let (provider, _) = start_provider("2026.11.0", health_files());
    let consumer_ports = authenticating(
        common::ports(Arc::clone(&network) as Arc<dyn Sender>),
        CONSUMER,
    );
    let (consumer_app, consumer) =
        portitor_connector::build(&config(CONSUMER, CONSUMER_URL), consumer_ports).unwrap();
    network.join(CONSUMER_URL, consumer_app);
    assert_eq!(
        dataset_ids(&catalog(&provider).await),
        ["urn:example:health-1"]
    );

    // an agreement under version 2026.11.0
    let offer: portitor_dsp::Offer = serde_json::from_value(json!({
        "@id": "urn:example:health-1:offer", "@type": "Offer",
        "target": "urn:example:health-1", "permission": [{"action": "use"}]
    }))
    .unwrap();
    let n = consumer
        .negotiations
        .start(&format!("{PROVIDER_URL}{DSP}"), PROVIDER, offer)
        .unwrap();
    let agreement_id = until(&consumer, &n.consumer_pid, NegotiationState::Finalized)
        .await
        .agreement
        .unwrap()
        .id;

    // a restart with 2026.12.0, which the dataset fails
    let (provider, connector) = start_provider("2026.12.0", stricter_files());
    assert_eq!(dataset_ids(&catalog(&provider).await), Vec::<String>::new());
    // the `bundle` job hid it, with the reason
    let jobs = connector.harvest.jobs(None, 10).unwrap();
    let recheck = jobs
        .iter()
        .find(|job| job.record.trigger.name() == "bundle")
        .unwrap();
    let (_, errors) = connector.harvest.job(recheck.id).unwrap().unwrap();
    assert_eq!(
        errors[0].dataset_id.as_deref(),
        Some("urn:example:health-1")
    );
    assert!(
        errors[0].message.contains("(bundle 2026.12.0)"),
        "{}",
        errors[0].message
    );

    // the transfer under the agreement made before still works
    assert_eq!(
        transfer_and_fetch(&consumer, &agreement_id, &provider, PROVIDER_URL).await,
        (StatusCode::OK, b"age,count\n18,3\n".to_vec())
    );
}

/// The bundle copy checks datasets with the version in use: a version
/// without `datasets` shapes adds nothing to the DSP rules and states no
/// `dct:conformsTo`; one with shapes checks them.
#[test]
fn the_bundle_copy_checks_datasets_with_the_version_in_use() {
    let without = BundleCopy::new(rules(&bundle_of(
        "2026.11.0",
        vec![messages_file(ODRL_RULE)],
    )));
    assert_eq!(DatasetCheck::rules_version(&without), "bundle:2026.11.0");
    let checked = DatasetCheck::check(
        &without,
        &plain_entry("urn:example:open", &json!({"action": "use"})),
    )
    .unwrap();
    assert_eq!(checked.dataset.id, "urn:example:open");
    assert_eq!(checked.conforms_to, None);
    assert!(DatasetCheck::check(&without, &json!("not an object")).is_err());

    let with = BundleCopy::new(rules(&bundle_of("2026.12.0", health_files())));
    assert_eq!(DatasetCheck::rules_version(&with), "bundle:2026.12.0");
    assert!(
        DatasetCheck::check(&with, &health_entry("urn:example:good"))
            .unwrap()
            .conforms_to
            .is_some()
    );
    assert!(DatasetCheck::check(&with, &invalid_entry("urn:example:bad")).is_err());
    assert_eq!(with.current().version(), "2026.12.0");
}
