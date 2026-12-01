// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The `OpenBao` adapter of the signer port on a real `OpenBao` (ADR
//! 0033): `PORTITOR_TEST_OPENBAO_URL` and `PORTITOR_TEST_OPENBAO_TOKEN`
//! (a root token, such as the dev server's). Without them these tests do
//! nothing, unless `PORTITOR_TEST_REQUIRE_OPENBAO` is `true`, as in CI.
//! On a laptop (docs/TESTING.md, "OpenBao"):
//!
//! ```sh
//! podman run -d --name openbao -p 8200:8200 -e BAO_DEV_ROOT_TOKEN_ID=test-only-root \
//!   quay.io/openbao/openbao:2.7.3
//! PORTITOR_TEST_OPENBAO_URL=http://127.0.0.1:8200 PORTITOR_TEST_OPENBAO_TOKEN=test-only-root \
//!   cargo test -p portitor-runtime --test openbao
//! ```
//!
//! The main test is the exit criterion of release 1.6: the key is
//! rotated in `OpenBao` while two replicas sign, and no signature is
//! refused by a verifier that caches the DID document, during the
//! rotation or after it. Another test signs a bundle manifest with a
//! bundle key of its own (ADR 0033, "The bundle key").
#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use portitor_dcp::{Jwk, Jws, Unsigned, bundle};
use portitor_runtime::did_document::key_id;
use portitor_runtime::http::{AnswerLimits, HttpError, HttpSender, Sender as _};
use portitor_runtime::signer::openbao::bundle_key::OpenBaoBundleKey;
use portitor_runtime::signer::openbao::{OpenBaoSettings, OpenBaoSigner};
use portitor_runtime::signer::{KeySigner, SignError, check};
use portitor_runtime::system::now_secs;
use serde_json::{Value, json};

const DID: &str = "did:web:holder.example";
const KEY: &str = "portitor-identity";

/// The policy of DEPLOYING ("Key in `OpenBao`"), with the mount of the
/// test: read the key, sign with it, nothing else.
fn policy(mount: &str) -> String {
    format!(
        "path \"{mount}/keys/{KEY}\" {{\n  capabilities = [\"read\"]\n}}\n\n\
         path \"{mount}/sign/{KEY}\" {{\n  capabilities = [\"update\"]\n}}\n"
    )
}

/// The test server and its root token, or `None` when there is none.
fn server() -> Option<(String, String)> {
    let text = |name: &str| portitor_runtime::settings::text_from_env(name);
    let required =
        text("PORTITOR_TEST_REQUIRE_OPENBAO").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    if let (Some(url), Some(token)) = (
        text("PORTITOR_TEST_OPENBAO_URL"),
        text("PORTITOR_TEST_OPENBAO_TOKEN"),
    ) {
        return Some((url.trim_end_matches('/').to_owned(), token));
    }
    assert!(
        !required,
        "PORTITOR_TEST_REQUIRE_OPENBAO is true but PORTITOR_TEST_OPENBAO_URL or \
         PORTITOR_TEST_OPENBAO_TOKEN is not set"
    );
    None
}

/// The operator's side: calls with the root token.
struct Operator {
    url: String,
    authorization: String,
    http: HttpSender,
}

impl Operator {
    fn new(url: &str, root_token: &str) -> Self {
        Self {
            url: url.to_owned(),
            authorization: format!("Bearer {root_token}"),
            http: HttpSender::for_operator_urls(true).unwrap(),
        }
    }

    /// The creation time of `version` of the key, in seconds since 1970
    /// ("Read key").
    async fn creation_time(&self, mount: &str, version: u64) -> u64 {
        let limits = AnswerLimits {
            max_bytes: 256 * 1024,
            timeout: Duration::from_secs(5),
        };
        let answer = self
            .http
            .get_authorized_within(
                &format!("{}/v1/{mount}/keys/{KEY}", self.url),
                &self.authorization,
                limits,
            )
            .await
            .unwrap();
        let key: Value = serde_json::from_slice(&answer.body).unwrap();
        let text = key["data"]["keys"][version.to_string()]["creation_time"]
            .as_str()
            .unwrap();
        u64::try_from(portitor_time::timestamp_seconds(text).unwrap()).unwrap()
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.http
            .post_json_authorized(
                &format!("{}/v1/{path}", self.url),
                body,
                &self.authorization,
            )
            .await
            .map_err(|e| e.to_string())
    }

