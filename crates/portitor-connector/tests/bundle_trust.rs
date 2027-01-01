// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The authority changes its bundle key (ADR 0043, decisions 8 to 13):
//! whether the version in use stays trusted, what a connector does when it
//! does not, and what its other processes see.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use portitor_bundle::source::{
    BundleConfig, BundleLocation, BundleSourceError, VersionChoice, source_for,
};
use portitor_bundle::store::{BundleStore as _, CacheFolder, InUse};
use portitor_connector::bundle_harvest::{
    BundleHarvester, Move, RecordedVersion, SharedBundleVersion, Started,
};
use portitor_connector::harvest::{JobOutcome, JobRecord, Trigger};
use portitor_connector::store::{ConnectorStore, MIGRATIONS};
use portitor_dcp::{Jwk, SigningKey, bundle};
use portitor_dsp::negotiation::provider::StoreError;
use portitor_issuer::bundle_build::{KeyOption, Options, build};
use portitor_issuer::bundle_sign::sign;
use portitor_runtime::database::{Database, DatabaseSetting};
use portitor_runtime::directory::WebDirectory;
use portitor_runtime::testing::{TempDir, databases};

const V1: &str = "2026.11.0";
const V1_ISSUED: &str = "2026-11-14T00:00:00Z";
const V2: &str = "2026.12.0";
const V2_ISSUED: &str = "2026-12-01T00:00:00Z";

/// What the authority's host serves; the tests change it while it runs.
struct Served {
    did: String,
    bundles: PathBuf,
    /// The key under `#bundle-key` in the DID document, if any.
    listed_key: Option<Jwk>,
    /// Answers that take the place of a file: `did.json`, or a path under
    /// the bundles.
    answers: BTreeMap<String, StatusCode>,
    /// The paths asked for.
    requested: Vec<String>,
}

type Shared = Arc<Mutex<Served>>;

async fn did_document(State(served): State<Shared>) -> Response {
    let mut served = served.lock().unwrap();
    served.requested.push("did.json".to_owned());
    if let Some(status) = served.answers.get("did.json") {
        return status.into_response();
    }
    let did = &served.did;
    let mut document = serde_json::json!({
        "id": did, "verificationMethod": [], "assertionMethod": []
    });
    if let Some(key) = &served.listed_key {
        let kid = bundle::bundle_kid(did);
        document["verificationMethod"] = serde_json::json!([{
            "id": kid, "type": "JsonWebKey2020", "controller": did, "publicKeyJwk": key
        }]);
        document["assertionMethod"] = serde_json::json!([kid]);
    }
    axum::Json(document).into_response()
}

