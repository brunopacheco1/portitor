// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Tests of the signed pointer, `latest.jws` (`pointer.rs`).
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::*;
use crate::bundle::{JWS_TYPE, bundle_kid};

const AUTHORITY: &str = "did:web:authority.example";
/// 2026-12-06T12:00:00Z.
const NOW: u64 = 1_796_558_400;
const DAY: u64 = 86_400;

fn pointer() -> Pointer {
    Pointer::new("2026.12.0", b"{}", NOW, 7).unwrap()
}

#[test]
fn a_new_pointer_names_the_version_its_manifest_and_its_life() {
    let pointer = pointer();
    assert_eq!(
        serde_json::to_value(&pointer).unwrap(),
        json!({
            "version": "2026.12.0",
            "manifestSha256": sha256_hex(b"{}"),
            "issued": "2026-12-06T12:00:00Z",
            "expires": "2026-12-13T12:00:00Z"
        })
    );
    assert!(Pointer::new("1", b"{}", NOW, 1).is_ok());
    assert!(Pointer::new("1", b"{}", NOW, MAX_POINTER_DAYS).is_ok());
    for (version, days) in [
        ("1", 0),
        ("1", MAX_POINTER_DAYS + 1),
        ("latest", 7),
        ("a/b", 7),
    ] {
        assert!(
            Pointer::new(version, b"{}", NOW, days).is_err(),
            "{version}, {days}"
        );
    }
}

#[test]
fn a_pointer_is_read_back_only_from_its_key_and_authority() {
    let (key, other) = (
        SigningKey::generate().unwrap(),
        SigningKey::generate().unwrap(),
    );
    let jws = sign_pointer(&pointer(), &key, AUTHORITY).unwrap();
    assert!(jws.len() < MAX_POINTER_BYTES);
    assert_eq!(
        verify_pointer(&jws, &key.public_jwk(), AUTHORITY).unwrap(),
        pointer()
    );

    let answer = verify_pointer(&jws, &other.public_jwk(), AUTHORITY);
    assert_eq!(answer, Err(PointerError::Signature(Error::BadSignature)));
    let answer = verify_pointer(&jws, &key.public_jwk(), "did:web:other.example");
    assert!(
        matches!(answer, Err(PointerError::WrongSigner { .. })),
        "{answer:?}"
    );
}

/// A bundle signature, a token, or a pointer signed as the bundle key is
/// no pointer.
#[test]
fn another_kind_of_signature_is_no_pointer() {
    let key = SigningKey::generate().unwrap();
    let kid = pointer_kid(AUTHORITY);
    for (kid, typ) in [
        (kid.as_str(), JWS_TYPE),
        (kid.as_str(), "JWT"),
        (bundle_kid(AUTHORITY).as_str(), POINTER_JWS_TYPE),
        ("#bundle-pointer-key", POINTER_JWS_TYPE),
    ] {
        let jws = key.sign_json(kid, typ, &json!(pointer())).unwrap();
        let answer = verify_pointer(&jws, &key.public_jwk(), AUTHORITY);
        assert!(
            matches!(
                answer,
                Err(PointerError::WrongKind | PointerError::WrongSigner { .. })
            ),
            "{kid} {typ}: {answer:?}"
        );
    }
    for junk in ["", "a.b.c", &"x".repeat(MAX_POINTER_BYTES + 1)] {
        assert!(verify_pointer(junk, &key.public_jwk(), AUTHORITY).is_err());
    }
}

