// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The participant's DID document (W3C `did:web`, "Create"): every
//! P-256 key its signer lists (the key that signs now, keys that signed
//! before, and a new key that does not sign yet; TD-05, ADR 0033) in
//! `authentication` (it signs presentations, DCP 5.4.3),
//! `assertionMethod` and `capabilityInvocation` (it signs self-issued
//! tokens, DCP 4.3), and the `CredentialService` entry (DCP 5.2) that
//! tells verifiers where to send presentation queries.
//!
//! The document is built for each request from the signer's keys, so a
//! new key version shows on every replica as soon as the signer knows it.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use portitor_dcp::{Jwk, Purpose};
use portitor_runtime::api_key::problem;
pub use portitor_runtime::did_document::{DID_CONTEXT, path};
use portitor_runtime::did_document::{OwnDocument, key_id};
use portitor_runtime::signer::SignError;
use serde_json::Value;

use crate::Identity;

/// The DID document of `did`, with the public `keys` and the credential
/// service at `credential_service_url`.
#[must_use]
pub fn build(did: &str, keys: &[Jwk], credential_service_url: &str) -> Value {
    portitor_runtime::did_document::build(&OwnDocument {
        did,
        keys,
        purposes: &[
            Purpose::Authentication,
            Purpose::AssertionMethod,
            Purpose::CapabilityInvocation,
        ],
        service_fragment: "credential-service",
        service_type: "CredentialService",
        service_url: credential_service_url,
    })
}

/// The DID document of `identity` now: its signer's keys, and `x5u` on
/// the key of its certificate chain, if any (ADR 0021).
///
/// # Errors
/// The signer's keys cannot be read.
pub async fn document(identity: &Identity) -> Result<Value, SignError> {
    let keys = identity.signer.keys().await?;
    let mut document = build(
        &identity.participant_id,
        &keys.listed,
        &identity.credential_service_url,
    );
    if let Some(chain) = &identity.certificate {
        let kid = key_id(&identity.participant_id, chain.key());
        let url = format!("{}{}", identity.public_base, crate::certificate::CHAIN_PATH);
        portitor_runtime::did_document::add_x5u(&mut document, &kid, &url);
    }
    Ok(document)
}

/// `GET` the DID document. HTTP 503 when the key store does not answer.
pub(crate) async fn serve(State(identity): State<Arc<Identity>>) -> Response {
    match document(&identity).await {
        Ok(document) => Json(document).into_response(),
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

    #[test]
    fn the_key_has_every_relationship() {
        let key = SigningKey::generate().unwrap().public_jwk();
        let did = "did:web:identity.example";
        let kid = key_id(did, &key);
        let json = build(did, &[key], "https://identity.example/cs");
        assert_eq!(json["@context"][0], DID_CONTEXT);
        let document: DidDocument = serde_json::from_value(json).unwrap();
        for purpose in [
            Purpose::Authentication,
            Purpose::AssertionMethod,
            Purpose::CapabilityInvocation,
        ] {
            assert_eq!(document.key_for(Some(&kid), purpose).unwrap().id, kid);
        }
        assert_eq!(
            document.credential_service(),
            Some("https://identity.example/cs")
        );
    }
}
