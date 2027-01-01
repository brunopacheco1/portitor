// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The signed pointer to the newest bundle and the change of the bundle
//! key, on the issuer's side (ADR 0043): `bundle renew`, `bundle sign`,
//! the pointer key in the DID document, and what the routes answer.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode, header};
use portitor_dcp::bundle::{self, Expected, Pointer, PointerKey, Validity};
use portitor_dcp::{DidDocument, Jwk, Purpose, SigningKey};
use portitor_issuer::bundle_build::{self, KeyOption, LatestUpdate, PointerAfterBuild};
use portitor_issuer::bundle_command::OpenBaoBundleSigner;
use portitor_issuer::bundle_renew::{self, renew};
use portitor_issuer::bundle_sign::{self, sign};
use portitor_issuer::config::{Config, DEFAULT_MANAGEMENT_BIND, KeySource, ManagementConfig};
use portitor_issuer::store::DatabaseStore;
use portitor_issuer::{Issuer, Ports, bundle_command, bundle_pointer, bundles};
use portitor_runtime::database::DatabaseSetting;
use portitor_runtime::directory::WebDirectory;
use portitor_runtime::http::HttpSender;
use portitor_runtime::testing::openbao::FakeOpenBao;
use portitor_runtime::testing::{TempDir, vars};
use tower::ServiceExt as _;

const AUTHORITY: &str = "did:web:issuer.example";
/// Two TEST ONLY keys in files, as `openssl genpkey` writes them.
const POINTER_PEM: &str = include_str!("../../portitor-dcp/tests/fixtures/test-only-p256.pem");
const NEW_PEM: &str =
    include_str!("../../portitor-identity/tests/fixtures/test-only-identity-key.pem");
/// 2026-12-06T12:00:00Z.
const NOW: u64 = 1_796_558_400;
const DAY: u64 = 86_400;

/// A folder of bundles, and the keys that sign in it.
struct Authority {
    folder: TempDir,
    bundle_key: SigningKey,
    pointer_key: SigningKey,
}

impl Authority {
    /// With version `1`, issued 2026-11-14, and no pointer.
    fn new() -> Self {
        let authority = Self {
            folder: TempDir::new("bundle-pointer"),
            bundle_key: SigningKey::generate().unwrap(),
            pointer_key: SigningKey::generate().unwrap(),
        };
        authority.build("1", "2026-11-14T00:00:00Z").unwrap();
        authority
    }

    fn bundles(&self) -> PathBuf {
        self.folder.path().join("bundles")
    }

    fn build(&self, version: &str, issued: &str) -> Result<bundle_build::Built, String> {
        let input = self.folder.path().join("input");
        std::fs::create_dir_all(input.join("shapes")).unwrap();
        std::fs::write(
            input.join("shapes/a.ttl"),
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n",
        )
        .unwrap();
        std::fs::write(
            input.join("bundle.json"),
            r#"{"files": [{"path": "shapes/a.ttl", "role": {"type": "messages"}}]}"#,
        )
        .unwrap();
        let options = bundle_build::Options {
            input,
            output: self.bundles(),
            version: version.to_owned(),
            profile: "https://profile.example/1".to_owned(),
            authority: AUTHORITY.to_owned(),
            kid: bundle::bundle_kid(AUTHORITY),
            key: KeyOption::File("unused".into()),
            issued: Some(issued.to_owned()),
            not_latest: false,
        };
        bundle_build::build(&options, &self.bundle_key)
    }

    fn renew_with(&self, key: &SigningKey, now: u64) -> Result<bundle_renew::Renewed, String> {
        let options = bundle_renew::Options {
            bundles: self.bundles(),
            valid_days: 7,
            key: KeyOption::File("unused".into()),
        };
        renew(&options, key, now)
    }

    fn renew(&self, now: u64) -> Result<bundle_renew::Renewed, String> {
        self.renew_with(&self.pointer_key, now)
    }

