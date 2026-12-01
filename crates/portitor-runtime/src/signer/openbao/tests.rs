// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Tests of the `OpenBao` adapter: its settings, how it reads `OpenBao`'s
//! answers, and calls to a fake `OpenBao` ([`crate::testing::openbao`]).

use super::*;
use crate::signer::{KeySource, check, error_response, key_source, signing_kid};
use crate::testing::openbao::FakeOpenBao;
use crate::testing::{TempDir, vars};
use portitor_dcp::SigningKey;

const DID: &str = "did:web:holder.example";
const TOKEN: &str = "test-only-token-1";

/// "Read key" as `OpenBao` 2.7.3 answered it for an `ecdsa-p256` key
/// rotated once (`bao server -dev`, the answer cut to the fields read and
/// a few others).
const READ_KEY_2_7_3: &str = r#"{"request_id":"42146792-c3ec-e088-57f1-faabb0ecdd1f","lease_id":"","renewable":false,"lease_duration":0,"data":{"allow_plaintext_backup":false,"auto_rotate_period":0,"deletion_allowed":false,"derived":false,"exportable":false,"imported_key":false,"keys":{"1":{"certificate_chain":"","creation_time":"2026-12-01T19:46:18.106576944Z","name":"P-256","public_key":"-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEKm78fswaraxOmGe+Zmfmzszn+wID\nkKJT7H0HBMp+Yo55KjZEMvCYXqMS4sXXfl4hpOPdg5PVP9hKYjimCRMHsQ==\n-----END PUBLIC KEY-----\n"},"2":{"certificate_chain":"","creation_time":"2026-12-01T19:46:18.121141046Z","name":"P-256","public_key":"-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEjULuDWo2FSZiK/mD9xqvFyf0C5vj\nK5kZTed0IpJM6O7KXzS+5fy5Bc+qvUc2K9q/Kg7FhKw1umOGaTQ5VcgI9w==\n-----END PUBLIC KEY-----\n"}},"latest_version":2,"min_available_version":0,"min_decryption_version":1,"min_encryption_version":0,"name":"k1","soft_deleted":false,"supports_decryption":false,"supports_derivation":false,"supports_encryption":false,"supports_signing":true,"type":"ecdsa-p256"},"wrap_info":null,"warnings":null,"auth":null}"#;

fn base_vars() -> Vec<(&'static str, &'static str)> {
    vec![
        (URL_SETTING, "https://openbao.example:8200/"),
        (TOKEN_FILE_SETTING, "/run/secrets/openbao-token"),
        (KEY_SETTING, "portitor-identity"),
    ]
}

fn read(pairs: &[(&str, &str)]) -> Result<Option<OpenBaoSettings>, InvalidSetting> {
    OpenBaoSettings::from_vars(vars(pairs), false)
}

#[test]
fn settings_have_defaults_and_need_a_token_file_and_a_key() {
    let settings = read(&base_vars()).unwrap().unwrap();
    assert_eq!(
        settings,
        OpenBaoSettings {
            url: "https://openbao.example:8200".to_owned(),
            token_file: PathBuf::from("/run/secrets/openbao-token"),
            ca_file: None,
            mount: "transit".to_owned(),
            key: "portitor-identity".to_owned(),
            signing_delay_seconds: 300,
        }
    );
    assert_eq!(read(&[]).unwrap(), None);
    for missing in [TOKEN_FILE_SETTING, KEY_SETTING] {
        let mut pairs = base_vars();
        pairs.push((missing, " "));
        let error = read(&pairs).unwrap_err();
        assert_eq!(error.name, missing);
        assert!(error.problem.contains("required with"), "{error}");
    }
    let mut pairs = base_vars();
    pairs.push((MOUNT_SETTING, "/team-a/transit/"));
    pairs.push((CA_FILE_SETTING, "/run/ca.pem"));
    pairs.push((SIGNING_DELAY_SETTING, "0"));
    let settings = read(&pairs).unwrap().unwrap();
    assert_eq!(settings.mount, "team-a/transit");
    assert_eq!(settings.ca_file, Some(PathBuf::from("/run/ca.pem")));
    assert_eq!(settings.signing_delay_seconds, 0);
}