async fn bundle_file(State(served): State<Shared>, UrlPath(path): UrlPath<String>) -> Response {
    let mut served = served.lock().unwrap();
    served.requested.push(path.clone());
    if let Some(status) = served.answers.get(&path) {
        return status.into_response();
    }
    match std::fs::read(served.bundles.join(&path)) {
        Ok(bytes) => bytes.into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// An authority with version [`V1`], signed with its first key.
struct Authority {
    served: Shared,
    did: String,
    url: String,
    folder: TempDir,
    key: SigningKey,
    task: tokio::task::JoinHandle<()>,
}

impl Authority {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let did = format!("did:web:127.0.0.1%3A{port}");
        let folder = TempDir::new("bundle-trust-authority");
        let key = SigningKey::generate().unwrap();
        let served = Arc::new(Mutex::new(Served {
            did: did.clone(),
            bundles: folder.path().join("bundles"),
            listed_key: Some(key.public_jwk()),
            answers: BTreeMap::new(),
            requested: Vec::new(),
        }));
        let app = Router::new()
            .route("/.well-known/did.json", get(did_document))
            .route("/bundles/{*path}", get(bundle_file))
            .with_state(Arc::clone(&served));
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let authority = Self {
            served,
            did,
            url: format!("http://127.0.0.1:{port}/bundles/"),
            folder,
            key,
            task,
        };
        authority.publish(V1, V1_ISSUED, &authority.key);
        authority
    }

    fn bundles(&self) -> PathBuf {
        self.folder.path().join("bundles")
    }

    /// Builds `version` with `key`, and names it as the newest one.
    fn publish(&self, version: &str, issued: &str, key: &SigningKey) {
        self.publish_content(version, issued, key, "one");
    }

    /// As [`Authority::publish`]; another `content` gives another manifest.
    fn publish_content(&self, version: &str, issued: &str, key: &SigningKey, content: &str) {
        let input = self.folder.path().join("input");
        std::fs::create_dir_all(&input).unwrap();
        let shapes = format!("@prefix sh: <http://www.w3.org/ns/shacl#> .\n# {content}\n");
        std::fs::write(input.join("a.ttl"), shapes).unwrap();
        let description = r#"{"files": [{"path": "a.ttl", "role": {"type": "messages"}}]}"#;
        std::fs::write(input.join("bundle.json"), description).unwrap();
        let options = Options {
            input,
            output: self.bundles(),
            version: version.to_owned(),
            profile: "https://profile.example/1".to_owned(),
            authority: self.did.clone(),
            kid: bundle::bundle_kid(&self.did),
            key: KeyOption::File("unused".into()),
            issued: Some(issued.to_owned()),
            not_latest: true,
        };
        build(&options, key).unwrap();
        self.point_latest_at(version);
    }

    fn point_latest_at(&self, version: &str) {
        let latest = serde_json::json!({"version": version}).to_string();
        std::fs::write(self.bundles().join("latest.json"), latest).unwrap();
    }

    /// The DID document lists `key` from now on.
    fn list(&self, key: Option<&SigningKey>) {
        self.served.lock().unwrap().listed_key = key.map(SigningKey::public_jwk);
    }

    /// `path` is answered with `status` from now on.
    fn answer(&self, path: &str, status: StatusCode) {
        let mut served = self.served.lock().unwrap();
        served.answers.insert(path.to_owned(), status);
    }

    fn answer_as_usual(&self) {
        self.served.lock().unwrap().answers.clear();
    }

    /// The paths asked for since the last call.
    fn requested(&self) -> Vec<String> {
        std::mem::take(&mut self.served.lock().unwrap().requested)
    }

    /// Signs `version` again with `new`, as `bundle sign` does.
    fn sign_again(&self, version: &str, new: &SigningKey) {
        sign(&self.bundles(), version, &self.key.public_jwk(), new).unwrap();
    }

    fn settings(&self, cache: &Path, version: VersionChoice) -> BundleConfig {
        BundleConfig {
            location: BundleLocation::Url(self.url.clone()),
            version,
            authority: self.did.clone(),
            cache_dir: cache.to_owned(),
            refresh_seconds: 0,
            allow_http: true,
        }
    }
}

impl Drop for Authority {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// One container of a connector: its cache folder, on a database that it
/// shares with the others.
struct Container {
    cache: TempDir,
    database: Arc<ConnectorStore>,
}

impl Container {
    fn new(database: &Arc<ConnectorStore>) -> Self {
        Self {
            cache: TempDir::new("bundle-trust-cache"),
            database: Arc::clone(database),
        }
    }

    async fn start_with(
        &self,
        authority: &Authority,
        version: VersionChoice,
    ) -> Result<Started, String> {
        let shared = Arc::clone(&self.database) as Arc<dyn SharedBundleVersion>;
        self.start_on(authority, version, shared).await
    }

    async fn start_on(
        &self,
        authority: &Authority,
        version: VersionChoice,
        shared: Arc<dyn SharedBundleVersion>,
    ) -> Result<Started, String> {
        let settings = authority.settings(self.cache.path(), version);
        let directory = Arc::new(WebDirectory::for_operator_urls(true, 0).unwrap());
        let source = source_for(&settings, directory).unwrap();
        let store = Arc::new(CacheFolder::new(&settings.cache_dir));
        BundleHarvester::start(settings, source, store, shared).await
    }

    async fn start(&self, authority: &Authority) -> Result<Started, String> {
        self.start_with(authority, VersionChoice::Latest).await
    }

    async fn start_fixed(&self, authority: &Authority, version: &str) -> Result<Started, String> {
        let version = VersionChoice::Fixed(version.to_owned());
        self.start_with(authority, version).await
    }

    fn recorded(&self) -> RecordedVersion {
        self.database.bundle_in_use().unwrap().unwrap()
    }

    /// The SHA-256 of the manifest in this container's copy of `version`.
    fn kept_content(&self, authority: &Authority, version: &str) -> String {
        let store = CacheFolder::new(self.cache.path());
        let kept = store.load(version, &authority.did).unwrap();
        kept.manifest_sha256()
    }

    /// The same container after an upgrade from a release before 1.8, or on
    /// a new database: its cache, and a database that records `version`.
    fn on_database_with(self, version: Option<&RecordedVersion>) -> Self {
        let database = sqlite();
        if let Some(version) = version {
            database.move_bundle_to(version, Move::Fixed, NOW).unwrap();
        }
        Self {
            cache: self.cache,
            database,
        }
    }

    /// The key this container's copy of `version` is kept with.
    fn kept_key(&self, authority: &Authority, version: &str) -> Jwk {
        let store = CacheFolder::new(self.cache.path());
        let kept = store.load(version, &authority.did).unwrap();
        kept.key.public_key_jwk
    }
}

fn sqlite() -> Arc<ConnectorStore> {
    Arc::new(ConnectorStore::in_memory().unwrap())
}

/// The databases two containers of one connector can share: one
/// connection of `SQLite`; two of PostgreSQL, when there is a test server.
fn shared_databases() -> Vec<(Arc<ConnectorStore>, Arc<ConnectorStore>)> {
    let first = sqlite();
    let mut pairs = vec![(Arc::clone(&first), first)];
    if let Some(url) = databases::postgres_url() {
        let settings = databases::fresh_postgres_settings(&url);
        let setting = DatabaseSetting::Postgres(Box::new(settings));
        let open = || {
            let database = Database::open(&setting, &MIGRATIONS).unwrap();
            Arc::new(ConnectorStore::new(Arc::new(database)))
        };
        pairs.push((open(), open()));
    }
    pairs
}

async fn check(started: &Started) -> JobRecord {
    started.harvester.check(Trigger::Interval).await.0
}

/// As the database records a key.
#[allow(clippy::unnecessary_wraps)] // compared with an `Option` column
fn thumbprint(key: &SigningKey) -> Option<String> {
    Some(key.public_jwk().thumbprint())
}

/// The planned change: the version in use is signed again, and the
/// connector stays on it without a warning, on every replica and after a
/// restart while the authority is down.
#[tokio::test]
async fn a_version_signed_again_stays_trusted() {
    for (first_database, second_database) in shared_databases() {
        let authority = Authority::start().await;
        let (first, second) = (
            Container::new(&first_database),
            Container::new(&second_database),
        );
        let process = first.start(&authority).await.unwrap();
        let other = second.start(&authority).await.unwrap();
        assert_eq!(first.recorded().key_thumbprint, thumbprint(&authority.key));
        authority.requested();
        // while nothing changes, a check reads the document and latest.json
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Unchanged, "{}", job.summary);
        assert_eq!(authority.requested(), ["did.json", "latest.json"]);

        let new = SigningKey::generate().unwrap();
        authority.sign_again(V1, &new);
        authority.list(Some(&new));
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Unchanged, "{}", job.summary);
        assert!(
            job.summary.contains("current bundle key signed it"),
            "{}",
            job.summary
        );
        let recorded = first.recorded();
        assert_eq!(recorded.key_thumbprint, thumbprint(&new));
        assert!(!recorded.is_not_trusted());
        // this container's copy has the new signature, the other's not yet:
        // both are good
        assert_eq!(first.kept_key(&authority, V1), new.public_jwk());
        assert_eq!(second.kept_key(&authority, V1), authority.key.public_jwk());
        let job = check(&other).await;
        assert_eq!(job.outcome, JobOutcome::Unchanged, "{}", job.summary);
        assert_eq!(second.recorded(), recorded);
        authority.answer("did.json", StatusCode::BAD_GATEWAY);
        authority.answer("latest.json", StatusCode::BAD_GATEWAY);
        for container in [&first, &second] {
            let restarted = container.start(&authority).await.unwrap();
            assert_eq!(restarted.harvester.in_use().version, V1);
            assert!(!restarted.harvester.is_not_trusted());
        }
        assert_eq!(
            first.recorded(),
            recorded,
            "a start from a copy changes nothing"
        );
    }
}