    fn read(&self, path: &str) -> Vec<u8> {
        std::fs::read(self.bundles().join(path)).unwrap()
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        std::fs::write(self.bundles().join(path), bytes).unwrap();
    }

    /// The pointer as a connector reads it.
    fn pointer(&self) -> Pointer {
        let jws = String::from_utf8(self.read("latest.jws")).unwrap();
        bundle::verify_pointer(&jws, &self.pointer_key.public_jwk(), AUTHORITY).unwrap()
    }

    /// The names in the folder of bundles: no command leaves a partial
    /// file there.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.bundles())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

#[test]
fn renew_points_to_the_version_latest_json_names() {
    let authority = Authority::new();
    let renewed = authority.renew(NOW).unwrap();
    let pointer = authority.pointer();
    assert_eq!(renewed.pointer, pointer);
    assert_eq!(renewed.public_key, authority.pointer_key.public_jwk());
    assert_eq!(renewed.kid, format!("{AUTHORITY}#bundle-pointer-key"));
    assert_eq!(pointer.version, "1");
    assert_eq!(
        pointer.manifest_sha256,
        bundle::sha256_hex(&authority.read("1/manifest.json"))
    );
    assert_eq!(pointer.validity(NOW + 7 * DAY), Ok(Validity::Current));
    assert_eq!(pointer.validity(NOW + 8 * DAY), Ok(Validity::Expired));

    // a build does not change the pointer, and says that it is behind
    let built = authority.build("2", "2026-11-20T00:00:00Z").unwrap();
    assert_eq!(built.pointer, PointerAfterBuild::Other("1".to_owned()));
    assert_eq!(authority.pointer().version, "1");
    authority.renew(NOW + 1).unwrap();
    assert_eq!(authority.pointer().version, "2");
    // an older line: latest.json stays, and so the pointer agrees with it
    let built = authority.build("1.1", "2026-11-15T00:00:00Z").unwrap();
    assert_eq!(built.pointer, PointerAfterBuild::Same);
    authority.write("latest.jws", b"junk");
    let built = authority.build("3", "2026-11-21T00:00:00Z").unwrap();
    assert_eq!(built.pointer, PointerAfterBuild::Unreadable);
    // a broken pointer does not stop the next one
    authority.renew(NOW + 2).unwrap();
    assert_eq!(authority.pointer().version, "3");
    assert_eq!(
        authority.names(),
        ["1", "1.1", "2", "3", "latest.json", "latest.jws"]
    );
}

/// What connectors would refuse is not pointed to, and the pointer that
/// is there stays.
#[test]
fn renew_refuses_a_version_connectors_would_refuse() {
    let authority = Authority::new();
    authority.renew(NOW).unwrap();
    let before = authority.read("latest.jws");
    let refused = |authority: &Authority, why: &str| {
        let error = authority.renew(NOW + 1).unwrap_err();
        assert!(error.contains(why), "{why}: {error}");
        assert_eq!(authority.read("latest.jws"), before, "{why}");
    };
    for path in [
        "1/shapes/a.ttl",
        "1/manifest.json",
        "1/manifest.jws",
        "latest.json",
    ] {
        let good = authority.read(path);
        authority.write(path, b"changed");
        refused(&authority, "");
        std::fs::remove_file(authority.bundles().join(path)).unwrap();
        refused(&authority, path);
        authority.write(path, &good);
    }
    // another version's signature
    let good = authority.read("1/manifest.jws");
    authority.build("2", "2026-11-13T00:00:00Z").unwrap();
    authority.write("1/manifest.jws", &authority.read("2/manifest.jws"));
    refused(&authority, "not over the manifest.json");
    authority.write("1/manifest.jws", &good);
    // another version's folder under this name
    let manifest = authority.read("1/manifest.json");
    authority.write("1/manifest.json", &authority.read("2/manifest.json"));
    refused(&authority, "the manifest is for version 2");
    authority.write("1/manifest.json", &manifest);
    // signed as the credential key, or with a role that the issuer would
    // not serve
    let unsigned = bundle::manifest_to_sign(&manifest, &bundle::bundle_kid(AUTHORITY)).unwrap();
    let as_credential_key = authority
        .bundle_key
        .sign_unsigned(&format!("{AUTHORITY}#key-1"), &unsigned)
        .unwrap();
    authority.write("1/manifest.jws", as_credential_key.as_bytes());
    refused(&authority, "#key-1");
    authority.write("1/manifest.jws", &good);
    let mut later: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let mut policies = later["files"][0].clone();
    policies["path"] = "policies.ttl".into();
    policies["role"] = serde_json::json!({"type": "policies"});
    later["files"].as_array_mut().unwrap().push(policies);
    authority.write("1/manifest.json", later.to_string().as_bytes());
    refused(&authority, "the role type policies is not known");
    authority.write("1/manifest.json", &manifest);
    // issued by a clock that is ahead
    authority.build("3", "2026-12-07T00:00:00Z").unwrap();
    refused(&authority, "issued in the future");
}

/// The pointer key may be online: it is never the bundle key, and a
/// renewal with the wrong key does not replace a good pointer.
#[test]
fn renew_refuses_the_wrong_key() {
    let authority = Authority::new();
    let error = authority
        .renew_with(&authority.bundle_key, NOW)
        .unwrap_err();
    assert!(error.contains("this is the bundle key"), "{error}");
    assert_eq!(authority.names(), ["1", "latest.json"]);

    authority.renew(NOW).unwrap();
    let before = authority.read("latest.jws");
    let other = SigningKey::generate().unwrap();
    let error = authority.renew_with(&other, NOW + 1).unwrap_err();
    assert!(error.contains("another key signed"), "{error}");
    assert!(error.contains("PORTITOR_ISSUER_BUNDLE_POINTER_KEY_FILE"));
    assert_eq!(authority.read("latest.jws"), before);
    // the change of the key: in a folder without the old pointer
    std::fs::remove_file(authority.bundles().join("latest.jws")).unwrap();
    authority.renew_with(&other, NOW + 1).unwrap();
}

/// A clock that is behind, or a renewal that another one overtook: a
/// connector would not take the new pointer, so the good one stays and the
/// scheduled job fails.
#[test]
fn renew_does_not_replace_a_pointer_signed_later() {
    let authority = Authority::new();
    authority.renew(NOW + 3_600).unwrap();
    let before = authority.read("latest.jws");
    let error = authority.renew(NOW).unwrap_err();
    assert!(error.contains("2026-12-06T13:00:00Z"), "{error}");
    assert!(error.contains("check the clock"), "{error}");
    assert_eq!(authority.read("latest.jws"), before);
    authority.renew(NOW + 3_601).unwrap();
}

/// The commands as an operator runs them, with key files: what one prints
/// is what the next one, and the issuer, read.
#[test]
fn the_commands_run_with_key_files() {
    let authority = Authority::new();
    let file = |name: &str| authority.folder.path().join(name);
    let bundles = authority.bundles().to_string_lossy().into_owned();
    let path = |name: &str| file(name).to_string_lossy().into_owned();
    std::fs::write(file("pointer.pem"), POINTER_PEM).unwrap();
    let new = SigningKey::from_pem(NEW_PEM).unwrap();
    std::fs::write(file("new.pem"), NEW_PEM).unwrap();
    let old = authority.bundle_key.public_jwk();
    std::fs::write(file("old.jwk"), serde_json::to_string(&old).unwrap()).unwrap();
    let printed_key = |report: &str| {
        let line = report.lines().last().unwrap();
        line[line.find('{').unwrap()..].to_owned()
    };

    let key = path("pointer.pem");
    let renew = [
        "renew",
        "--bundles",
        &bundles,
        "--valid-days",
        "7",
        "--key",
        &key,
    ];
    let report = bundle_command::run(&args(&renew)).unwrap();
    assert!(
        report.starts_with("latest.jws names 1, and expires at"),
        "{report}"
    );
    let listed = bundle_pointer::public_key_from_text(&printed_key(&report)).unwrap();
    let pointer_key = SigningKey::from_pem(POINTER_PEM).unwrap();
    assert_eq!(listed, pointer_key.public_jwk());
    let now = portitor_runtime::system::now_secs();
    bundle_pointer::check_file(&authority.bundles(), &listed, AUTHORITY, now).unwrap();

    let (old_key, key) = (path("old.jwk"), path("new.pem"));
    let sign = [
        "sign",
        "--bundles",
        &bundles,
        "--version",
        "1",
        "--old-key",
        &old_key,
        "--key",
        &key,
    ];
    let report = bundle_command::run(&args(&sign)).unwrap();
    assert!(report.contains("manifest.jws replaced"), "{report}");
    let listed = bundles::public_key_from_text(&printed_key(&report)).unwrap();
    assert_eq!(listed, new.public_jwk());
    bundles::check_newest(&authority.bundles(), &listed, AUTHORITY).unwrap();
    // the start reports the old key with the new folder
    let error = bundles::check_newest(&authority.bundles(), &old, AUTHORITY).unwrap_err();
    assert!(error.starts_with("version 1:"), "{error}");
    let report = bundle_command::run(&args(&sign)).unwrap();
    assert!(report.contains("nothing written"), "{report}");
}

/// The issuer may be another user: it can still read what a command
/// replaced.
#[cfg(unix)]
#[test]
fn a_replaced_file_keeps_its_access_rights() {
    use std::os::unix::fs::PermissionsExt as _;
    let authority = Authority::new();
    authority.renew(NOW).unwrap();
    let mode = |path: &str| {
        let metadata = std::fs::metadata(authority.bundles().join(path)).unwrap();
        metadata.permissions().mode() & 0o777
    };
    // rights that no usual umask gives
    let rights = std::fs::Permissions::from_mode(0o604);
    for path in ["latest.jws", "1/manifest.jws"] {
        std::fs::set_permissions(authority.bundles().join(path), rights.clone()).unwrap();
    }
    authority.renew(NOW + 1).unwrap();
    let old = authority.bundle_key.public_jwk();
    let new = SigningKey::generate().unwrap();
    sign(&authority.bundles(), "1", &old, &new).unwrap();
    for path in ["latest.jws", "1/manifest.jws"] {
        assert_eq!(mode(path), 0o604, "{path}");
    }
}

/// The change of the bundle key: the new key signs what the old one
/// signed, and nothing else changes.
#[test]
fn sign_replaces_only_the_signature() {
    let authority = Authority::new();
    authority.renew(NOW).unwrap();
    let old = authority.bundle_key.public_jwk();
    let new = SigningKey::generate().unwrap();
    let manifest = authority.read("1/manifest.json");

    let signed = sign(&authority.bundles(), "1", &old, &new).unwrap();
    assert!(signed.written);
    assert_eq!(signed.kid, bundle::bundle_kid(AUTHORITY));
    assert_eq!(signed.public_key, new.public_jwk());
    assert_eq!(authority.read("1/manifest.json"), manifest);
    let verify = |key: &Jwk| {
        let jws = String::from_utf8(authority.read("1/manifest.jws")).unwrap();
        let expected = Expected {
            authority: AUTHORITY,
            version: "1",
        };
        bundle::verify(&manifest, &jws, key, expected).is_ok()
    };
    assert!(verify(&new.public_jwk()));
    assert!(!verify(&old));
    // the pointer names the manifest, so it is still good
    assert_eq!(
        authority.pointer().manifest_sha256,
        bundle::sha256_hex(&manifest)
    );

    // again, as a script that is run twice does
    let signature = authority.read("1/manifest.jws");
    let again = sign(&authority.bundles(), "1", &old, &new).unwrap();
    assert!(!again.written);
    assert_eq!(authority.read("1/manifest.jws"), signature);
}

#[test]
fn sign_refuses_what_the_old_key_did_not_sign() {
    let authority = Authority::new();
    let old = authority.bundle_key.public_jwk();
    let new = SigningKey::generate().unwrap();
    let signature = authority.read("1/manifest.jws");
    let refused = |version: &str, old: &Jwk, key: &SigningKey, why: &str| {
        let error = sign(&authority.bundles(), version, old, key).unwrap_err();
        assert!(error.contains(why), "{why}: {error}");
        assert_eq!(authority.read("1/manifest.jws"), signature, "{why}");
    };
    let other = SigningKey::generate().unwrap();
    refused("1", &other.public_jwk(), &new, "not signed with --old-key");
    refused("1", &old, &authority.bundle_key, "give the new bundle key");
    refused("2", &old, &new, "manifest.json");
    refused("../1", &old, &new, "version must be");
    // a file that was changed after the build
    let shapes = authority.read("1/shapes/a.ttl");
    authority.write("1/shapes/a.ttl", b"changed");
    refused("1", &old, &new, "shapes/a.ttl");
    authority.write("1/shapes/a.ttl", &shapes);
    // a manifest that was changed after the build
    let manifest = String::from_utf8(authority.read("1/manifest.json")).unwrap();
    let changed = manifest.replace("profile.example/1", "profile.example/2");
    assert_ne!(changed, manifest);
    authority.write("1/manifest.json", changed.as_bytes());
    refused("1", &old, &new, "not signed with --old-key");
}

/// Both commands with keys in `OpenBao`: each a transit key of its own.
#[test]
fn both_commands_sign_with_a_key_in_openbao() {
    const TOKEN: &str = "test-only-token-pointer";
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fake = runtime.block_on(FakeOpenBao::start(TOKEN, 0));
    let pointer_public = fake.add_key("portitor-bundle-pointer", 0);
    let bundle_public = fake.add_key("portitor-bundle-2", 0);
    let authority = Authority::new();
    let token_file = authority.folder.path().join("token");
    std::fs::write(&token_file, TOKEN).unwrap();
    let (url, token_file) = (fake.url(), token_file.to_string_lossy().into_owned());
    let settings = [
        ("PORTITOR_OPENBAO_URL", url.as_str()),
        ("PORTITOR_OPENBAO_TOKEN_FILE", token_file.as_str()),
        ("PORTITOR_ALLOW_HTTP", "true"),
    ];
    let signer = |name| OpenBaoBundleSigner::from_vars(vars(&settings), name).unwrap();

    let options = bundle_renew::Options {
        bundles: authority.bundles(),
        valid_days: 7,
        key: KeyOption::OpenBao("portitor-bundle-pointer".to_owned()),
    };
    let renewed = renew(&options, &signer("portitor-bundle-pointer"), NOW).unwrap();
    assert_eq!(renewed.public_key, pointer_public);
    bundle_pointer::check_file(&authority.bundles(), &pointer_public, AUTHORITY, NOW).unwrap();

    let old = authority.bundle_key.public_jwk();
    let result = sign(
        &authority.bundles(),
        "1",
        &old,
        &signer("portitor-bundle-2"),
    )
    .unwrap();
    assert_eq!(result.public_key, bundle_public);
    assert!(result.written);
    // the keys are read before anything is signed: one signature each
    assert_eq!(fake.signs(), 2);
    let error = sign(&authority.bundles(), "1", &old, &signer("missing")).unwrap_err();
    assert!(error.starts_with("--openbao-key missing:"), "{error}");
    drop(fake);
}

fn args(list: &[&str]) -> Vec<std::ffi::OsString> {
    list.iter().map(std::ffi::OsString::from).collect()
}

#[test]
fn the_options_of_both_commands_are_read() {
    let good = ["--bundles", "b", "--valid-days", "90", "--key", "k.pem"];
    let options = bundle_renew::Options::parse(&args(&good)).unwrap();
    assert_eq!(options.valid_days, 90);
    assert_eq!(options.key, KeyOption::File("k.pem".into()));
    for days in ["0", "91", "-1", "7.5", "seven", ""] {
        let mut wrong = good;
        wrong[3] = days;
        let error = bundle_renew::Options::parse(&args(&wrong)).unwrap_err();
        assert!(error.contains("from 1 to 90"), "{days}: {error}");
    }
    let without_days = ["--bundles", "b", "--key", "k.pem"];
    let error = bundle_renew::Options::parse(&args(&without_days)).unwrap_err();
    assert!(error.starts_with("--valid-days is required"), "{error}");

    let good = [
        "--bundles",
        "b",
        "--version",
        "1",
        "--old-key",
        "old.jwk",
        "--openbao-key",
        "new",
    ];
    let options = bundle_sign::Options::parse(&args(&good)).unwrap();
    assert_eq!(options.old_key, PathBuf::from("old.jwk"));
    assert_eq!(options.key, KeyOption::OpenBao("new".to_owned()));
    let without_old_key = [&good[..4], &good[6..]].concat();
    let error = bundle_sign::Options::parse(&args(&without_old_key)).unwrap_err();
    assert!(error.starts_with("--old-key is required"), "{error}");

    // an unknown command names all three
    let usage = bundle_command::run(&args(&["change"])).unwrap_err();
    for command in ["bundle build", "bundle renew", "bundle sign"] {
        assert!(usage.contains(command), "{usage}");
    }
}

/// A version is a folder beside the two files, and a version from the
/// future does not stay the newest.
#[test]
fn a_build_keeps_latest_json_usable() {
    let authority = Authority::new();
    for name in ["latest.jws", "latest.json", "LATEST.JWS"] {
        let error = authority.build(name, "2026-11-20T00:00:00Z").unwrap_err();
        assert!(error.contains("name of a file"), "{name}: {error}");
    }
    authority.build("2", "2999-01-01T00:00:00Z").unwrap();
    let built = authority.build("3", "2026-11-20T00:00:00Z").unwrap();
    assert_eq!(
        built.latest,
        LatestUpdate::ReplacedFuture {
            version: "2".to_owned(),
            issued: "2999-01-01T00:00:00Z".to_owned()
        }
    );
    let latest = bundle::Latest::parse(&authority.read("latest.json")).unwrap();
    assert_eq!(latest.version, "3");
}

/// An issuer that serves `bundles`, before its keys are added.
fn issuer(bundles: &Path) -> Issuer {
    let config = Config {
        participant_id: AUTHORITY.to_owned(),
        key: KeySource::File("unused".into()),
        retired_key_files: Vec::new(),
        credential_definitions_file: "unused".into(),
        issuer_service_url: "https://issuer.example/issuer".to_owned(),
        bind: "unused".to_owned(),
        database: DatabaseSetting::SqliteFile("unused".into()),
        management: ManagementConfig::health_only(DEFAULT_MANAGEMENT_BIND),
        allow_http: false,
        max_active_per_holder: 10,
        bundle_key: None,
        bundle_pointer_key: None,
        bundle_dir: Some(bundles.to_owned()),
    };
    let ports = Ports {
        store: Arc::new(DatabaseStore::in_memory().unwrap()),
        directory: Arc::new(WebDirectory::for_operator_urls(false, 300).unwrap()),
        sender: Arc::new(HttpSender::for_operator_urls(false).unwrap()),
    };
    Issuer::new(&config, SigningKey::generate().unwrap(), Vec::new(), ports).unwrap()
}

async fn get(app: &Router, path: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
    let request = Request::get(path).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, headers, body.to_vec())
}