#[test]
fn wrong_settings_are_refused_with_their_name() {
    let cases: &[(&str, &str)] = &[
        (URL_SETTING, "http://openbao.example:8200"),
        (URL_SETTING, "https://openbao.example/?x=1"),
        (URL_SETTING, "ftp://openbao.example"),
        (MOUNT_SETTING, "transit/../sys"),
        (MOUNT_SETTING, "a//b"),
        (KEY_SETTING, "key?version=1"),
        (KEY_SETTING, "a/b"),
        (SIGNING_DELAY_SETTING, "86401"),
        (SIGNING_DELAY_SETTING, "-1"),
    ];
    for (name, value) in cases {
        let mut pairs = base_vars();
        pairs.push((name, value));
        let error = read(&pairs).unwrap_err();
        assert_eq!(error.name, *name, "{value}: {error}");
    }
    // http:// only with PORTITOR_ALLOW_HTTP
    let mut pairs = base_vars();
    pairs.push((URL_SETTING, "http://127.0.0.1:8200"));
    let settings = OpenBaoSettings::from_vars(vars(&pairs), true).unwrap();
    assert_eq!(settings.unwrap().url, "http://127.0.0.1:8200");
}

#[test]
fn an_openbao_setting_without_the_url_is_refused() {
    for name in [
        TOKEN_FILE_SETTING,
        CA_FILE_SETTING,
        MOUNT_SETTING,
        KEY_SETTING,
        SIGNING_DELAY_SETTING,
    ] {
        let error = read(&[(name, "x")]).unwrap_err();
        assert_eq!(error.name, name);
        assert!(error.problem.contains(URL_SETTING), "{error}");
    }
}

#[test]
fn the_key_is_in_a_file_or_in_openbao_never_both() {
    const KEY_FILE: &str = "PORTITOR_IDENTITY_KEY_FILE";
    let source = key_source(vars(&[(KEY_FILE, "/run/key.pem")]), KEY_FILE, false).unwrap();
    assert_eq!(source, KeySource::File(PathBuf::from("/run/key.pem")));
    let source = key_source(vars(&base_vars()), KEY_FILE, false).unwrap();
    assert!(matches!(source, KeySource::OpenBao(_)), "{source:?}");
    let mut both = base_vars();
    both.push((KEY_FILE, "/run/key.pem"));
    let error = key_source(vars(&both), KEY_FILE, false).unwrap_err();
    assert_eq!(error.name, KEY_FILE);
    assert!(error.problem.contains("must not be set with"), "{error}");
    let error = key_source(vars(&[]), KEY_FILE, false).unwrap_err();
    assert_eq!(error.name, KEY_FILE);
    assert!(error.problem.starts_with("required"), "{error}");
}

#[test]
fn openbao_2_7_3_answers_are_read() {
    let answer: ReadKeyAnswer = serde_json::from_str(READ_KEY_2_7_3).unwrap();
    let versions = live_versions(&answer.data).unwrap();
    assert_eq!(versions.min_signing, 1);
    let numbers: Vec<u64> = versions.live.iter().map(|v| v.number).collect();
    assert_eq!(numbers, vec![1, 2]);
    // 2026-12-01T19:46:18Z
    assert_eq!(versions.live[0].created, 1_796_154_378);
    assert!(matches!(versions.live[1].key, Jwk::EC { .. }));
    assert_ne!(versions.live[0].key, versions.live[1].key);
    // version 2 is 18 ms younger: with a delay of 300 s, version 1 signs
    // until 300 s after version 2 was made
    let now = 1_796_154_378 + 299;
    assert_eq!(versions.signing(now, 300).unwrap().number, 1);
    assert_eq!(versions.signing(now + 1, 300).unwrap().number, 2);
}

