// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! A bundle authority for the tests of the bundle harvest (ADR 0043): it
//! can change its keys, lose files and answer with errors while it runs.
//! And the containers of a connector that use it, on one database.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use portitor_bundle::source::{BundleConfig, BundleLocation, VersionChoice, source_for};
use portitor_bundle::store::{BundleStore as _, CacheFolder, InUse};
use portitor_connector::bundle_harvest::{
    BundleHarvester, Move, RecordedVersion, SharedBundleVersion, Started,
};
use portitor_connector::harvest::{JobRecord, Trigger};
use portitor_connector::store::{ConnectorStore, MIGRATIONS};
use portitor_dcp::bundle::Pointer;
use portitor_dcp::{Jwk, SigningKey, bundle};
use portitor_issuer::bundle_build::{KeyOption, Options, build};
use portitor_issuer::bundle_sign::sign;
use portitor_runtime::database::{Database, DatabaseSetting};
use portitor_runtime::directory::WebDirectory;
use portitor_runtime::testing::{TempDir, databases};

/// 2026-12-06T12:00:00Z.
pub const NOW: u64 = 1_796_558_400;

pub const V1: &str = "2026.11.0";
pub const V1_ISSUED: &str = "2026-11-14T00:00:00Z";
pub const V2: &str = "2026.12.0";
pub const V2_ISSUED: &str = "2026-12-01T00:00:00Z";

/// What the authority's host serves; the tests change it while it runs.
pub struct Served {
    did: String,
    bundles: PathBuf,
    /// The key under `#bundle-key` in the DID document, if any.
    listed_key: Option<Jwk>,
    /// The key under `#bundle-pointer-key`, if any, and whether it is wrongly
    /// under `assertionMethod` too.
    pointer_key: Option<Jwk>,
    pointer_key_asserts: bool,
    /// Answers that take the place of a file: `did.json`, or a path under
    /// the bundles.
    answers: BTreeMap<String, StatusCode>,
    /// A path under the bundles that gets no answer.
    hangs: Option<String>,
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
    let method = |kid: &str, key: &Jwk| {
        serde_json::json!({
            "id": kid, "type": "JsonWebKey2020", "controller": did, "publicKeyJwk": key
        })
    };
    let (mut methods, mut asserts) = (Vec::new(), Vec::new());
    if let Some(key) = &served.listed_key {
        let kid = bundle::bundle_kid(did);
        methods.push(method(&kid, key));
        asserts.push(kid);
    }
    if let Some(key) = &served.pointer_key {
        let kid = bundle::pointer_kid(did);
        methods.push(method(&kid, key));
        if served.pointer_key_asserts {
            asserts.push(kid);
        }
    }
    let document = serde_json::json!({
        "id": did, "verificationMethod": methods, "assertionMethod": asserts
    });
    axum::Json(document).into_response()
}

async fn bundle_file(State(served): State<Shared>, UrlPath(path): UrlPath<String>) -> Response {
    let answer = {
        let mut served = served.lock().unwrap();
        served.requested.push(path.clone());
        let file = served.bundles.join(&path);
        match served.answers.get(&path) {
            _ if served.hangs.as_ref() == Some(&path) => None,
            Some(status) => Some(status.into_response()),
            None => Some(match std::fs::read(file) {
                Ok(bytes) => bytes.into_response(),
                Err(_) => StatusCode::NOT_FOUND.into_response(),
            }),
        }
    };
    match answer {
        Some(answer) => answer,
        None => std::future::pending().await,
    }
}

/// An authority with version [`V1`], signed with its first key.
pub struct Authority {
    served: Shared,
    pub did: String,
    url: String,
    folder: TempDir,
    pub key: SigningKey,
    task: tokio::task::JoinHandle<()>,
}

