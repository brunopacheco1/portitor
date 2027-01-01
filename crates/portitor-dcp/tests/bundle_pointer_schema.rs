// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The bundle pointer's JSON Schema (`docs/schemas/bundle-pointer.schema.json`)
//! and the Rust type `portitor_dcp::bundle::Pointer` agree: example
//! pointers pass both, broken ones fail both.
#![allow(clippy::unwrap_used)]

use portitor_dcp::bundle::Pointer;
use serde_json::{Value, json};

const SCHEMA: &str = include_str!("../../../docs/schemas/bundle-pointer.schema.json");

fn validator() -> jsonschema::Validator {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

fn example() -> Value {
    json!({
        "version": "2026.12.0",
        "manifestSha256": "00000000000000000000000000000000000000000000000000000000000000af",
        "issued": "2026-12-06T12:00:00Z",
        "expires": "2026-12-13T12:00:00Z"
    })
}

/// `example` with `field` set to `value`, or taken out.
fn with(field: &str, value: Option<Value>) -> Value {
    let mut pointer = example();
    let fields = pointer.as_object_mut().unwrap();
    match value {
        Some(value) => fields.insert(field.to_owned(), value),
        None => fields.remove(field),
    };
    pointer
}

fn read(pointer: &Value) -> bool {
    Pointer::parse(pointer.to_string().as_bytes()).is_ok()
}

#[test]
fn good_pointers_pass_the_schema_and_the_rust_type() {
    let validator = validator();
    let written = Pointer::new("1", b"{}", 1_796_558_400, 90).unwrap();
    for pointer in [
        example(),
        serde_json::to_value(written).unwrap(),
        // a field of a later version
        with("later", Some(json!([1]))),
    ] {
        assert!(validator.is_valid(&pointer), "{pointer}");
        assert!(read(&pointer), "{pointer}");
    }
}

#[test]
fn broken_pointers_fail_the_schema_and_the_rust_type() {
    let validator = validator();
    let upper = "ABCDEF0000000000000000000000000000000000000000000000000000000000";
    let mut broken = vec![json!([]), json!("1")];
    for field in ["version", "manifestSha256", "issued", "expires"] {
        broken.push(with(field, None));
        broken.push(with(field, Some(json!(1))));
        broken.push(with(field, Some(json!(""))));
    }
    for (field, value) in [
        ("version", "latest"),
        ("version", "../x"),
        ("manifestSha256", upper),
        ("manifestSha256", "00"),
        ("issued", "2026-12-06"),
        ("issued", "2026-12-06T12:00:00+00:00"),
        ("expires", "2026-12-13T12:00:00.5Z"),
    ] {
        broken.push(with(field, Some(json!(value))));
    }
    for pointer in broken {
        assert!(!validator.is_valid(&pointer), "{pointer}");
        assert!(!read(&pointer), "{pointer}");
    }
    // what JSON Schema cannot say: only the Rust type refuses these
    for (field, value) in [
        ("issued", "2026-13-06T12:00:00Z"),
        ("expires", "2026-12-06T12:00:00Z"),
        ("expires", "2026-12-01T12:00:00Z"),
        ("expires", "2027-03-06T12:00:01Z"),
    ] {
        let pointer = with(field, Some(json!(value)));
        assert!(validator.is_valid(&pointer), "{pointer}");
        assert!(!read(&pointer), "{pointer}");
    }
}