#[test]
fn a_key_of_another_type_or_with_a_missing_version_is_refused() {
    let mut answer: serde_json::Value = serde_json::from_str(READ_KEY_2_7_3).unwrap();
    answer["data"]["type"] = "ed25519".into();
    let data: ReadKeyAnswer = serde_json::from_value(answer.clone()).unwrap();
    let error = live_versions(&data.data).unwrap_err();
    assert!(
        matches!(&error, SignError::Failed(e) if e.contains("ecdsa-p256")),
        "{error}"
    );

    answer["data"]["type"] = "ecdsa-p256".into();
    answer["data"]["latest_version"] = 3.into();
    let data: ReadKeyAnswer = serde_json::from_value(answer.clone()).unwrap();
    let error = live_versions(&data.data).unwrap_err();
    assert!(
        matches!(&error, SignError::Failed(e) if e.contains("version 3")),
        "{error}"
    );

    // min_encryption_version above min_decryption_version: listed, but
    // only from it up may sign
    answer["data"]["latest_version"] = 2.into();
    answer["data"]["min_encryption_version"] = 2.into();
    let data: ReadKeyAnswer = serde_json::from_value(answer).unwrap();
    let versions = live_versions(&data.data).unwrap();
    assert_eq!(versions.live.len(), 2);
    assert_eq!(versions.min_signing, 2);
    assert_eq!(versions.signing(i64::MAX, 300).unwrap().number, 2);
}

#[test]
fn signatures_must_name_the_version_and_have_64_bytes() {
    let good = format!("vault:v2:{}", URL_SAFE_NO_PAD.encode([7u8; 64]));
    assert_eq!(signature_bytes(&good, 2).unwrap(), vec![7u8; 64]);
    assert!(signature_bytes(&good, 1).is_err());
    let short = format!("vault:v2:{}", URL_SAFE_NO_PAD.encode([7u8; 70]));
    assert!(signature_bytes(&short, 2).is_err());
    assert!(signature_bytes("vault:v2:not base64!", 2).is_err());
    // standard base64 with padding is not what jws marshaling gives
    let padded = format!("vault:v2:{}", STANDARD.encode([0xfbu8; 64]));
    assert!(signature_bytes(&padded, 2).is_err());
}

#[test]
fn only_a_temporary_failure_or_a_refused_token_is_unavailable() {
    let unavailable = [
        HttpError::NoAnswer("connection refused".to_owned()),
        HttpError::Status(503),
        HttpError::StatusWithBody(429, String::new()),
        HttpError::StatusWithBody(403, "permission denied".to_owned()),
        HttpError::Status(401),
    ];
    for error in unavailable {
        assert!(
            matches!(call_error("x", &error), SignError::Unavailable(_)),
            "{error}"
        );
    }
    let failed = [
        HttpError::StatusWithBody(400, "no such key version".to_owned()),
        HttpError::Status(404),
        HttpError::BadAnswer("too large".to_owned()),
        HttpError::NotSent("no CA certificates".to_owned()),
    ];
    for error in failed {
        assert!(
            matches!(call_error("x", &error), SignError::Failed(_)),
            "{error}"
        );
    }
}

#[test]
fn the_key_list_is_reused_for_at_most_a_quarter_of_the_delay() {
    let dir = TempDir::new("openbao-cache");
    let mut settings = OpenBaoSettings::from_vars(vars(&base_vars()), false)
        .unwrap()
        .unwrap();
    settings.token_file = dir.path().join("token");
    assert_eq!(key_list_cache_time(&settings), KEY_LIST_CACHE);
    let signer = OpenBaoSigner::new(DID, settings.clone(), Vec::new(), false).unwrap();
    assert_eq!(signer.transit.cache_time, KEY_LIST_CACHE);
    settings.signing_delay_seconds = 8;
    let signer = OpenBaoSigner::new(DID, settings.clone(), Vec::new(), false).unwrap();
    assert_eq!(signer.transit.cache_time, Duration::from_secs(2));
    settings.signing_delay_seconds = 0;
    let signer = OpenBaoSigner::new(DID, settings, Vec::new(), false).unwrap();
    assert_eq!(signer.transit.cache_time, Duration::ZERO);
}

#[test]
fn debug_never_shows_the_token() {
    let dir = TempDir::new("openbao-debug");
    let token_file = dir.write("token", TOKEN);
    let mut settings = OpenBaoSettings::from_vars(vars(&base_vars()), false)
        .unwrap()
        .unwrap();
    settings.token_file = token_file;
    let signer = OpenBaoSigner::new(DID, settings, Vec::new(), false).unwrap();
    let shown = format!("{signer:?}");
    assert!(shown.contains("portitor-identity"), "{shown}");
    assert!(!shown.contains(TOKEN), "{shown}");
}