/// The pointer key is in the DID document without any relationship, so it
/// cannot sign a credential; also while the bundle key is left out.
#[tokio::test]
async fn the_did_document_lists_the_pointer_key_without_a_relationship() {
    let authority = Authority::new();
    let pointer_key = authority.pointer_key.public_jwk();
    for with_bundle_key in [true, false] {
        let mut issuer = issuer(&authority.bundles());
        if with_bundle_key {
            issuer.add_bundle_key(&authority.bundle_key.public_jwk());
        }
        issuer.add_bundle_pointer_key(pointer_key.clone());
        let app = portitor_issuer::router(Arc::new(issuer));
        let (status, headers, body) = get(&app, "/.well-known/did.json").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
        let document: DidDocument = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            bundle::pointer_key_from_document(&document, AUTHORITY),
            PointerKey::Usable(&pointer_key)
        );
        let kid = bundle::pointer_kid(AUTHORITY);
        for purpose in [
            Purpose::AssertionMethod,
            Purpose::Authentication,
            Purpose::CapabilityInvocation,
        ] {
            assert!(document.key_for(Some(&kid), purpose).is_err());
        }
    }
    // the same key twice, which a start without OpenBao cannot see: still
    // listed, so that connectors refuse it and do not fall back
    let mut same = issuer(&authority.bundles());
    same.add_bundle_key(&pointer_key);
    same.add_bundle_pointer_key(pointer_key.clone());
    let app = portitor_issuer::router(Arc::new(same));
    let (_, _, body) = get(&app, "/.well-known/did.json").await;
    let document: DidDocument = serde_json::from_slice(&body).unwrap();
    let found = bundle::pointer_key_from_document(&document, AUTHORITY);
    assert!(matches!(found, PointerKey::Refused(_)), "{found:?}");
    // without the setting the authority uses no pointer
    let app = portitor_issuer::router(Arc::new(issuer(&authority.bundles())));
    let (_, _, body) = get(&app, "/.well-known/did.json").await;
    let document: DidDocument = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        bundle::pointer_key_from_document(&document, AUTHORITY),
        PointerKey::NotListed
    );
}