/// A later version may add a field; one this version knows may not be
/// given twice.
#[test]
fn an_unknown_field_is_ignored_and_a_repeated_one_refused() {
    let key = SigningKey::generate().unwrap();
    let mut extended = json!(pointer());
    extended["later"] = json!({"any": ["thing"]});
    let kid = pointer_kid(AUTHORITY);
    let jws = key.sign_json(&kid, POINTER_JWS_TYPE, &extended).unwrap();
    assert_eq!(
        verify_pointer(&jws, &key.public_jwk(), AUTHORITY).unwrap(),
        pointer()
    );

    let text = json!(pointer()).to_string();
    let twice = text.replacen('{', r#"{"version":"1","#, 1);
    assert!(Pointer::parse(text.as_bytes()).is_ok());
    assert!(Pointer::parse(twice.as_bytes()).is_err());
}

/// The size counts for a pointer that is right in every other way, and a
/// pointer that breaks a rule is never signed.
#[test]
fn a_pointer_too_large_is_not_read_and_a_broken_one_not_signed() {
    let key = SigningKey::generate().unwrap();
    let mut large = json!(pointer());
    large["later"] = json!("x".repeat(5_000));
    let kid = pointer_kid(AUTHORITY);
    let jws = key.sign_json(&kid, POINTER_JWS_TYPE, &large).unwrap();
    let answer = verify_pointer(&jws, &key.public_jwk(), AUTHORITY);
    assert!(
        matches!(&answer, Err(PointerError::Invalid(why)) if why.contains("larger than")),
        "{answer:?}"
    );

    let too_long = Pointer {
        expires: portitor_time::xsd_date_time(NOW + 91 * DAY),
        ..pointer()
    };
    assert!(sign_pointer(&too_long, &key, AUTHORITY).is_err());
}

#[test]
fn the_time_decides_whether_a_pointer_is_current() {
    let pointer = pointer();
    let expires = NOW + 7 * DAY;
    for (now, answer) in [
        (NOW, Validity::Current),
        // a clock that is behind by what is allowed
        (NOW - 60, Validity::Current),
        (expires, Validity::Current),
        (expires + 60, Validity::Current),
        (expires + 61, Validity::Expired),
        (u64::MAX, Validity::Expired),
    ] {
        assert_eq!(pointer.validity(now), Ok(answer), "{now}");
    }
    for now in [NOW - 61, 0] {
        let answer = pointer.validity(now);
        assert!(
            matches!(answer, Err(PointerError::FromTheFuture { .. })),
            "{now}"
        );
    }
}

/// A DID document of the authority with the pointer key as `method`, and
/// the members of `more`.
fn document(key: &Jwk, more: &Value) -> DidDocument {
    let mut document = json!({
        "id": AUTHORITY,
        "verificationMethod": [method(&pointer_kid(AUTHORITY), key)]
    });
    for (name, value) in more.as_object().unwrap() {
        document[name] = value.clone();
    }
    serde_json::from_value(document).unwrap()
}

fn method(id: &str, key: &Jwk) -> Value {
    json!({"id": id, "type": "JsonWebKey2020", "controller": AUTHORITY, "publicKeyJwk": key})
}

#[test]
fn the_pointer_key_is_found_by_its_id_without_a_relationship() {
    let key = SigningKey::generate().unwrap().public_jwk();
    let credential_key = SigningKey::generate().unwrap().public_jwk();
    let found = document(&key, &json!({}));
    assert_eq!(
        pointer_key_from_document(&found, AUTHORITY),
        PointerKey::Usable(&key)
    );
    // beside the other keys, and with a relative id
    let beside = json!({
        "verificationMethod": [method("#key-1", &credential_key),
            method("#bundle-pointer-key", &key)],
        "assertionMethod": ["#key-1"], "keyAgreement": ["#key-1"]
    });
    let found = document(&key, &beside);
    assert_eq!(
        pointer_key_from_document(&found, AUTHORITY),
        PointerKey::Usable(&key)
    );
    // nothing names it: the authority uses no pointer
    let without = json!({"verificationMethod": [method("#key-1", &key)],
        "assertionMethod": ["#key-1"]});
    let found = document(&key, &without);
    assert_eq!(
        pointer_key_from_document(&found, AUTHORITY),
        PointerKey::NotListed
    );
}

/// Every fault is "refused", never "not listed": that would send the
/// connector back to the unsigned `latest.json`.
#[test]
fn a_faulty_pointer_key_is_refused_and_never_looks_absent() {
    let key = SigningKey::generate().unwrap().public_jwk();
    let other = SigningKey::generate().unwrap().public_jwk();
    let rsa = json!({"kty": "RSA", "n": "AQAB", "e": "AQAB"});
    let kid = pointer_kid(AUTHORITY);
    let mut faults = Vec::new();
    for relationship in [
        "assertionMethod",
        "authentication",
        "capabilityInvocation",
        "capabilityDelegation",
        "keyAgreement",
    ] {
        faults.push(json!({relationship: [kid]}));
        faults.push(json!({relationship: ["#bundle-pointer-key"]}));
        // written in full there, and not under verificationMethod
        faults.push(json!({"verificationMethod": [], relationship: [method(&kid, &key)]}));
        // only named there
        faults.push(json!({"verificationMethod": [], relationship: [kid]}));
    }
    faults.push(json!({"verificationMethod": [method(&kid, &key), method(&kid, &other)]}));
    // the same key under another id, which may sign credentials
    faults.push(
        json!({"verificationMethod": [method(&kid, &key), method("#key-1", &key)],
        "assertionMethod": ["#key-1"]}),
    );
    for relationship in ["assertionMethod", "authentication", "capabilityInvocation"] {
        faults.push(json!({relationship: [method("#key-1", &key)]}));
    }
    // an id under another DID: an old host, missed in a document written
    // by hand
    let old = "did:web:old.example#bundle-pointer-key";
    faults.push(json!({"verificationMethod": [method(old, &key)]}));
    for relationship in ["assertionMethod", "keyAgreement"] {
        faults.push(json!({relationship: [old]}));
    }
    let mut not_p256 = method(&kid, &key);
    not_p256["publicKeyJwk"] = rsa;
    faults.push(json!({"verificationMethod": [not_p256]}));
    for fault in faults {
        let found = document(&key, &fault);
        let answer = pointer_key_from_document(&found, AUTHORITY);
        assert!(
            matches!(answer, PointerKey::Refused(_)),
            "{fault}: {answer:?}"
        );
    }
    // another DID's document
    let found = document(&key, &json!({}));
    let answer = pointer_key_from_document(&found, "did:web:other.example");
    assert!(matches!(answer, PointerKey::Refused(_)), "{answer:?}");
}

/// The same DID in another spelling (`%3a` for `%3A`) is not the key's id.
#[test]
fn a_pointer_key_under_another_spelling_of_the_did_is_refused() {
    let key = SigningKey::generate().unwrap().public_jwk();
    let authority = "did:web:authority.example%3A8443";
    let document: DidDocument = serde_json::from_value(json!({
        "id": authority,
        "verificationMethod": [method(
            "did:web:authority.example%3a8443#bundle-pointer-key", &key)]
    }))
    .unwrap();
    let answer = pointer_key_from_document(&document, authority);
    assert!(matches!(answer, PointerKey::Refused(_)), "{answer:?}");
}