/// The new key did not sign the version in use: its rules stay, every
/// process says that it is not trusted, also after a restart, until a
/// version is taken that the key signed.
#[tokio::test]
async fn a_version_the_new_key_did_not_sign_is_not_trusted() {
    for (first_database, second_database) in shared_databases() {
        let authority = Authority::start().await;
        let (first, second) = (
            Container::new(&first_database),
            Container::new(&second_database),
        );
        let process = first.start(&authority).await.unwrap();
        let other = second.start(&authority).await.unwrap();
        let new = SigningKey::generate().unwrap();
        authority.list(Some(&new));

        for _ in 0..2 {
            let job = check(&process).await;
            assert_eq!(job.outcome, JobOutcome::Failed);
            assert!(
                job.summary.starts_with("not trusted: version 2026.11.0")
                    && job.summary.contains("keeping version 2026.11.0"),
                "{}",
                job.summary
            );
        }
        assert!(process.harvester.is_not_trusted());
        assert_eq!(process.harvester.copy().current().version(), V1);
        let recorded = first.recorded();
        assert_eq!(recorded.refused_by_key, thumbprint(&new));
        assert_eq!(
            recorded.key_thumbprint,
            thumbprint(&authority.key),
            "the key that did verify it"
        );
        // the other process hears it from the database
        assert!(!other.harvester.is_not_trusted());
        assert!(!other.harvester.follow().await, "no other version");
        assert!(other.harvester.is_not_trusted());
        // and a restart does not forget it, with or without the authority
        let restarted = first.start(&authority).await.unwrap();
        assert!(restarted.harvester.is_not_trusted());
        assert_eq!(restarted.job.outcome, JobOutcome::Failed);
        assert!(
            restarted.job.summary.starts_with("not trusted"),
            "{}",
            restarted.job.summary
        );
        authority.answer("did.json", StatusCode::BAD_GATEWAY);
        let restarted = first.start(&authority).await.unwrap();
        assert!(restarted.harvester.is_not_trusted());
        authority.answer_as_usual();

        // a new version with the new key ends it, on both
        authority.publish(V2, V2_ISSUED, &new);
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Succeeded, "{}", job.summary);
        assert!(!process.harvester.is_not_trusted());
        assert_eq!(first.recorded().key_thumbprint, thumbprint(&new));
        assert!(!first.recorded().is_not_trusted());
        assert!(other.harvester.follow().await);
        assert!(!other.harvester.is_not_trusted());
        assert_eq!(other.harvester.in_use().version, V2);
    }
}

/// A mark is taken back when the authority corrects its mistake: it signs
/// the version after all, or lists the old key again.
#[tokio::test]
async fn a_version_can_be_trusted_again() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    let process = container.start(&authority).await.unwrap();
    let new = SigningKey::generate().unwrap();
    for signs_again in [false, true] {
        authority.list(Some(&new));
        check(&process).await;
        assert!(process.harvester.is_not_trusted());
        if signs_again {
            authority.sign_again(V1, &new);
        } else {
            authority.list(Some(&authority.key));
        }
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Unchanged, "{}", job.summary);
        assert!(!process.harvester.is_not_trusted());
        assert!(!container.recorded().is_not_trusted());
    }
}

