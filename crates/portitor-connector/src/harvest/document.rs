// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The two forms of the document that holds the provider's datasets
//! (ADR 0041, decisions 1 and 2):
//!
//! - a JSON array of DSP 2025-1 `Dataset` objects, without `@context`
//!   (the only form until 1.7);
//! - a JSON-LD object: a DSP 2025-1 `Catalog` whose `@context` is the DSP
//!   context alone, with the same objects in `dataset`.
//!
//! Pure: a [`super::DatasetSource`] reads the bytes. Only the document is
//! checked here, and a wrong one makes the run fail (the copy stays as it
//! was); each entry is checked on its own later (`check.rs`).

use portitor_dsp::CONTEXT;
use portitor_dsp::unique_keys::UniqueKeys;
use serde_json::{Map, Value};

/// How much of a wrong value or key an error shows, in characters: the
/// error is stored with the job, and the value can be as large as the
/// document.
const SHOWN_CHARACTERS: usize = 200;

/// The entries of a datasets document in either form, in its order.
///
/// An empty array means "no datasets". A `Catalog` without datasets is
/// refused, as it may be an answer that is not complete (ADR 0041,
/// decision 6).
///
/// # Errors
///
/// The text is not JSON, repeats a key ([`UniqueKeys`]), or is in neither
/// form; the error says which.
pub(super) fn read_entries(raw: &[u8]) -> Result<Vec<Value>, String> {
    match read_json(raw)? {
        Value::Array(entries) => Ok(entries),
        Value::Object(catalog) => entries_of_catalog(catalog),
        _ => Err("is neither a JSON array of datasets nor a DSP Catalog".to_owned()),
    }
}

/// The entries of a datasets document that must be a `Catalog`: what a URL
/// answers (ADR 0041, decision 2).
///
/// # Errors
///
/// As [`read_entries`], and for a JSON array.
pub(super) fn read_catalog(raw: &[u8]) -> Result<Vec<Value>, String> {
    match read_json(raw)? {
        Value::Object(catalog) => entries_of_catalog(catalog),
        _ => Err("is not a DSP Catalog".to_owned()),
    }
}

/// The document as JSON in which no object repeats a key.
fn read_json(raw: &[u8]) -> Result<Value, String> {
    match serde_json::from_slice::<UniqueKeys>(raw) {
        Ok(document) => Ok(document.0),
        Err(e) => Err(format!("cannot be read as JSON: {}", cut(&e.to_string()))),
    }
}

/// The entries of a DSP `Catalog`.
fn entries_of_catalog(mut catalog: Map<String, Value>) -> Result<Vec<Value>, String> {
    match catalog.get("@context") {
        Some(context) => check_context(context)?,
        None => {
            return Err(format!(
                "is a JSON object without @context; a Catalog needs the @context {CONTEXT}"
            ));
        }
    }
    check_type(catalog.get("@type"))?;
    // required by DSP 2025-1 (`catalog-schema.json`, `RootCatalog`). Their
    // values are not used: the connector serves its own
    for key in ["@id", "participantId"] {
        let text = catalog.get(key).and_then(Value::as_str).unwrap_or_default();
        if text.is_empty() {
            return Err(format!(
                "is a Catalog without {key}; DSP 2025-1 requires it, as a text"
            ));
        }
    }
    for key in catalog.keys() {
        check_key(key)?;
    }
    match catalog.remove("dataset") {
        Some(Value::Array(entries)) if !entries.is_empty() => {
            check_entry_contexts(&entries)?;
            check_some_id(&entries)?;
            Ok(entries)
        }
        Some(Value::Array(_)) | None => Err(
            "is a Catalog without datasets, which may be an answer that is not complete; \
             to offer no datasets, use a file with an empty JSON array"
                .to_owned(),
        ),
        Some(_) => Err("is a Catalog whose dataset is not a JSON array".to_owned()),
    }
}

/// The `@context` must be the DSP 2025-1 context URL alone: the text, or
/// a list with only that text. The entries are read in DSP's compact
/// form, and any other context could give their terms another meaning.
fn check_context(context: &Value) -> Result<(), String> {
    let only = match context.as_array().map(Vec::as_slice) {
        Some([only]) => only,
        _ => context,
    };
    if only.as_str() == Some(CONTEXT) {
        return Ok(());
    }
    Err(format!(
        "has the @context {}; only {CONTEXT}, alone, is supported",
        shown(context)
    ))
}

/// A dataset may repeat the DSP context (in JSON-LD any object may have
/// an `@context`); another one would be dropped later without a word, and
/// with it the meaning of its terms.
fn check_entry_contexts(entries: &[Value]) -> Result<(), String> {
    for (position, entry) in entries.iter().enumerate() {
        if let Some(context) = entry.get("@context") {
            check_context(context).map_err(|why| {
                format!("is a Catalog whose dataset at position {position} {why}")
            })?;
        }
    }
    Ok(())
}

