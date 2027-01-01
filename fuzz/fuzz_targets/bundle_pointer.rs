// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The signed pointer to the newest bundle, `latest.jws`
//! (`portitor_dcp::bundle::Pointer`, ADR 0043), and the check of a
//! `manifest.jws` against the current key. The input is used three ways:
//! as a junk JWS; as a payload; and, signed correctly, as a whole pointer,
//! so the checks after the signature are reached. Nothing may panic; junk
//! is never a pointer and never says that a version is trusted, or that it
//! is not; and a pointer that is taken keeps every rule.
#![no_main]

use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use portitor_dcp::SigningKey;
use portitor_dcp::bundle::{
    self, MAX_POINTER_BYTES, POINTER_JWS_TYPE, Pointer, SignatureRecheck, Validity,
};
use serde_json::value::RawValue;

const AUTHORITY: &str = "did:web:authority.example";

fn key() -> &'static SigningKey {
    static KEY: OnceLock<SigningKey> = OnceLock::new();
    KEY.get_or_init(|| SigningKey::generate().expect("key"))
}

/// A pointer that was taken: its rules hold, and its time decides.
fn check_taken(pointer: &Pointer) {
    assert!(bundle::check_version(&pointer.version).is_ok());
    assert_eq!(pointer.manifest_sha256.len(), 64);
    assert!(pointer.expires > pointer.issued);
    // before 1970 it was signed in the future; at the end of time it has
    // expired
    assert_eq!(pointer.validity(u64::MAX), Ok(Validity::Expired));
    let _ = pointer.validity(0);
}

fuzz_target!(|data: &[u8]| {
    let key = key();
    let jwk = key.public_jwk();
    let Ok(text) = std::str::from_utf8(data) else {
        assert!(Pointer::parse(data).is_err());
        return;
    };
    assert!(bundle::verify_pointer(text, &jwk, AUTHORITY).is_err());
    let answer = bundle::recheck_signature(text, &jwk, AUTHORITY, "");
    assert!(!matches!(answer, SignatureRecheck::Verifies));
    let parsed = Pointer::parse(data);
    if let Ok(pointer) = &parsed {
        check_taken(pointer);
    }
    // the payload as it is, signed by the pointer key
    let Ok(payload) = serde_json::from_str::<&RawValue>(text) else {
        return;
    };
    let kid = bundle::pointer_kid(AUTHORITY);
    let Ok(jws) = key.sign_json(&kid, POINTER_JWS_TYPE, &payload) else {
        return;
    };
    let taken = bundle::verify_pointer(&jws, &jwk, AUTHORITY);
    if jws.len() <= MAX_POINTER_BYTES {
        assert_eq!(taken.is_ok(), parsed.is_ok(), "{taken:?} {parsed:?}");
    } else {
        assert!(taken.is_err());
    }
});