/// What cannot be read never counts against the version; "not there" does,
/// but only after a change of the key (decisions 9, 10 and 12).
#[tokio::test]
async fn only_a_clear_answer_makes_a_version_not_trusted() {
    let signature = format!("{V1}/manifest.jws");
    let new = SigningKey::generate().unwrap();
    for (key_changes, path, status, not_trusted) in [
        (
            true,
            signature.as_str(),
            StatusCode::INTERNAL_SERVER_ERROR,
            false,
        ),
        (true, signature.as_str(), StatusCode::FORBIDDEN, false),
        (true, signature.as_str(), StatusCode::NOT_FOUND, true),
        (true, signature.as_str(), StatusCode::GONE, true),
        (false, signature.as_str(), StatusCode::NOT_FOUND, false),
        (true, "did.json", StatusCode::NOT_FOUND, false),
        (true, "did.json", StatusCode::BAD_GATEWAY, false),
    ] {
        let case = format!("{key_changes} {path} {status}");
        let authority = Authority::start().await;
        let container = Container::new(&sqlite());
        let process = container.start(&authority).await.unwrap();
        let before = container.recorded();
        if key_changes {
            authority.list(Some(&new));
        }
        authority.answer(path, status);
        let job = check(&process).await;
        assert_eq!(process.harvester.is_not_trusted(), not_trusted, "{case}");
        if not_trusted {
            assert!(job.summary.starts_with("not trusted"), "{}", job.summary);
        } else {
            assert_eq!(container.recorded(), before, "{case}: nothing is changed");
        }
        // the run says that something is wrong, unless nothing is
        let expected = if key_changes {
            JobOutcome::Failed
        } else {
            JobOutcome::Unchanged
        };
        assert_eq!(job.outcome, expected, "{case}: {}", job.summary);
        assert_eq!(process.harvester.in_use().version, V1, "{case}");
    }
}

/// An issuer that cannot read its bundle key leaves it out of its DID
/// document: that is no change of the key.
#[tokio::test]
async fn a_missing_bundle_key_changes_nothing() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    let process = container.start(&authority).await.unwrap();
    let before = container.recorded();
    authority.list(None);
    let job = check(&process).await;
    assert_eq!(job.outcome, JobOutcome::Failed);
    assert!(job.summary.contains("#bundle-key"), "{}", job.summary);
    assert_eq!(container.recorded(), before);
    // also a fixed version starts, from its copy; not without one
    let restarted = container.start_fixed(&authority, V1).await.unwrap();
    assert!(!restarted.harvester.is_not_trusted());
    assert_eq!(restarted.job.outcome, JobOutcome::Failed);
    let without_copy = Container::new(&container.database);
    assert!(without_copy.start_fixed(&authority, V1).await.is_err());
}

/// The no-rollback rule holds for a version that is not trusted too:
/// during a change of the key an old signature could be served again.
#[tokio::test]
async fn a_distrusted_version_does_not_give_way_to_an_older_one() {
    let authority = Authority::start().await;
    authority.publish(V2, V2_ISSUED, &authority.key);
    let container = Container::new(&sqlite());
    let process = container.start(&authority).await.unwrap();
    assert_eq!(process.harvester.in_use().version, V2);
    let new = SigningKey::generate().unwrap();
    authority.sign_again(V1, &new);
    authority.list(Some(&new));
    authority.point_latest_at(V1);
    let job = check(&process).await;
    assert_eq!(job.outcome, JobOutcome::Failed);
    assert!(
        job.summary.starts_with("not trusted")
            && job.summary.contains("never replaced by an older one"),
        "{}",
        job.summary
    );
    assert_eq!(process.harvester.in_use().version, V2);
    let restarted = container.start(&authority).await.unwrap();
    assert_eq!(restarted.harvester.in_use().version, V2);
}

/// A leaked key made a version of the far future, and an older release of
/// the connector took it. It blocks every honest version, until the
/// authority changes its key: also when the authority's host never had it.
#[tokio::test]
async fn a_version_from_the_future_made_with_a_leaked_key_gives_way() {
    const EVIL: &str = "evil";
    for is_still_served in [true, false] {
        let authority = Authority::start().await;
        authority.publish(EVIL, "2999-01-01T00:00:00Z", &authority.key);
        let container = Container::new(&sqlite());
        // as 1.7 would take it with `latest`
        container.start_fixed(&authority, EVIL).await.unwrap();
        authority.publish(V2, V2_ISSUED, &authority.key);
        let process = container.start(&authority).await.unwrap();
        assert_eq!(process.harvester.in_use().version, EVIL, "it blocks");

        if !is_still_served {
            std::fs::remove_dir_all(authority.bundles().join(EVIL)).unwrap();
        }
        let new = SigningKey::generate().unwrap();
        authority.sign_again(V2, &new);
        authority.list(Some(&new));
        // the running process, and one that starts, without a copy
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Succeeded, "{}", job.summary);
        assert_eq!(process.harvester.in_use().version, V2);
        assert!(!process.harvester.is_not_trusted());
        let without_copy = Container::new(&container.database);
        let started = without_copy.start(&authority).await.unwrap();
        assert_eq!(started.harvester.in_use().version, V2);
    }
}