/// At least one dataset must have an `@id` that can be read. Without any,
/// the run would find every stored dataset missing and withdraw them all:
/// a broken export, not a catalog that changed.
fn check_some_id(entries: &[Value]) -> Result<(), String> {
    for entry in entries {
        let id = entry.get("@id").and_then(Value::as_str).unwrap_or_default();
        if !id.is_empty() {
            return Ok(());
        }
    }
    Err("is a Catalog in which no dataset has an @id that can be read".to_owned())
}

/// The `@type` must be `Catalog`.
fn check_type(kind: Option<&Value>) -> Result<(), String> {
    match kind {
        Some(Value::String(name)) if name == "Catalog" => Ok(()),
        Some(other) => Err(format!("has the @type {}, not \"Catalog\"", shown(other))),
        None => Err("is a JSON object without @type; it must be \"Catalog\"".to_owned()),
    }
}

/// Refuses a key of the catalog that would change which datasets are
/// offered, or to whom, if it were left out without a word. Any other
/// property (`dct:title`, `service`, ...) describes the producer's catalog
/// and is not used.
fn check_key(key: &str) -> Result<(), String> {
    // what is wrong with the key; the spellings of a term are those of the
    // DSP context: the term, the prefixed name and the full IRI
    let why = match key {
        "@context" | "@id" | "@type" | "dataset" => return Ok(()),
        "catalog" | "dcat:catalog" | "http://www.w3.org/ns/dcat#catalog" => {
            "nested catalogs are not read; list every dataset in dataset"
        }
        "dcat:dataset" | "http://www.w3.org/ns/dcat#dataset" => "list every dataset in dataset",
        "hasPolicy" | "odrl:hasPolicy" | "http://www.w3.org/ns/odrl/2/hasPolicy" => {
            "DSP 2025-1 allows no offer on a Catalog; put it on each dataset"
        }
        // `portitor:source`, `portitor:accessPolicy`
        _ if key.starts_with("portitor:") => "it belongs on each dataset",
        // for example `@graph`, which may hold more datasets
        _ if key.starts_with('@') => "it is not supported",
        _ => return Ok(()),
    };
    Err(format!("is a Catalog with {}: {why}", cut(key)))
}

/// `value` as JSON, [`cut`].
fn shown(value: &Value) -> String {
    cut(&value.to_string())
}