    /// A new transit mount with a new `ecdsa-p256` key, and a token
    /// limited to the policy of DEPLOYING.
    async fn set_up(&self, mount: &str) -> String {
        self.post(&format!("sys/mounts/{mount}"), &json!({"type": "transit"}))
            .await
            .unwrap();
        self.post(
            &format!("{mount}/keys/{KEY}"),
            &json!({"type": "ecdsa-p256"}),
        )
        .await
        .unwrap();
        self.post(
            &format!("sys/policies/acl/{mount}"),
            &json!({"policy": policy(mount)}),
        )
        .await
        .unwrap();
        let answer = self
            .post(
                "auth/token/create",
                &json!({"policies": [mount], "no_default_policy": true, "ttl": "1h"}),
            )
            .await
            .unwrap();
        answer["auth"]["client_token"].as_str().unwrap().to_owned()
    }
}

fn settings(url: &str, mount: &str, token_file: &std::path::Path, delay: u64) -> OpenBaoSettings {
    OpenBaoSettings {
        url: url.to_owned(),
        token_file: token_file.to_owned(),
        ca_file: None,
        mount: mount.to_owned(),
        key: KEY.to_owned(),
        signing_delay_seconds: delay,
    }
}

/// A folder for the token file, removed when dropped (without the
/// `test-support` feature, which `cargo test -p portitor-runtime` does
/// not switch on).
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = portitor_runtime::system::new_uuid();
        let dir = std::env::temp_dir().join(format!(
            "portitor-{prefix}-{}",
            id.trim_start_matches("urn:uuid:")
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, name: &str, text: &str) -> std::path::PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn new_mount() -> String {
    let id = portitor_runtime::system::new_uuid();
    let id = id.trim_start_matches("urn:uuid:");
    format!("portitor-test-{}", &id[..8])
}

/// A verifier that caches the DID document's keys for `cache`, as
/// another participant does (`PORTITOR_DID_CACHE_SECONDS`).
struct Verifier {
    cache: Duration,
    keys: BTreeMap<String, Jwk>,
    read_at: Option<Instant>,
}

impl Verifier {
    async fn verify(&mut self, document_from: &dyn KeySigner, jws: &str) -> Result<String, String> {
        if self.read_at.is_none_or(|at| at.elapsed() >= self.cache) {
            let keys = document_from.keys().await.map_err(|e| e.to_string())?;
            self.keys.clear();
            for key in keys.listed {
                self.keys.insert(key_id(DID, &key), key);
            }
            self.read_at = Some(Instant::now());
        }
        let parsed = Jws::parse(jws).map_err(|e| e.to_string())?;
        let kid = parsed.kid().ok_or("no kid")?.to_owned();
        let key = self
            .keys
            .get(&kid)
            .ok_or_else(|| format!("unknown kid {kid}"))?;
        parsed.verify(key).map_err(|e| e.to_string())?;
        Ok(kid)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rotation_while_two_replicas_sign_refuses_no_signature() {
    let Some((url, root)) = server() else {
        return;
    };
    let operator = Operator::new(&url, &root);
    let mount = new_mount();
    let token = operator.set_up(&mount).await;
    let dir = TempDir::new("openbao-real");
    let token_file = dir.write("token", &format!("{token}\n"));

    // the signing delay, and a verifier that caches the DID document
    // for less than the delay minus the adapter's cache (a quarter of
    // the delay)
    let delay = 4;
    let replica_a = OpenBaoSigner::new(
        DID,
        settings(&url, &mount, &token_file, delay),
        Vec::new(),
        true,
    )
    .unwrap();
    let replica_b = OpenBaoSigner::new(
        DID,
        settings(&url, &mount, &token_file, delay),
        Vec::new(),
        true,
    )
    .unwrap();
    assert_eq!(check(&replica_a).await, Ok(()));
    let first = replica_a.keys().await.unwrap().signing;
    let first_kid = key_id(DID, &first);
    let mut verifier = Verifier {
        cache: Duration::from_secs(2),
        keys: BTreeMap::new(),
        read_at: None,
    };

    // the limited token may sign, but not rotate
    let limited = HttpSender::for_operator_urls(true).unwrap();
    let refused = limited
        .post_json_authorized(
            &format!("{url}/v1/{mount}/keys/{KEY}/rotate"),
            &json!({}),
            &format!("Bearer {token}"),
        )
        .await;
    // OpenBao answers 403 "permission denied" to what the policy does
    // not allow
    assert!(
        matches!(
            refused,
            Err(HttpError::Status(403) | HttpError::StatusWithBody(403, _))
        ),
        "the policy allows only read and sign: {refused:?}"
    );

    let started = Instant::now();
    let mut rotated = false;
    let mut signed = 0usize;
    // after the rotation: when each signature had been made (our clock,
    // whole seconds, read once it was back), and its kid
    let mut kids_after: Vec<(u64, String)> = Vec::new();
    let unsigned = Unsigned::new("JWT", &json!({"iss": DID, "sub": DID})).unwrap();
    while started.elapsed() < Duration::from_secs(11) {
        if !rotated && started.elapsed() >= Duration::from_secs(1) {
            operator
                .post(&format!("{mount}/keys/{KEY}/rotate"), &json!({}))
                .await
                .unwrap();
            rotated = true;
        }
        for (replica, document_from) in [(&replica_a, &replica_b), (&replica_b, &replica_a)] {
            let jws = replica.sign(&unsigned).await.unwrap();
            let signed_by = now_secs();
            // the verifier reads the DID document from the other replica
            let kid = verifier
                .verify(document_from, &jws)
                .await
                .unwrap_or_else(|e| panic!("signature refused: {e}"));
            signed += 1;
            if rotated {
                kids_after.push((signed_by, kid));
            } else {
                assert_eq!(kid, first_kid);
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let second = replica_a.keys().await.unwrap().signing;
    assert_ne!(second, first, "the new version signs at the end");
    let second_kid = key_id(DID, &second);
    // the new version's creation time, as OpenBao gives it: a replica
    // signs with it once our clock is `delay` seconds past it, in whole
    // seconds (OpenBao's clock and ours are the same machine's here)
    let created = operator.creation_time(&mount, 2).await;
    for (signed_by, kid) in &kids_after {
        if *kid == second_kid {
            assert!(
                signed_by.saturating_sub(created) >= delay,
                "the new version signed at {signed_by}, {delay} s after {created} is not over"
            );
        } else {
            assert_eq!(*kid, first_kid);
        }
    }
    assert!(kids_after.iter().any(|(_, kid)| *kid == first_kid));
    assert!(kids_after.iter().any(|(_, kid)| *kid == second_kid));
    assert!(signed > 100, "signed {signed} times");
    assert_eq!(replica_a.keys().await.unwrap().listed.len(), 2);
    the_first_version_ends(&operator, &mount, &token_file, (&first, &second)).await;
}

/// The end of the rotation: the operator raises
/// `min_decryption_version` to 2 (`versions`: the first and second
/// version's keys). A replica that read the list of versions just
/// before, and still signs with the first version (its signing delay is
/// long), is refused by `OpenBao`: it reads the list again and signs
/// with the second, the only one left, without waiting for its list to
/// expire.
async fn the_first_version_ends(
    operator: &Operator,
    mount: &str,
    token_file: &std::path::Path,
    versions: (&Jwk, &Jwk),
) {
    let (first, second) = versions;
    let url = operator.url.as_str();
    let replica_c =
        OpenBaoSigner::new(DID, settings(url, mount, token_file, 300), Vec::new(), true).unwrap();
    let keys = replica_c.keys().await.unwrap();
    assert_eq!(&keys.signing, first);
    assert_eq!(keys.listed.len(), 2);
    operator
        .post(
            &format!("{mount}/keys/{KEY}/config"),
            &json!({"min_decryption_version": 2}),
        )
        .await
        .unwrap();
    // at once, on the list read before
    let unsigned = Unsigned::new("JWT", &json!({"iss": DID, "sub": DID})).unwrap();
    let jws = replica_c.sign(&unsigned).await.unwrap();
    Jws::parse(&jws).unwrap().verify(second).unwrap();
    assert_eq!(replica_c.keys().await.unwrap().listed, vec![second.clone()]);
}

#[tokio::test]
async fn a_wrong_token_is_unavailable_and_a_new_one_in_the_file_works() {
    let Some((url, root)) = server() else {
        return;
    };
    let operator = Operator::new(&url, &root);
    let mount = new_mount();
    let token = operator.set_up(&mount).await;
    let dir = TempDir::new("openbao-real-token");
    let token_file = dir.write("token", "test-only-not-a-token");
    let signer = OpenBaoSigner::new(
        DID,
        settings(&url, &mount, &token_file, 300),
        Vec::new(),
        true,
    )
    .unwrap();
    let error = signer.keys().await.unwrap_err();
    assert!(matches!(error, SignError::Unavailable(_)), "{error}");
    let _ = dir.write("token", &token);
    assert_eq!(check(&signer).await, Ok(()));
}

/// The bundle key's transit key.
const BUNDLE_KEY: &str = "portitor-bundle";

/// The policies of DEPLOYING ("Key in `OpenBao`", the bundle key), with
/// the mount of the test: the issuer reads the bundle key; whoever runs
/// `bundle build` reads it and signs with it.
fn bundle_policies(mount: &str) -> (String, String) {
    let read = format!("path \"{mount}/keys/{BUNDLE_KEY}\" {{\n  capabilities = [\"read\"]\n}}\n");
    let sign = format!(
        "{read}\npath \"{mount}/sign/{BUNDLE_KEY}\" {{\n  capabilities = [\"update\"]\n}}\n"
    );
    (read, sign)
}

impl Operator {
    /// A token limited to the policy `name`, which holds `policy`.
    async fn token_for(&self, name: &str, policy: &str) -> String {
        self.post(
            &format!("sys/policies/acl/{name}"),
            &json!({"policy": policy}),
        )
        .await
        .unwrap();
        let answer = self
            .post(
                "auth/token/create",
                &json!({"policies": [name], "no_default_policy": true, "ttl": "1h"}),
            )
            .await
            .unwrap();
        answer["auth"]["client_token"].as_str().unwrap().to_owned()
    }
}

/// The bundle key in `OpenBao` (ADR 0033, "The bundle key"): `bundle
/// build` signs a manifest as `<authority>#bundle-key` with its own
/// transit key, the issuer's read-only token reads the public key that
/// verifies it, and a second live version is refused (TD-16) until the
/// operator keeps one.
#[tokio::test]
async fn the_bundle_key_signs_a_manifest_and_has_one_version() {
    let Some((url, root)) = server() else {
        return;
    };
    let operator = Operator::new(&url, &root);
    let mount = new_mount();
    // the credential key's mount, and the bundle key next to it
    let _ = operator.set_up(&mount).await;
    operator
        .post(
            &format!("{mount}/keys/{BUNDLE_KEY}"),
            &json!({"type": "ecdsa-p256"}),
        )
        .await
        .unwrap();
    let (read_policy, sign_policy) = bundle_policies(&mount);
    let issuer_token = operator
        .token_for(&format!("{mount}-bundle-read"), &read_policy)
        .await;
    let build_token = operator
        .token_for(&format!("{mount}-bundle-sign"), &sign_policy)
        .await;
    let dir = TempDir::new("openbao-real-bundle");
    let bundle_settings = |token_file: &std::path::Path| {
        let mut settings = settings(&url, &mount, token_file, 0);
        settings.key = BUNDLE_KEY.to_owned();
        settings
    };
    let issuer = OpenBaoBundleKey::new(
        bundle_settings(&dir.write("issuer-token", &issuer_token)),
        true,
    )
    .unwrap();
    let builder = OpenBaoBundleKey::new(
        bundle_settings(&dir.write("build-token", &build_token)),
        true,
    )
    .unwrap();

    let authority = "did:web:authority.example";
    let kid = bundle::bundle_kid(authority);
    let manifest = json!({
        "version": "2026.12.0",
        "issued": "2026-12-01T00:00:00Z",
        "authority": authority,
        "profile": "https://healthdcat-ap.example/release-8",
        "files": [{
            "path": "shapes/public.ttl",
            "sha256": portitor_dcp::sha256_hex(b"@prefix sh: <http://www.w3.org/ns/shacl#> .\n"),
            "mediaType": "text/turtle",
            "role": {"type": "messages"}
        }]
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();
    let unsigned = bundle::manifest_to_sign(&manifest_bytes, &kid).unwrap();
    let signed = builder.sign(&kid, &unsigned).await.unwrap();
    let public = issuer.public_key().await.unwrap();
    assert_eq!(signed.public_key, public);
    let expected = bundle::Expected {
        authority,
        version: "2026.12.0",
    };
    bundle::verify(&manifest_bytes, &signed.jws, &public, expected).unwrap();
    // the issuer's token may read, not sign
    let refused = issuer.sign(&kid, &unsigned).await.unwrap_err();
    assert!(matches!(refused, SignError::Unavailable(_)), "{refused}");

    // a second live version: refused by both, naming TD-16
    operator
        .post(&format!("{mount}/keys/{BUNDLE_KEY}/rotate"), &json!({}))
        .await
        .unwrap();
    for error in [
        issuer.public_key().await.unwrap_err(),
        builder.sign(&kid, &unsigned).await.unwrap_err(),
    ] {
        assert!(
            matches!(&error, SignError::Failed(text) if text.contains("TD-16")),
            "{error}"
        );
    }
    // the operator keeps one version: the new one signs, and is listed
    operator
        .post(
            &format!("{mount}/keys/{BUNDLE_KEY}/config"),
            &json!({"min_decryption_version": 2}),
        )
        .await
        .unwrap();
    let signed = builder.sign(&kid, &unsigned).await.unwrap();
    let public_2 = issuer.public_key().await.unwrap();
    assert_ne!(public_2, public);
    bundle::verify(&manifest_bytes, &signed.jws, &public_2, expected).unwrap();
}