/// The same at a start: what was found about the old version does not make
/// the run fail that takes a good one.
#[tokio::test]
async fn a_start_replaces_a_distrusted_version_from_the_future() {
    let authority = Authority::start().await;
    authority.publish("evil", "2999-01-01T00:00:00Z", &authority.key);
    let container = Container::new(&sqlite());
    container.start_fixed(&authority, "evil").await.unwrap();
    let new = SigningKey::generate().unwrap();
    authority.publish(V2, V2_ISSUED, &new);
    authority.list(Some(&new));
    let started = container.start(&authority).await.unwrap();
    assert_eq!(started.harvester.in_use().version, V2);
    assert_eq!(
        started.job.outcome,
        JobOutcome::Succeeded,
        "{}",
        started.job.summary
    );
    assert!(!started.harvester.is_not_trusted());
}

#[tokio::test]
async fn a_new_version_from_the_future_is_refused() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    let process = container.start(&authority).await.unwrap();
    authority.publish("later", "2999-01-01T00:00:00Z", &authority.key);
    let job = check(&process).await;
    assert_eq!(job.outcome, JobOutcome::Failed);
    assert!(
        job.summary.contains("issued in the future"),
        "{}",
        job.summary
    );
    assert_eq!(process.harvester.in_use().version, V1);
    let restarted = container.start(&authority).await.unwrap();
    assert_eq!(restarted.harvester.in_use().version, V1);
    // without a version in use there is nothing to fall back to
    let error = Container::new(&sqlite())
        .start(&authority)
        .await
        .unwrap_err();
    assert!(error.contains("issued in the future"), "{error}");
}

/// Decision 13: a fixed version that the current key did not sign starts
/// only as the recorded version, from the container's own copy.
#[tokio::test]
async fn a_fixed_version_the_key_did_not_sign_starts_only_from_its_copy() {
    let authority = Authority::start().await;
    authority.publish(V2, V2_ISSUED, &authority.key);
    let container = Container::new(&sqlite());
    container.start_fixed(&authority, V1).await.unwrap();
    let new = SigningKey::generate().unwrap();
    authority.list(Some(&new));

    let restarted = container.start_fixed(&authority, V1).await.unwrap();
    assert!(restarted.harvester.is_not_trusted());
    assert_eq!(restarted.job.outcome, JobOutcome::Failed);
    assert!(
        restarted.job.summary.starts_with("not trusted"),
        "{}",
        restarted.job.summary
    );
    // no copy of its own
    let without_copy = Container::new(&container.database);
    let error = without_copy.start_fixed(&authority, V1).await.unwrap_err();
    assert!(error.contains("signature"), "{error}");
    // another version than the recorded one
    assert!(container.start_fixed(&authority, V2).await.is_err());
    // once the authority has signed it, all is well again
    authority.sign_again(V1, &new);
    let restarted = container.start_fixed(&authority, V1).await.unwrap();
    assert!(!restarted.harvester.is_not_trusted());
    assert_eq!(restarted.job.outcome, JobOutcome::Succeeded);
}

/// A published version never changes: other content under the name of the
/// version in use is refused on every path, also with a good signature,
/// and the copy is not overwritten.
#[tokio::test]
async fn other_content_under_the_same_name_is_refused() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    container.start(&authority).await.unwrap();
    let before = container.recorded();
    std::fs::remove_dir_all(authority.bundles().join(V1)).unwrap();
    authority.publish_content(V1, V1_ISSUED, &authority.key, "two");

    for version in [VersionChoice::Latest, VersionChoice::Fixed(V1.to_owned())] {
        let restarted = container.start_with(&authority, version).await.unwrap();
        assert_eq!(restarted.job.outcome, JobOutcome::Failed);
        assert!(
            restarted.job.summary.contains("another manifest"),
            "{}",
            restarted.job.summary
        );
        assert_eq!(container.recorded(), before);
    }
    // a container without a copy has nothing to go back to
    let without_copy = Container::new(&container.database);
    let error = without_copy.start(&authority).await.unwrap_err();
    assert!(error.contains("another manifest"), "{error}");
    // also when the new key signed the other content
    let new = SigningKey::generate().unwrap();
    authority.sign_again(V1, &new);
    authority.list(Some(&new));
    let restarted = container.start(&authority).await.unwrap();
    assert!(restarted.harvester.is_not_trusted());
    assert!(
        restarted.job.summary.contains("another manifest"),
        "{}",
        restarted.job.summary
    );
}

/// A version recorded before 1.8 has no digest and no key: the container's
/// copy fills them in, or the authority; and a 404 alone says nothing.
#[tokio::test]
async fn a_version_recorded_before_1_8_is_filled_in() {
    let new = SigningKey::generate().unwrap();
    for has_copy in [true, false] {
        let authority = Authority::start().await;
        let container = Container::new(&sqlite());
        if has_copy {
            container.start(&authority).await.unwrap();
        }
        let upgraded = container.on_database_with(Some(&before_1_8()));
        upgraded.start(&authority).await.unwrap();
        let recorded = upgraded.recorded();
        assert_eq!(recorded.key_thumbprint, thumbprint(&authority.key));
        assert!(recorded.manifest_sha256.is_some());
    }
    for (is_there, not_trusted) in [(true, true), (false, false)] {
        let authority = Authority::start().await;
        let container = Container::new(&sqlite());
        container.start(&authority).await.unwrap();
        let upgraded = container.on_database_with(Some(&before_1_8()));
        authority.list(Some(&new));
        if !is_there {
            authority.answer(&format!("{V1}/manifest.jws"), StatusCode::NOT_FOUND);
        }
        let started = upgraded.start(&authority).await.unwrap();
        assert_eq!(started.harvester.is_not_trusted(), not_trusted);
        assert_eq!(started.job.outcome, JobOutcome::Failed);
    }
}