/// The first [`SHOWN_CHARACTERS`] of `text`.
fn cut(text: &str) -> String {
    match text.char_indices().nth(SHOWN_CHARACTERS) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A catalog document with two entries.
    fn catalog() -> Value {
        json!({
            "@context": [CONTEXT],
            "@id": "urn:example:catalog",
            "@type": "Catalog",
            "participantId": "did:web:provider.example",
            "dataset": [{"@id": "a"}, 7]
        })
    }

    /// [`catalog`] with `key` set to `value`.
    fn catalog_with(key: &str, value: Value) -> Value {
        let mut document = catalog();
        document[key] = value;
        document
    }

    fn read(document: &Value) -> Result<Vec<Value>, String> {
        read_entries(document.to_string().as_bytes())
    }

    /// The error of `document`, which must hold `part`.
    fn assert_refused(document: &Value, part: &str) {
        let error = read(document).unwrap_err();
        assert!(error.contains(part), "{document}: {error}");
    }

    #[test]
    fn both_forms_give_the_same_entries() {
        let entries = vec![json!({"@id": "a"}), json!(7)];
        assert_eq!(read(&json!(entries)).unwrap(), entries);
        assert_eq!(read(&catalog()).unwrap(), entries);
        // the context as a text, not a list
        let text = catalog_with("@context", json!(CONTEXT));
        assert_eq!(read(&text).unwrap(), entries);
        // what describes the producer's catalog is not used
        let described = catalog_with("dct:title", json!("Our catalogue"));
        assert_eq!(read(&described).unwrap(), entries);
    }

    #[test]
    fn an_empty_array_means_no_datasets_and_an_empty_catalog_is_refused() {
        assert_eq!(read(&json!([])).unwrap(), Vec::<Value>::new());
        assert_refused(&catalog_with("dataset", json!([])), "without datasets");
        let mut missing = catalog();
        missing.as_object_mut().unwrap().remove("dataset");
        assert_refused(&missing, "without datasets");
        assert_refused(&catalog_with("dataset", json!({"@id": "a"})), "not a JSON");
        assert_refused(&catalog_with("dataset", Value::Null), "not a JSON array");
    }

    #[test]
    fn any_other_context_is_refused_by_name() {
        let other = "https://other.example/context.jsonld";
        for context in [
            json!(other),
            json!([other]),
            json!([CONTEXT, other]),
            json!([other, CONTEXT]),
            json!([CONTEXT, {"ex": other}]),
        ] {
            assert_refused(&catalog_with("@context", context), other);
        }
        for context in [json!([]), json!({}), json!([[CONTEXT]]), Value::Null] {
            assert_refused(&catalog_with("@context", context), "has the @context");
        }
        let mut missing = catalog();
        missing.as_object_mut().unwrap().remove("@context");
        assert_refused(&missing, "without @context");
    }

    #[test]
    fn a_catalog_in_which_no_dataset_has_an_id_is_refused() {
        for entries in [
            json!([null]),
            json!([{}, 7]),
            json!(["urn:a", "urn:b"]),
            json!([{"@id": ""}, {"@id": 7}, {"id": "a"}]),
        ] {
            assert_refused(&catalog_with("dataset", entries.clone()), "no dataset has");
            // the array is read as it always was
            assert_eq!(json!(read(&entries).unwrap()), entries);
        }
        // one is enough: the others are rejected one by one, as in the array
        let one = json!([null, {"@id": "a"}]);
        assert_eq!(read(&catalog_with("dataset", one)).unwrap().len(), 2);
    }

    #[test]
    fn a_dataset_may_only_repeat_the_dsp_context() {
        let other = "https://other.example/context.jsonld";
        let entry = |context: Value| json!([{"@id": "a"}, {"@id": "b", "@context": context}]);
        let same = entry(json!([CONTEXT]));
        assert_eq!(
            json!(read(&catalog_with("dataset", same.clone())).unwrap()),
            same
        );
        let mixed = entry(json!([CONTEXT, other]));
        let error = read(&catalog_with("dataset", mixed.clone())).unwrap_err();
        assert!(
            error.contains("position 1") && error.contains(other),
            "{error}"
        );
        // the array is read as it always was
        assert_eq!(json!(read(&mixed).unwrap()), mixed);
    }

    #[test]
    fn an_error_shows_only_the_start_of_a_long_value() {
        // `é` is two bytes: the cut is between characters
        let long = catalog_with("@context", json!("é".repeat(100_000)));
        let error = read(&long).unwrap_err();
        assert!(error.contains("éé...;"), "{error}");
        assert!(error.chars().count() < SHOWN_CHARACTERS + 200, "{error}");
        // the same for a long key, not supported or repeated
        let key = "é".repeat(100_000);
        let not_supported = catalog_with(&format!("@{key}"), json!(1)).to_string();
        let repeated = format!(r#"[{{"{key}": 1, "{key}": 2}}]"#);
        for text in [not_supported, repeated] {
            let error = read_entries(text.as_bytes()).unwrap_err();
            assert!(error.contains("éé..."), "{error}");
            assert!(error.chars().count() < SHOWN_CHARACTERS + 200, "{error}");
        }
    }

    #[test]
    fn a_document_that_is_not_a_dsp_catalog_is_refused() {
        for (key, value) in [
            ("@type", json!("Dataset")),
            ("@type", json!(["Catalog"])),
            ("@id", json!("")),
            ("@id", json!(7)),
            ("participantId", Value::Null),
        ] {
            assert_refused(&catalog_with(key, value), key);
        }
        for key in ["@type", "@id", "participantId"] {
            let mut missing = catalog();
            missing.as_object_mut().unwrap().remove(key);
            assert_refused(&missing, &format!("without {key}"));
        }
        for neither in [json!("x"), json!(1), Value::Null] {
            assert_refused(&neither, "neither");
        }
    }

    #[test]
    fn a_key_that_would_change_what_is_offered_is_refused() {
        for key in [
            "catalog",
            "dcat:catalog",
            "http://www.w3.org/ns/dcat#catalog",
            "dcat:dataset",
            "http://www.w3.org/ns/dcat#dataset",
            "@graph",
            "hasPolicy",
            "odrl:hasPolicy",
            "http://www.w3.org/ns/odrl/2/hasPolicy",
            "portitor:accessPolicy",
            "portitor:source",
        ] {
            assert_refused(&catalog_with(key, json!([])), key);
        }
        // the same word in another vocabulary is another property
        let schema_org = catalog_with("https://schema.org/dataset", json!([]));
        assert_eq!(read(&schema_org).unwrap().len(), 2);
    }

    #[test]
    fn a_text_that_is_not_json_or_repeats_a_key_is_refused() {
        for (text, part) in [
            ("", "cannot be read as JSON"),
            ("[1,", "cannot be read as JSON"),
            ("[1] 2", "cannot be read as JSON"),
            (r#"[{"@id": "a", "@id": "b"}]"#, "duplicate field `@id`"),
            (r#"{"dataset": [1], "dataset": [2]}"#, "duplicate field"),
        ] {
            let error = read_entries(text.as_bytes()).unwrap_err();
            assert!(error.contains(part), "{text}: {error}");
        }
    }
}
