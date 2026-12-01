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
//! rotation or after it.
#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use portitor_dcp::{Jwk, Jws, Unsigned};
use portitor_runtime::did_document::key_id;
use portitor_runtime::http::HttpSender;
use portitor_runtime::signer::openbao::{OpenBaoSettings, OpenBaoSigner};
use portitor_runtime::signer::{KeySigner, SignError, check};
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
    assert!(refused.is_err(), "the policy allows only read and sign");

    let started = Instant::now();
    let mut rotated_at: Option<Instant> = None;
    let mut signed = 0usize;
    let mut kids_after: Vec<(Duration, String)> = Vec::new();
    let unsigned = Unsigned::new("JWT", &json!({"iss": DID, "sub": DID})).unwrap();
    while started.elapsed() < Duration::from_secs(11) {
        if rotated_at.is_none() && started.elapsed() >= Duration::from_secs(1) {
            operator
                .post(&format!("{mount}/keys/{KEY}/rotate"), &json!({}))
                .await
                .unwrap();
            rotated_at = Some(Instant::now());
        }
        for (replica, document_from) in [(&replica_a, &replica_b), (&replica_b, &replica_a)] {
            let jws = replica.sign(&unsigned).await.unwrap();
            // the verifier reads the DID document from the other replica
            let kid = verifier
                .verify(document_from, &jws)
                .await
                .unwrap_or_else(|e| panic!("signature refused: {e}"));
            signed += 1;
            match rotated_at {
                None => assert_eq!(kid, first_kid),
                Some(at) => kids_after.push((at.elapsed(), kid)),
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let second = replica_a.keys().await.unwrap().signing;
    assert_ne!(second, first, "the new version signs at the end");
    let second_kid = key_id(DID, &second);
    for (since_rotation, kid) in &kids_after {
        if *kid == second_kid {
            // OpenBao's clock and ours are the same machine's here
            assert!(
                *since_rotation >= Duration::from_secs(delay - 1),
                "the new version signed {since_rotation:?} after the rotation"
            );
        } else {
            assert_eq!(*kid, first_kid);
        }
    }
    assert!(kids_after.iter().any(|(_, kid)| *kid == first_kid));
    assert!(kids_after.iter().any(|(_, kid)| *kid == second_kid));
    assert!(signed > 100, "signed {signed} times");

    // both versions are listed until the operator raises
    // min_decryption_version; then only the new one
    assert_eq!(replica_a.keys().await.unwrap().listed.len(), 2);
    operator
        .post(
            &format!("{mount}/keys/{KEY}/config"),
            &json!({"min_decryption_version": 2}),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(replica_b.keys().await.unwrap().listed, vec![second.clone()]);
    let jws = replica_b.sign(&unsigned).await.unwrap();
    Jws::parse(&jws).unwrap().verify(&second).unwrap();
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