/// [`V1`] as a release before 1.8 recorded it.
fn before_1_8() -> RecordedVersion {
    RecordedVersion::unverified(InUse {
        version: V1.to_owned(),
        issued: V1_ISSUED.to_owned(),
    })
}

/// 2026-12-06T12:00:00Z.
const NOW: u64 = 1_796_558_400;

/// A container that was down while the others left a version made with a
/// leaked key still has its copy. The copy must not bring it back, also
/// when the authority's host (or who controls it) names it again.
#[tokio::test]
async fn an_old_copy_with_a_leaked_key_does_not_come_back() {
    let authority = Authority::start().await;
    authority.publish("evil", "2026-12-31T00:00:00Z", &authority.key);
    let database = sqlite();
    let was_down = Container::new(&database);
    was_down.start(&authority).await.unwrap();
    // another container moves on to an honest version, issued later
    let new = SigningKey::generate().unwrap();
    authority.publish("honest", "2026-12-31T00:00:00Z", &new);
    authority.list(Some(&new));
    let other = Container::new(&database);
    let process = other.start(&authority).await.unwrap();
    assert_eq!(process.harvester.in_use().version, "honest");

    authority.point_latest_at("evil");
    std::fs::remove_dir_all(authority.bundles().join("evil")).unwrap();
    let started = was_down.start(&authority).await.unwrap();
    assert_eq!(started.harvester.in_use().version, "honest");
    assert!(
        started
            .job
            .summary
            .contains("not signed with the authority's current bundle key"),
        "{}",
        started.job.summary
    );
    assert_eq!(other.recorded().version(), "honest");

    // nor while the DID document cannot be read: that container has no copy
    // of the honest version then, so it does not start, and the record stays
    let was_down = Container::new(&sqlite());
    authority.list(Some(&authority.key));
    authority.publish("evil", "2026-12-31T00:00:00Z", &authority.key);
    was_down.start(&authority).await.unwrap();
    let was_down = was_down.on_database_with(Some(&other.recorded()));
    std::fs::remove_dir_all(authority.bundles().join("evil")).unwrap();
    authority.list(Some(&new));
    authority.answer("did.json", StatusCode::BAD_GATEWAY);
    let error = was_down.start(&authority).await.unwrap_err();
    assert!(error.contains("DID document"), "{error}");
    assert_eq!(was_down.recorded(), other.recorded());
}

/// A new database with an old cache: the copy's version is used, as it was
/// before, and the same start finds out that the authority's key did not
/// sign it, also when the authority's host never had it. What cannot be
/// read gives no mark here either.
#[tokio::test]
async fn a_new_database_does_not_hide_a_copy_with_a_leaked_key() {
    for (status, not_trusted) in [
        (StatusCode::NOT_FOUND, true),
        (StatusCode::BAD_GATEWAY, false),
    ] {
        let authority = Authority::start().await;
        authority.publish("evil", "2999-01-01T00:00:00Z", &authority.key);
        let container = Container::new(&sqlite());
        container.start_fixed(&authority, "evil").await.unwrap();
        for file in ["manifest.json", "manifest.jws", "a.ttl"] {
            authority.answer(&format!("evil/{file}"), status);
        }
        let new = SigningKey::generate().unwrap();
        authority.publish(V2, V2_ISSUED, &new);
        authority.list(Some(&new));
        let container = container.on_database_with(None);
        let process = container.start(&authority).await.unwrap();
        assert_eq!(
            container.recorded().key_thumbprint,
            thumbprint(&authority.key)
        );
        assert_eq!(process.job.outcome, JobOutcome::Failed);
        assert_eq!(process.harvester.is_not_trusted(), not_trusted);
        authority.answer_as_usual();
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Succeeded, "{}", job.summary);
        assert_eq!(process.harvester.in_use().version, V2);
    }
}

/// The same when the newest version is the copy's own: nothing else makes
/// the start fail.
#[tokio::test]
async fn a_new_database_checks_the_key_of_the_copy_at_the_start() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    container.start(&authority).await.unwrap();
    authority.answer(&format!("{V1}/manifest.json"), StatusCode::NOT_FOUND);
    // the key is the same: all is well
    let container = container.on_database_with(None);
    let started = container.start(&authority).await.unwrap();
    assert_eq!(started.job.outcome, JobOutcome::Succeeded);
    // another key, which did not sign it
    let new = SigningKey::generate().unwrap();
    authority.list(Some(&new));
    let container = container.on_database_with(None);
    let started = container.start(&authority).await.unwrap();
    assert!(started.harvester.is_not_trusted());
    assert!(
        started.job.summary.starts_with("not trusted"),
        "{}",
        started.job.summary
    );
}