/// A signer on `fake`, with the token `TOKEN` in a file of `dir`.
fn signer_on(fake: &FakeOpenBao, dir: &TempDir, retired: Vec<Jwk>) -> OpenBaoSigner {
    let token_file = dir.write("token", &format!("{TOKEN}\n"));
    OpenBaoSigner::new(DID, fake.settings(&token_file), retired, true).unwrap()
}

fn unsigned() -> Unsigned {
    Unsigned::new("JWT", &serde_json::json!({"iss": DID})).unwrap()
}

/// Signs, checks the signature with `expected` and returns the `kid`.
async fn sign_and_verify(signer: &OpenBaoSigner, expected: &Jwk) -> String {
    let jws = signer.sign(&unsigned()).await.unwrap();
    let parsed = portitor_dcp::Jws::parse(&jws).unwrap();
    parsed.verify(expected).unwrap();
    assert_eq!(parsed.alg(), portitor_dcp::Alg::ES256);
    parsed.kid().unwrap().to_owned()
}

#[tokio::test]
async fn a_new_version_is_listed_at_once_and_signs_after_the_delay() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("openbao-rotation");
    let signer = signer_on(&fake, &dir, Vec::new());
    let first = fake.public_key(1);
    let kid = sign_and_verify(&signer, &first).await;
    assert_eq!(kid, key_id(DID, &first));
    assert_eq!(check(&signer).await, Ok(()));

    // rotated in OpenBao: listed at once (newest first), the old version
    // still signs
    let second = fake.rotate(10);
    signer.transit.forget_versions();
    let keys = signer.keys().await.unwrap();
    assert_eq!(keys.listed, vec![second.clone(), first.clone()]);
    assert_eq!(keys.signing, first);
    assert_eq!(sign_and_verify(&signer, &first).await, key_id(DID, &first));

    // older than the delay (300 s): the new version signs
    fake.set_age(2, 300);
    signer.transit.forget_versions();
    assert_eq!(signing_kid(&signer).await.unwrap(), key_id(DID, &second));
    assert_eq!(
        sign_and_verify(&signer, &second).await,
        key_id(DID, &second)
    );
    // the old version is still listed until the operator raises
    // min_decryption_version
    assert_eq!(signer.keys().await.unwrap().listed.len(), 2);
    fake.set_min_decryption_version(2);
    signer.transit.forget_versions();
    assert_eq!(signer.keys().await.unwrap().listed, vec![second]);
}

#[tokio::test]
async fn the_key_list_is_cached_briefly() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("openbao-cached");
    let signer = signer_on(&fake, &dir, Vec::new());
    for _ in 0..5 {
        signer.keys().await.unwrap();
    }
    assert_eq!(fake.reads(), 1);
}

#[tokio::test]
async fn a_raised_minimum_version_is_followed_at_once() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("openbao-minimum");
    let signer = signer_on(&fake, &dir, Vec::new());
    let first = fake.public_key(1);
    let second = fake.rotate(10);
    signer.transit.forget_versions();
    assert_eq!(signer.keys().await.unwrap().signing, first);
    // raised while version 2 is new, and while the cached list still
    // says version 1 signs: OpenBao refuses version 1, the list is read
    // again, and version 2 signs
    fake.set_min_decryption_version(2);
    assert_eq!(
        sign_and_verify(&signer, &second).await,
        key_id(DID, &second)
    );
    assert_eq!(fake.reads(), 2);
}

#[tokio::test]
async fn a_new_token_in_the_file_is_used_at_once() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("openbao-token");
    let signer = signer_on(&fake, &dir, Vec::new());
    let first = fake.public_key(1);
    sign_and_verify(&signer, &first).await;

    // OpenBao now wants another token; the file still has the old one
    fake.set_token("test-only-token-2");
    let error = signer.sign(&unsigned()).await.unwrap_err();
    assert!(
        matches!(&error, SignError::Unavailable(e) if e.contains("403")),
        "{error}"
    );
    assert!(!error.to_string().contains(TOKEN), "{error}");
    // OpenBao Agent writes the new token
    let _ = dir.write("token", "test-only-token-2");
    sign_and_verify(&signer, &first).await;

    // a token file that is gone
    std::fs::remove_file(dir.path().join("token")).unwrap();
    let error = signer.sign(&unsigned()).await.unwrap_err();
    assert!(
        matches!(&error, SignError::Unavailable(e) if e.contains(TOKEN_FILE_SETTING)),
        "{error}"
    );
}

