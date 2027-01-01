// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The issuer's DID document (W3C `did:web`, "Create"): the P-256 key in
//! `assertionMethod` (it signs credentials and status lists) and
//! `capabilityInvocation` (it signs the self-issued tokens of deliveries
//! and offers, DCP 4.3), each retired public key in the same two
//! (`PORTITOR_ISSUER_RETIRED_KEY_FILES`, TD-05), and the `IssuerService`
//! entry (DCP v1.0.1, "Issuer Service Endpoint Discovery"). The bundle
//! key, if set, is its own entry ([`crate::bundles::add_bundle_key`]), and
//! so is the key of the pointer to the newest bundle
//! ([`crate::bundle_pointer::add_to_document`]).
//!
//! The document is built for each request from the signer's keys, so a
//! new key version of a key store (ADR 0033) shows on every replica as
//! soon as the signer knows it.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use portitor_dcp::{Jwk, Purpose};
use portitor_runtime::api_key::problem;
use portitor_runtime::did_document::OwnDocument;
pub use portitor_runtime::did_document::{DID_CONTEXT, path};
use portitor_runtime::signer::SignError;
use serde_json::Value;

use crate::Issuer;

/// The DID document of `did`, with the public `keys` (the key that
/// signs, then the retired keys that no longer sign), and the issuer
/// service at `issuer_service_url`.
#[must_use]
pub fn build(did: &str, keys: &[Jwk], issuer_service_url: &str) -> Value {
    portitor_runtime::did_document::build(&OwnDocument {
        did,
        keys,
        purposes: &[Purpose::AssertionMethod, Purpose::CapabilityInvocation],
        service_fragment: "issuer-service",
        service_type: "IssuerService",
        service_url: issuer_service_url,
    })
}

/// The DID document of `issuer` now: its signer's keys, and the bundle
/// key and the pointer key if set.
///
/// # Errors
/// The signer's keys cannot be read.
pub async fn document(issuer: &Issuer) -> Result<Value, SignError> {
    let keys = issuer.signer.keys().await?;
    let mut document = build(&issuer.did, &keys.listed, &issuer.document_service_url);
    let bundle_key = match &issuer.bundle_key {
        Some(bundle_key) => crate::bundles::public_key(bundle_key, &keys.listed).await?,
        None => None,
    };
    if let Some(bundle_key) = &bundle_key {
        crate::bundles::add_bundle_key(&mut document, &issuer.did, bundle_key);
    }
    // always, also when the bundle key was left out: a document without it
    // tells connectors that the authority uses no pointer (ADR 0043)
    if let Some(pointer_key) = &issuer.bundle_pointer_key {
        // the start checks it too, but may not know every key yet; the key
        // stays listed, and connectors refuse it
        if let Err(reason) =
            crate::bundle_pointer::check_own_key(pointer_key, bundle_key.as_ref(), &keys.listed)
        {
            tracing::error!(%reason, "connectors refuse the bundle pointer key");
        }
        crate::bundle_pointer::add_to_document(&mut document, &issuer.did, pointer_key);
    }
    Ok(document)
}

/// `GET` the DID document. HTTP 503 when the key store does not answer.
/// Caches are told to ask again each time: after a key change, an old copy
/// would hide the new key.
pub(crate) async fn serve(State(issuer): State<Arc<Issuer>>) -> Response {
    match document(&issuer).await {
        Ok(document) => crate::bundles::no_cache(Json(document).into_response()),
        Err(e) => {
            tracing::warn!(error = %e, "DID document not served");
            problem(StatusCode::SERVICE_UNAVAILABLE, "the keys cannot be read")
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use portitor_dcp::{DidDocument, SigningKey};
    use portitor_runtime::did_document::key_id;

    #[test]
    fn the_key_signs_credentials_and_tokens() {
        let key = SigningKey::generate().unwrap().public_jwk();
        let did = "did:web:issuer.example";
        let kid = key_id(did, &key);
        let json = build(did, &[key], "https://issuer.example/issuer");
        assert_eq!(json["@context"][0], DID_CONTEXT);
        let document: DidDocument = serde_json::from_value(json).unwrap();
        for purpose in [Purpose::AssertionMethod, Purpose::CapabilityInvocation] {
            assert_eq!(document.key_for(Some(&kid), purpose).unwrap().id, kid);
        }
        assert_eq!(
            document.service_url("IssuerService"),
            Some("https://issuer.example/issuer")
        );
    }
}