/// Before 1.8 a start could record another date for the same version name.
/// The date of the manifest that the authority's key signed counts.
#[tokio::test]
async fn a_false_date_recorded_before_1_8_is_corrected() {
    let false_date = RecordedVersion::unverified(InUse {
        version: V1.to_owned(),
        issued: "2999-01-01T00:00:00Z".to_owned(),
    });
    for has_copy in [true, false] {
        let authority = Authority::start().await;
        let container = Container::new(&sqlite());
        if has_copy {
            container.start(&authority).await.unwrap();
        }
        let container = container.on_database_with(Some(&false_date));
        let process = container.start(&authority).await.unwrap();
        assert_eq!(container.recorded().in_use.issued, V1_ISSUED);
        authority.publish(V2, V2_ISSUED, &authority.key);
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Succeeded, "{}", job.summary);
    }
}

/// A process that started from a copy with other content, before the
/// content was recorded, moves to the recorded content.
#[tokio::test]
async fn a_process_with_other_content_moves_to_the_recorded_content() {
    let authority = Authority::start().await;
    let first = Container::new(&sqlite());
    first.start(&authority).await.unwrap();
    std::fs::remove_dir_all(authority.bundles().join(V1)).unwrap();
    authority.publish_content(V1, V1_ISSUED, &authority.key, "two");
    // the first container cannot ask the authority, and has the old copy
    let first = first.on_database_with(Some(&before_1_8()));
    authority.answer("did.json", StatusCode::BAD_GATEWAY);
    let process = first.start(&authority).await.unwrap();
    assert_eq!(first.recorded().manifest_sha256, None);
    authority.answer_as_usual();
    let second = Container::new(&first.database);
    second.start(&authority).await.unwrap();
    let recorded = second.recorded().manifest_sha256.unwrap();
    assert_ne!(first.kept_content(&authority, V1), recorded);

    assert!(process.harvester.follow().await);
    assert_eq!(first.kept_content(&authority, V1), recorded);
    assert!(!process.harvester.follow().await, "moved once");
}

/// A process never follows to other content than the recorded one, neither
/// downloaded nor from its cache, and says nothing about trust before it
/// has moved.
#[tokio::test]
async fn follow_refuses_other_content() {
    let authority = Authority::start().await;
    let (first, second) = {
        let database = sqlite();
        (Container::new(&database), Container::new(&database))
    };
    let process = first.start(&authority).await.unwrap();
    let behind = second.start(&authority).await.unwrap();
    // the version in use is given up, and a good one is taken by the first
    let new = SigningKey::generate().unwrap();
    authority.list(Some(&new));
    check(&process).await;
    behind.harvester.follow().await;
    assert!(behind.harvester.is_not_trusted());
    authority.publish(V2, V2_ISSUED, &new);
    assert_eq!(check(&process).await.outcome, JobOutcome::Succeeded);
    // then the host serves other content under its name
    std::fs::remove_dir_all(authority.bundles().join(V2)).unwrap();
    authority.publish_content(V2, V2_ISSUED, &new, "two");
    assert!(!behind.harvester.follow().await);
    assert_eq!(behind.harvester.in_use().version, V1);
    assert!(
        behind.harvester.is_not_trusted(),
        "its own rules are still the given up ones"
    );
    // other content already in its cache
    let elsewhere = Container::new(&sqlite());
    elsewhere.start(&authority).await.unwrap();
    let copy = elsewhere.cache.path().join(V2);
    let target = second.cache.path().join(V2);
    std::fs::create_dir_all(&target).unwrap();
    for file in std::fs::read_dir(copy).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), target.join(file.file_name())).unwrap();
    }
    assert!(!behind.harvester.follow().await);
    assert_eq!(behind.harvester.in_use().version, V1);
}

/// The start says when it could not check the key; the version stays.
#[tokio::test]
async fn a_start_without_the_did_document_says_so() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    container.start(&authority).await.unwrap();
    let before = container.recorded();
    authority.answer("did.json", StatusCode::BAD_GATEWAY);
    for version in [VersionChoice::Latest, VersionChoice::Fixed(V1.to_owned())] {
        let started = container.start_with(&authority, version).await.unwrap();
        assert_eq!(started.job.outcome, JobOutcome::Failed);
        assert!(
            started
                .job
                .summary
                .starts_with("bundle not available: DID document"),
            "{}",
            started.job.summary
        );
        assert_eq!(started.harvester.in_use().version, V1);
        assert!(!started.harvester.is_not_trusted());
        assert_eq!(container.recorded(), before);
    }
}

/// A page of the host in place of the signature, or a signature cut off
/// while it was copied, says nothing about the key.
#[tokio::test]
async fn a_page_in_place_of_the_signature_changes_nothing() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    let process = container.start(&authority).await.unwrap();
    let before = container.recorded();
    let new = SigningKey::generate().unwrap();
    authority.list(Some(&new));
    let file = authority.bundles().join(V1).join("manifest.jws");
    let signature = std::fs::read(&file).unwrap();
    for served in [
        b"<html>log in</html>".as_slice(),
        &signature[..signature.len() - 2],
    ] {
        std::fs::write(&file, served).unwrap();
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Failed);
        assert!(
            job.summary.contains("no bundle signature"),
            "{}",
            job.summary
        );
        assert_eq!(container.recorded(), before);
    }
}