#[tokio::test]
async fn openbao_down_is_503_and_fails_the_readiness_check() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("openbao-down");
    let signer = Arc::new(signer_on(&fake, &dir, Vec::new()));
    let readiness = crate::health::key_signs(Arc::clone(&signer) as Arc<dyn KeySigner>);
    assert_eq!(readiness.check().await, Ok(()));

    // sealed: HTTP 503 from OpenBao
    fake.set_sealed(true);
    signer.transit.forget_versions();
    let error = signer.sign(&unsigned()).await.unwrap_err();
    assert!(matches!(error, SignError::Unavailable(_)), "{error}");
    let response = error_response("signing a token", &error);
    assert_eq!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    let reason = readiness.check().await.unwrap_err();
    assert!(reason.contains("not available"), "{reason}");
    assert!(signer.keys().await.is_err());

    // back: signs again
    fake.set_sealed(false);
    assert_eq!(readiness.check().await, Ok(()));

    // nothing listens at the address at all
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut settings = fake.settings(&dir.path().join("token"));
    settings.url = format!("http://{address}");
    let gone = OpenBaoSigner::new(DID, settings, Vec::new(), true).unwrap();
    let started = Instant::now();
    let error = gone.keys().await.unwrap_err();
    assert!(matches!(error, SignError::Unavailable(_)), "{error}");
    assert!(started.elapsed() <= CALL_TIMEOUT + Duration::from_secs(1));
}

#[tokio::test]
async fn retired_pem_keys_are_listed_but_never_sign() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("openbao-retired");
    let retired = SigningKey::generate().unwrap().public_jwk();
    let first = fake.public_key(1);
    // a retired file that holds an OpenBao version is listed once
    let signer = signer_on(&fake, &dir, vec![retired.clone(), first.clone()]);
    let keys = signer.keys().await.unwrap();
    assert_eq!(keys.signing, first);
    assert_eq!(keys.listed, vec![first.clone(), retired.clone()]);
    let retired_kid = key_id(DID, &retired);
    assert_eq!(
        crate::signer::listed_key(&signer, &retired_kid)
            .await
            .unwrap(),
        Some(retired)
    );
}

#[tokio::test]
async fn a_wrong_key_stops_the_start_and_openbao_down_does_not() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("openbao-start");
    let token_file = dir.write("token", TOKEN);
    let names = crate::signer::KeySettingNames {
        key_file: "PORTITOR_IDENTITY_KEY_FILE",
        retired_key_files: "PORTITOR_IDENTITY_RETIRED_KEY_FILES",
    };
    let source = KeySource::OpenBao(fake.settings(&token_file));
    let signer = crate::signer::from_source(&source, DID, names, &[], true)
        .await
        .unwrap();
    assert_eq!(signer.keys().await.unwrap().signing, fake.public_key(1));

    fake.set_sealed(true);
    let signer = crate::signer::from_source(&source, DID, names, &[], true).await;
    assert!(signer.is_ok(), "OpenBao down: the component starts");

    fake.set_sealed(false);
    fake.set_key_type("ed25519");
    let error = crate::signer::from_source(&source, DID, names, &[], true)
        .await
        .unwrap_err();
    assert!(error.starts_with(KEY_SETTING), "{error}");
    assert!(error.contains("ecdsa-p256"), "{error}");

    let mut settings = fake.settings(&token_file);
    settings.key = "missing".to_owned();
    let error = crate::signer::from_source(&KeySource::OpenBao(settings), DID, names, &[], true)
        .await
        .unwrap_err();
    assert!(error.contains("404"), "{error}");
}