#[tokio::test]
async fn the_pointer_and_the_signatures_are_served_and_not_cached() {
    let authority = Authority::new();
    let app = portitor_issuer::router(Arc::new(issuer(&authority.bundles())));
    let (status, _, _) = get(&app, "/bundles/latest.jws").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no pointer yet");
    authority.renew(NOW).unwrap();
    for path in ["latest.jws", "1/manifest.jws"] {
        let (status, headers, body) = get(&app, &format!("/bundles/{path}")).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(headers[header::CONTENT_TYPE], "application/jose", "{path}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-cache", "{path}");
        assert_eq!(body, authority.read(path), "{path}");
    }
}

/// After a change of the bundle key a connector takes a 404 for "the
/// authority gave this version up" (ADR 0043, decision 12), so a file
/// that is there but cannot be read must not be one.
#[cfg(unix)]
#[tokio::test]
async fn a_file_that_cannot_be_read_is_not_a_404() {
    let authority = Authority::new();
    authority.renew(NOW).unwrap();
    let app = portitor_issuer::router(Arc::new(issuer(&authority.bundles())));
    // a symbolic link to itself: there, and never readable, also for root
    for path in [
        "latest.jws",
        "1/manifest.jws",
        "1/shapes/a.ttl",
        "1/manifest.json",
    ] {
        let file = authority.bundles().join(path);
        std::fs::remove_file(&file).unwrap();
        let (status, _, _) = get(&app, &format!("/bundles/{path}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path} is not there");
        std::os::unix::fs::symlink(&file, &file).unwrap();
        let (status, _, _) = get(&app, &format!("/bundles/{path}")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{path}");
    }
    for path in [
        "9/manifest.jws",
        "latest.json/manifest.jws",
        "latest.json/a.ttl",
    ] {
        let (status, _, _) = get(&app, &format!("/bundles/{path}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
}

/// A folder that is not there, such as a volume that is not mounted, does
/// not say that every version was given up.
#[tokio::test]
async fn a_missing_bundle_folder_is_not_a_404() {
    let folder = TempDir::new("bundle-pointer-missing");
    let app = portitor_issuer::router(Arc::new(issuer(&folder.path().join("nowhere"))));
    for path in ["latest.json", "latest.jws", "1/manifest.jws", "1/a.ttl"] {
        let (status, _, _) = get(&app, &format!("/bundles/{path}")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{path}");
    }
}

/// Only a public JWK: the running issuer must not be able to sign a
/// pointer.
#[test]
fn the_pointer_key_file_holds_only_a_public_jwk() {
    let key = SigningKey::generate().unwrap().public_jwk();
    let jwk = serde_json::to_value(&key).unwrap();
    let read = |value: &serde_json::Value| bundle_pointer::public_key_from_text(&value.to_string());
    assert_eq!(read(&jwk), Ok(key));
    let with = |name: &str, value: serde_json::Value| {
        let mut changed = jwk.clone();
        changed[name] = value;
        changed
    };
    assert!(read(&with("alg", "ES256".into())).is_ok());
    let secret = "c2VjcmV0";
    let error = read(&with("d", secret.into())).unwrap_err();
    assert!(error.contains("private key"), "{error}");
    assert!(!error.contains(secret), "{error}");
    for wrong in [
        with("x", "AAAA".into()),
        with("y", "".into()),
        with("crv", "P-384".into()),
        with("kty", "OKP".into()),
        serde_json::json!({"kty": "RSA", "n": "AQAB", "e": "AQAB"}),
    ] {
        assert!(read(&wrong).is_err(), "{wrong}");
    }
    let error = bundle_pointer::public_key_from_text(POINTER_PEM).unwrap_err();
    assert!(error.contains("PEM"), "{error}");
}

#[test]
fn the_pointer_key_is_no_other_key_of_the_issuer() {
    let new_key = || SigningKey::generate().unwrap().public_jwk();
    let (pointer, bundle, signing, retired) = (new_key(), new_key(), new_key(), new_key());
    let listed = [signing, retired.clone()];
    let check = bundle_pointer::check_own_key;
    assert_eq!(check(&pointer, Some(&bundle), &listed), Ok(()));
    assert_eq!(check(&pointer, None, &[]), Ok(()));
    let error = check(&bundle, Some(&bundle), &listed).unwrap_err();
    assert!(error.contains("must not be the bundle key"), "{error}");
    let error = check(&retired, Some(&bundle), &listed).unwrap_err();
    assert!(error.contains("must not be a credential key"), "{error}");
}

/// What the start logs: why connectors would report a stale bundle.
#[test]
fn the_start_checks_the_pointer_as_a_connector_does() {
    let authority = Authority::new();
    let key = authority.pointer_key.public_jwk();
    let check =
        |key: &Jwk, now| bundle_pointer::check_file(&authority.bundles(), key, AUTHORITY, now);
    assert!(check(&key, NOW).is_err(), "none yet");
    authority.renew(NOW).unwrap();
    assert_eq!(check(&key, NOW).unwrap(), authority.pointer());
    let error = check(&key, NOW + 8 * DAY).unwrap_err();
    assert!(error.contains("expired at 2026-12-13T12:00:00Z"), "{error}");
    assert!(check(&key, NOW - DAY).is_err(), "signed in the future");
    assert!(check(&authority.bundle_key.public_jwk(), NOW).is_err());
    // the version was built again, or is gone
    std::fs::remove_dir_all(authority.bundles().join("1")).unwrap();
    assert!(check(&key, NOW).is_err(), "no such version");
    authority.build("1", "2026-11-14T00:00:01Z").unwrap();
    let error = check(&key, NOW).unwrap_err();
    assert!(error.contains("another manifest.json"), "{error}");
}