/// Decision 13 is about the key only: a fixed version that fails another
/// check stops the start, also with a copy.
#[tokio::test]
async fn a_changed_download_of_a_fixed_version_stops_the_start() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    container.start_fixed(&authority, V1).await.unwrap();
    std::fs::write(authority.bundles().join(V1).join("a.ttl"), "changed").unwrap();
    let error = container.start_fixed(&authority, V1).await.unwrap_err();
    assert!(error.contains("a.ttl"), "{error}");
}

/// Decision 11 is for a new version: one from the future that is in use
/// already stays usable.
#[tokio::test]
async fn a_recorded_version_from_the_future_stays() {
    let authority = Authority::start().await;
    authority.publish("later", "2999-01-01T00:00:00Z", &authority.key);
    let container = Container::new(&sqlite());
    container.start_fixed(&authority, "later").await.unwrap();
    let started = container.start(&authority).await.unwrap();
    assert_eq!(started.harvester.in_use().version, "later");
    assert_eq!(started.job.outcome, JobOutcome::Succeeded);
}

/// What could not be found out about the old version does not matter once
/// a start has taken a good one.
#[tokio::test]
async fn a_start_that_takes_a_new_version_succeeds() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    container.start(&authority).await.unwrap();
    let new = SigningKey::generate().unwrap();
    authority.list(Some(&new));
    authority.publish(V2, V2_ISSUED, &new);
    let signature = format!("{V1}/manifest.jws");
    authority.answer(&signature, StatusCode::INTERNAL_SERVER_ERROR);
    let started = container.start(&authority).await.unwrap();
    assert_eq!(started.harvester.in_use().version, V2);
    assert_eq!(started.job.outcome, JobOutcome::Succeeded);
}

/// A version recorded before 1.8, in a container without a copy: only a
/// signature that was read and does not verify counts against it.
#[tokio::test]
async fn an_unknown_version_is_fetched_to_find_out() {
    let new = SigningKey::generate().unwrap();
    for (status, not_trusted) in [
        (None, true),
        (Some(StatusCode::NOT_FOUND), false),
        (Some(StatusCode::INTERNAL_SERVER_ERROR), false),
    ] {
        let authority = Authority::start().await;
        authority.list(Some(&new));
        if let Some(status) = status {
            authority.answer(&format!("{V1}/manifest.jws"), status);
        }
        let container = Container::new(&sqlite()).on_database_with(Some(&before_1_8()));
        assert!(container.start(&authority).await.is_err(), "no copy");
        assert_eq!(container.recorded().is_not_trusted(), not_trusted);
    }
}

/// Another process writes what it found just before this one does.
struct Overtaken {
    database: Arc<ConnectorStore>,
    other: RecordedVersion,
}

impl SharedBundleVersion for Overtaken {
    fn bundle_in_use(&self) -> Result<Option<RecordedVersion>, StoreError> {
        self.database.bundle_in_use()
    }

    fn move_bundle_to(
        &self,
        to: &RecordedVersion,
        why: Move,
        now: u64,
    ) -> Result<RecordedVersion, StoreError> {
        self.database.move_bundle_to(to, why, now)
    }

    fn update_bundle_in_use(
        &self,
        seen: &RecordedVersion,
        new: &RecordedVersion,
    ) -> Result<bool, StoreError> {
        assert!(self.database.update_bundle_in_use(seen, &self.other)?);
        self.database.update_bundle_in_use(seen, new)
    }
}

/// Two processes find out different things at once: the first one written
/// counts for both.
#[tokio::test]
async fn what_another_process_wrote_first_counts() {
    let authority = Authority::start().await;
    let container = Container::new(&sqlite());
    container.start(&authority).await.unwrap();
    let new = SigningKey::generate().unwrap();
    authority.list(Some(&new));
    let other = RecordedVersion {
        key_thumbprint: thumbprint(&new),
        ..container.recorded()
    };
    let shared = Arc::new(Overtaken {
        database: Arc::clone(&container.database),
        other: other.clone(),
    });
    let started = container
        .start_on(&authority, VersionChoice::Latest, shared)
        .await
        .unwrap();
    assert!(!started.harvester.is_not_trusted());
    assert_eq!(container.recorded(), other);
}

/// The source that is a folder: a file that is not there is told apart
/// from a folder that is not there, such as a volume that is not mounted.
#[tokio::test]
async fn a_missing_bundles_folder_is_not_a_missing_version() {
    let authority = Authority::start().await;
    let cache = TempDir::new("bundle-trust-folder");
    let mut settings = authority.settings(cache.path(), VersionChoice::Latest);
    settings.location = BundleLocation::Folder(authority.bundles());
    let directory = Arc::new(WebDirectory::for_operator_urls(true, 0).unwrap());
    let source = source_for(&settings, directory).unwrap();
    assert!(source.signature(V1).await.is_ok());
    let missing = source.signature("none").await;
    assert!(matches!(missing, Err(BundleSourceError::NotFound(_))));
    std::fs::remove_dir_all(authority.bundles()).unwrap();
    let missing = source.signature(V1).await;
    assert!(matches!(missing, Err(BundleSourceError::Unavailable(_))));
}