/// `bundle build --openbao-key`: the key's name comes from the option,
/// `PORTITOR_OPENBAO_KEY` is not read; the issuer's bundle key is the
/// same `OpenBao` with another name.
#[test]
fn a_key_named_elsewhere_uses_the_same_settings() {
    let connection: Vec<(&str, &str)> = base_vars()
        .into_iter()
        .filter(|(name, _)| *name != KEY_SETTING)
        .collect();
    let settings = OpenBaoSettings::for_key(vars(&connection), false, "bundle", "--openbao-key")
        .unwrap()
        .unwrap();
    assert_eq!(settings.key, "bundle");
    assert_eq!(settings.url, "https://openbao.example:8200");
    let error =
        OpenBaoSettings::for_key(vars(&connection), false, "a/b", "--openbao-key").unwrap_err();
    assert_eq!(error.name, "--openbao-key");
    assert_eq!(
        OpenBaoSettings::for_key(vars(&[]), false, "bundle", "--openbao-key").unwrap(),
        None
    );

    let issuer = read(&base_vars()).unwrap().unwrap();
    let bundle = issuer
        .with_key("portitor-bundle", "PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY")
        .unwrap();
    assert_eq!(bundle.key, "portitor-bundle");
    assert_eq!(bundle.url, issuer.url);
    assert_eq!(bundle.mount, issuer.mount);
    let error = issuer
        .with_key("..", "PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY")
        .unwrap_err();
    assert_eq!(error.name, "PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY");
}

/// An `OpenBao` that takes the connection but never answers: reading
/// the keys and signing each give up after [`CALL_TIMEOUT`], as
/// [`SignError::Unavailable`], so a route answers 503 in time.
#[tokio::test]
async fn an_openbao_that_hangs_is_unavailable_after_the_call_timeout() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("openbao-hanging");
    let signer = signer_on(&fake, &dir, Vec::new());
    fake.set_hanging(true);
    let limit = CALL_TIMEOUT + Duration::from_secs(1);

    let started = Instant::now();
    let error = signer.keys().await.unwrap_err();
    assert!(matches!(error, SignError::Unavailable(_)), "{error}");
    assert!(started.elapsed() < limit, "{:?}", started.elapsed());

    let started = Instant::now();
    let error = signer.sign(&unsigned()).await.unwrap_err();
    assert!(matches!(error, SignError::Unavailable(_)), "{error}");
    assert!(started.elapsed() < limit, "{:?}", started.elapsed());

    // with the versions read already, the sign call itself hangs
    fake.set_hanging(false);
    let cached = signer_on(&fake, &dir, Vec::new());
    assert!(cached.keys().await.is_ok());
    fake.set_hanging(true);
    let started = Instant::now();
    let error = cached.sign(&unsigned()).await.unwrap_err();
    assert!(matches!(error, SignError::Unavailable(_)), "{error}");
    assert!(started.elapsed() < limit, "{:?}", started.elapsed());
}

/// A test fixture of `crates/portitor-runtime/tests/fixtures`.
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// `PORTITOR_OPENBAO_CA_FILE`: over HTTPS, `OpenBao`'s certificate is
/// checked against the CAs of that file, and only those. Another CA's
/// file is refused, and so is no file (the system's CAs, which do not
/// hold the test CA).
#[tokio::test]
async fn https_to_openbao_trusts_the_ca_file_and_only_it() {
    let chain = std::fs::read_to_string(fixture("test-only-openbao-server-cert.pem")).unwrap();
    let key = std::fs::read_to_string(fixture("test-only-openbao-server-key.pem")).unwrap();
    let fake = FakeOpenBao::start_tls(TOKEN, 86_400, &chain, &key).await;
    assert!(
        fake.url().starts_with("https://127.0.0.1:"),
        "{}",
        fake.url()
    );
    let dir = TempDir::new("openbao-tls");
    let token_file = dir.write("token", TOKEN);
    let signer_with = |ca_file: Option<PathBuf>| {
        let mut settings = fake.settings(&token_file);
        settings.ca_file = ca_file;
        // https only: PORTITOR_ALLOW_HTTP is off
        OpenBaoSigner::new(DID, settings, Vec::new(), false).unwrap()
    };

    let trusted = signer_with(Some(fixture("test-only-openbao-ca.pem")));
    assert_eq!(check(&trusted).await, Ok(()));
    assert_eq!(fake.signs(), 1);

    for (ca_file, case) in [
        (Some(fixture("test-only-other-ca.pem")), "another CA"),
        (None, "the system's CAs"),
    ] {
        let refused = signer_with(ca_file);
        let error = refused.keys().await.unwrap_err();
        assert!(
            matches!(error, SignError::Unavailable(_)),
            "{case}: {error}"
        );
    }
    assert_eq!(fake.reads(), 1, "only the trusted signer was answered");
}