impl Authority {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let did = format!("did:web:127.0.0.1%3A{port}");
        let folder = TempDir::new("bundle-trust-authority");
        let key = SigningKey::generate().unwrap();
        let served = Arc::new(Mutex::new(Served {
            did: did.clone(),
            bundles: folder.path().join("bundles"),
            listed_key: Some(key.public_jwk()),
            pointer_key: None,
            pointer_key_asserts: false,
            answers: BTreeMap::new(),
            hangs: None,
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

    pub fn bundles(&self) -> PathBuf {
        self.folder.path().join("bundles")
    }

    /// Builds `version` with `key`, and names it as the newest one.
    pub fn publish(&self, version: &str, issued: &str, key: &SigningKey) {
        self.publish_content(version, issued, key, "one");
    }

    /// As [`Authority::publish`]; another `content` gives another manifest.
    pub fn publish_content(&self, version: &str, issued: &str, key: &SigningKey, content: &str) {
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

    pub fn point_latest_at(&self, version: &str) {
        let latest = serde_json::json!({"version": version}).to_string();
        std::fs::write(self.bundles().join("latest.json"), latest).unwrap();
    }

    /// The DID document lists `key` from now on.
    pub fn list(&self, key: Option<&SigningKey>) {
        self.served.lock().unwrap().listed_key = key.map(SigningKey::public_jwk);
    }

    /// The DID document lists `key` as the pointer key from now on.
    pub fn list_pointer_key(&self, key: Option<&SigningKey>) {
        self.served.lock().unwrap().pointer_key = key.map(SigningKey::public_jwk);
    }

    /// The pointer key gets a verification relationship, which it must not
    /// have.
    pub fn misuse_pointer_key(&self, misuse: bool) {
        self.served.lock().unwrap().pointer_key_asserts = misuse;
    }

    /// Signs a pointer to `version` with `key` at `issued` (seconds since
    /// 1970), valid for `days`, and serves it.
    pub fn point_to(&self, version: &str, key: &SigningKey, issued: u64, days: u32) {
        let manifest = std::fs::read(self.bundles().join(version).join("manifest.json")).unwrap();
        let pointer = Pointer::new(version, &manifest, issued, days).unwrap();
        self.serve_pointer(&bundle::sign_pointer(&pointer, key, &self.did).unwrap());
    }

    pub fn serve_pointer(&self, jws: &str) {
        std::fs::write(self.bundles().join("latest.jws"), jws).unwrap();
    }

    /// `path` is answered with `status` from now on.
    pub fn answer(&self, path: &str, status: StatusCode) {
        let mut served = self.served.lock().unwrap();
        served.answers.insert(path.to_owned(), status);
    }

    /// `path` gets no answer from now on.
    pub fn hang(&self, path: &str) {
        self.served.lock().unwrap().hangs = Some(path.to_owned());
    }

    pub fn answer_as_usual(&self) {
        self.served.lock().unwrap().answers.clear();
    }

    /// The paths asked for since the last call.
    pub fn requested(&self) -> Vec<String> {
        std::mem::take(&mut self.served.lock().unwrap().requested)
    }

    /// Signs `version` again with `new`, as `bundle sign` does.
    pub fn sign_again(&self, version: &str, new: &SigningKey) {
        sign(&self.bundles(), version, &self.key.public_jwk(), new).unwrap();
    }

    pub fn settings(&self, cache: &Path, version: VersionChoice) -> BundleConfig {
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
pub struct Container {
    pub cache: TempDir,
    pub database: Arc<ConnectorStore>,
}

impl Container {
    pub fn new(database: &Arc<ConnectorStore>) -> Self {
        Self {
            cache: TempDir::new("bundle-trust-cache"),
            database: Arc::clone(database),
        }
    }

    pub async fn start_with(
        &self,
        authority: &Authority,
        version: VersionChoice,
    ) -> Result<Started, String> {
        let shared = Arc::clone(&self.database) as Arc<dyn SharedBundleVersion>;
        self.start_on(authority, version, shared).await
    }

    pub async fn start_on(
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

    pub async fn start(&self, authority: &Authority) -> Result<Started, String> {
        self.start_with(authority, VersionChoice::Latest).await
    }

    pub async fn start_fixed(
        &self,
        authority: &Authority,
        version: &str,
    ) -> Result<Started, String> {
        let version = VersionChoice::Fixed(version.to_owned());
        self.start_with(authority, version).await
    }

    pub fn recorded(&self) -> RecordedVersion {
        self.database.bundle_in_use().unwrap().unwrap()
    }

    /// The SHA-256 of the manifest in this container's copy of `version`.
    pub fn kept_content(&self, authority: &Authority, version: &str) -> String {
        let store = CacheFolder::new(self.cache.path());
        let kept = store.load(version, &authority.did).unwrap();
        kept.manifest_sha256()
    }

    /// The same container after an upgrade from a release before 1.8, or on
    /// a new database: its cache, and a database that records `version`.
    pub fn on_database_with(self, version: Option<&RecordedVersion>) -> Self {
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
    pub fn kept_key(&self, authority: &Authority, version: &str) -> Jwk {
        let store = CacheFolder::new(self.cache.path());
        let kept = store.load(version, &authority.did).unwrap();
        kept.key.public_key_jwk
    }
}

pub fn sqlite() -> Arc<ConnectorStore> {
    Arc::new(ConnectorStore::in_memory().unwrap())
}

/// The databases two containers of one connector can share: one
/// connection of `SQLite`; two of PostgreSQL, when there is a test server.
pub fn shared_databases() -> Vec<(Arc<ConnectorStore>, Arc<ConnectorStore>)> {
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

pub async fn check(started: &Started) -> JobRecord {
    started.harvester.check(Trigger::Interval).await.0
}

/// As the database records a key.
#[allow(clippy::unnecessary_wraps)] // compared with an `Option` column
pub fn thumbprint(key: &SigningKey) -> Option<String> {
    Some(key.public_jwk().thumbprint())
}

/// [`V1`] as a release before 1.8 recorded it.
pub fn before_1_8() -> RecordedVersion {
    RecordedVersion::unverified(InUse {
        version: V1.to_owned(),
        issued: V1_ISSUED.to_owned(),
    })
}
