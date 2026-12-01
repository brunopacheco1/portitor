// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The presentation API (DCP v1.0.1, presentation protocol, section 5.4):
//! `POST <credential service>/presentations/query`.
//!
//! 1. What needs no fetch is checked first (F-06, ADR 0016 amended in
//!    1.4): the ID token's `aud` is this holder, and its `token` claim is
//!    an access token this component's STS signed, for that verifier,
//!    not expired ([`AccessToken::verify`]). A caller without one never
//!    makes the component fetch a DID document of its choice.
//! 2. Only then is the caller's DID resolved and its self-issued ID token
//!    checked (`caller.rs`).
//! 3. The query must ask by `scope`; presentation definitions are not
//!    supported (ADR 0015).
//! 4. The answer holds the credentials the scopes asked for **and** the
//!    access token allows (DCP 5.4.1.2: asking for more is not an error,
//!    the answer just holds less), not expired, and not found revoked or
//!    suspended by the last status check (TD-20, [`crate::status_check`]),
//!    as one presentation per profile (DCP "Homogeneity requirement").
//!
//! A scope by type `T` covers a credential whose `type` holds `T`, or
//! holds `gx:T` while its `@context` names a Gaia-X context (ADR 0021,
//! "Credential types and scopes"): the scope type
//! `ParticipantComplianceCredential` covers a
//! `gx:ParticipantComplianceCredential`.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use portitor_dcp::Claims;
use portitor_dcp::credential::{Credential, Profile};
use portitor_dcp::gaiax::{contexts, matches_scope_type};
use portitor_dcp::holder::{AccessToken, TokenFrame, presentation_to_sign};
use portitor_dcp::message::{PresentationQueryMessage, PresentationResponseMessage, QueryError};
use portitor_dcp::scope::Scope;
use portitor_runtime::api_key::problem;
use portitor_runtime::signer::{PublicKeys, SignError, error_response};
use portitor_runtime::system::{new_uuid, now_secs};

use crate::caller::{authenticate_if, refused};
use crate::store::StoredCredential;
use crate::{Identity, LEEWAY, TOKEN_SECONDS};

/// `POST /presentations/query`.
pub(crate) async fn query(
    State(identity): State<Arc<Identity>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = now_secs();
    // our own keys, which signed the access token
    let own_keys = match identity.signer.keys().await {
        Ok(keys) => keys,
        Err(e) => return error_response("reading the keys", &e),
    };
    // the access token is checked on the claims before the DID is
    // resolved (F-06): `admit` only says yes or no
    let admit = |claimed: &Claims| match access_before_resolving(&identity, &own_keys, claimed, now)
    {
        Ok(_) => true,
        Err(reason) => {
            tracing::info!(
                reason,
                "presentation query refused before resolving the caller"
            );
            false
        }
    };
    let caller = match authenticate_if(&identity, &headers, admit).await {
        Ok(claims) => claims,
        Err(response) => return response,
    };
    // the same check again, now on the verified claims, gives the access
    // token for the answer (one more signature check, nothing fetched)
    let access = match access_before_resolving(&identity, &own_keys, &caller, now) {
        Ok(access) => access,
        Err(reason) => {
            tracing::info!(reason, "presentation query refused");
            return refused("no access token");
        }
    };
    let message: PresentationQueryMessage = match serde_json::from_slice(&body) {
        Ok(message) => message,
        Err(e) => return problem(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    let asked = match asked_scopes(&identity, &message) {
        Ok(scopes) => scopes,
        Err((status, reason)) => return problem(status, &reason),
    };
    let allowed = granted(&asked, &identity, &access);
    let credentials = match identity.store.credentials() {
        Ok(credentials) => credentials,
        Err(e) => {
            tracing::error!(error = %e, "cannot read credentials");
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "internal error");
        }
    };
    let shown = visible(&credentials, &allowed, now);
    match presentations(&identity, &caller.sub, &shown, now).await {
        Ok(jwts) => {
            tracing::info!(verifier = %caller.sub, credentials = shown.len(), "presentation sent");
            Json(PresentationResponseMessage::with_jwts(jwts)).into_response()
        }
        Err(e) => error_response("signing a presentation", &e),
    }
}

/// The access token in the ID token whose claims are `claimed`, checked
/// with what needs no fetch: the ID token is for this holder (`aud`), and
/// its `token` claim is an access token our STS signed for the caller
/// (`sub`), not expired. It is called twice: first on claims not verified
/// yet, before the caller's DID is resolved, and again on the verified
/// claims, which binds the access token to the `sub` that check confirms.
fn access_before_resolving(
    identity: &Identity,
    own_keys: &PublicKeys,
    claimed: &Claims,
    now: u64,
) -> Result<AccessToken, String> {
    if claimed.aud != identity.participant_id {
        return Err("the ID token is for another audience".to_owned());
    }
    let Some(token) = claimed.token.as_deref() else {
        return Err("no access token in the ID token".to_owned());
    };
    // the signing key, or an older key still listed (TD-05)
    let public_key = identity
        .own_key_for(own_keys, token)
        .map_err(|e| format!("access token: {e}"))?;
    AccessToken::verify(
        token,
        &public_key,
        &identity.participant_id,
        &claimed.sub,
        now,
        LEEWAY,
    )
    .map_err(|e| e.to_string())
}

/// The scopes the query asks for, parsed. 400 for a query DCP calls
/// invalid (DCP 5.4.1), 501 for a presentation definition, which
/// Portitor does not support (DCP 5.4.1.1).
fn asked_scopes(
    identity: &Identity,
    message: &PresentationQueryMessage,
) -> Result<Vec<Scope>, (StatusCode, String)> {
    let texts = match message.scopes() {
        Ok(texts) => texts,
        Err(e @ QueryError::DefinitionNotSupported) => {
            return Err((StatusCode::NOT_IMPLEMENTED, e.to_string()));
        }
        Err(e) => return Err((StatusCode::BAD_REQUEST, e.to_string())),
    };
    let aliases = identity.type_aliases();
    let mut scopes = Vec::new();
    for text in texts {
        match Scope::parse(text, &aliases) {
            Ok(scope) => scopes.push(scope),
            Err(e) => return Err((StatusCode::BAD_REQUEST, e.to_string())),
        }
    }
    Ok(scopes)
}

/// The asked scopes that the access token allows too.
fn granted(asked: &[Scope], identity: &Identity, access: &AccessToken) -> Vec<Scope> {
    let aliases = identity.type_aliases();
    let allowed: Vec<Scope> = access
        .scopes()
        .filter_map(|text| Scope::parse(text, &aliases).ok())
        .collect();
    asked
        .iter()
        .filter(|scope| allowed.contains(scope))
        .cloned()
        .collect()
}

/// The credentials that a scope in `allowed` covers, that have not
/// expired at `now`, and that the last status check did not find revoked
/// or suspended (TD-20; `crate::status_check`). A credential never
/// checked, or whose lists could not be read, is shown.
fn visible<'a>(
    credentials: &'a [StoredCredential],
    allowed: &[Scope],
    now: u64,
) -> Vec<&'a StoredCredential> {
    let now = i64::try_from(now).unwrap_or(i64::MAX);
    let mut shown = Vec::new();
    for credential in credentials {
        let expired = credential.expires_at.is_some_and(|until| until <= now);
        let withdrawn = match credential.last_status_check {
            Some(checked) => !checked.state.is_presented(),
            None => false,
        };
        let contexts = contexts_of(credential);
        let covered = allowed
            .iter()
            .any(|scope| covers(scope, credential, &contexts));
        if covered && !expired && !withdrawn {
            shown.push(credential);
        }
    }
    shown
}

/// Whether `scope` covers `credential`, whose JSON-LD contexts are
/// `contexts`: by id, or by type with the Gaia-X rule of
/// [`matches_scope_type`].
fn covers(scope: &Scope, credential: &StoredCredential, contexts: &[String]) -> bool {
    match scope {
        Scope::ByType {
            credential_type, ..
        } => matches_scope_type(&credential.types, contexts, credential_type),
        Scope::ById(_) => scope.allows(Some(&credential.id), &[]),
    }
}

/// The `@context` entries of a stored credential's JWT payload. For a VC
/// 1.1 JWT (contexts inside its `vc` claim) and a JWT that cannot be
/// read, none: such a credential matches by its plain types only.
fn contexts_of(credential: &StoredCredential) -> Vec<String> {
    match Credential::parse(&credential.jwt).and_then(|read| read.payload()) {
        Ok(payload) => contexts(&payload),
        Err(_) => Vec::new(),
    }
}

/// One signed presentation per profile that has credentials to show.
async fn presentations(
    identity: &Identity,
    verifier: &str,
    shown: &[&StoredCredential],
    now: u64,
) -> Result<Vec<String>, SignError> {
    let mut jwts = Vec::new();
    for profile in [Profile::Vc11, Profile::Vc20] {
        let of_profile: Vec<&str> = shown
            .iter()
            .filter(|credential| credential.profile == profile)
            .map(|credential| credential.jwt.as_str())
            .collect();
        if of_profile.is_empty() {
            continue;
        }
        let frame = TokenFrame {
            audience: verifier,
            jti: &new_uuid(),
            issued_at: now,
            expires_at: now + TOKEN_SECONDS,
        };
        let unsigned = presentation_to_sign(&identity.participant_id, frame, profile, &of_profile)
            .map_err(|e| SignError::Failed(e.to_string()))?;
        jwts.push(identity.sign(&unsigned).await?);
    }
    Ok(jwts)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn held(id: &str, kind: &str, expires_at: Option<i64>) -> StoredCredential {
        StoredCredential {
            id: id.to_owned(),
            issuer: "did:web:issuer.example".to_owned(),
            types: vec!["VerifiableCredential".to_owned(), kind.to_owned()],
            profile: Profile::Vc11,
            expires_at,
            holder_pid: "h-1".to_owned(),
            jwt: "a.b.c".to_owned(),
            last_status_check: None,
        }
    }

    #[test]
    fn only_covered_and_unexpired_credentials_are_shown() {
        let now = 1_000;
        let credentials = [
            held("no-end", "MembershipCredential", None),
            held("later", "MembershipCredential", Some(1_001)),
            held("ends-now", "MembershipCredential", Some(1_000)),
            held("ended", "MembershipCredential", Some(999)),
            held("other-type", "SensitiveDataCredential", Some(2_000)),
        ];
        let allowed =
            [Scope::parse("org.eclipse.dspace.dcp.vc.type:MembershipCredential", &[]).unwrap()];
        let shown: Vec<&str> = visible(&credentials, &allowed, now)
            .iter()
            .map(|credential| credential.id.as_str())
            .collect();
        assert_eq!(shown, ["no-end", "later"]);
        assert!(
            visible(&credentials, &[], now).is_empty(),
            "no scope, nothing"
        );
    }

    /// TD-20: a credential the last status check found revoked or
    /// suspended is left out; one never checked, or found valid, is shown.
    #[test]
    fn revoked_and_suspended_credentials_are_not_shown() {
        use crate::store::{CheckedStatus, HeldStatus};
        let checked = |id: &str, state: HeldStatus| StoredCredential {
            last_status_check: Some(CheckedStatus {
                state,
                checked_at: 900,
            }),
            ..held(id, "MembershipCredential", None)
        };
        let credentials = [
            held("never-checked", "MembershipCredential", None),
            checked("valid", HeldStatus::Valid),
            checked("revoked", HeldStatus::Revoked),
            checked("suspended", HeldStatus::Suspended),
        ];
        let allowed =
            [Scope::parse("org.eclipse.dspace.dcp.vc.type:MembershipCredential", &[]).unwrap()];
        let shown: Vec<&str> = visible(&credentials, &allowed, 1_000)
            .iter()
            .map(|credential| credential.id.as_str())
            .collect();
        assert_eq!(shown, ["never-checked", "valid"]);
    }

    #[test]
    fn gaiax_types_are_named_without_their_prefix() {
        let key = portitor_dcp::SigningKey::generate().unwrap();
        let payload = serde_json::json!({
            "@context": ["https://www.w3.org/ns/credentials/v2", "https://w3id.org/gaia-x/development#"],
            "type": ["VerifiableCredential", "gx:ParticipantComplianceCredential"],
            "issuer": "did:web:compliance.example",
            "credentialSubject": {"id": "https://p.example/credentials/gaiax/compliance#cs"}
        });
        let compliance = StoredCredential {
            types: vec![
                "VerifiableCredential".to_owned(),
                "gx:ParticipantComplianceCredential".to_owned(),
            ],
            profile: Profile::Vc20,
            jwt: key.sign_json("#k", "vc+jwt", &payload).unwrap(),
            ..held("compliance", "unused", None)
        };
        // the same types without a Gaia-X context: no match without the prefix
        let mut plain = payload.clone();
        plain["@context"] = serde_json::json!(["https://www.w3.org/ns/credentials/v2"]);
        let elsewhere = StoredCredential {
            id: "elsewhere".to_owned(),
            jwt: key.sign_json("#k", "vc+jwt", &plain).unwrap(),
            ..compliance.clone()
        };
        let credentials = [
            compliance,
            elsewhere,
            held("m", "MembershipCredential", None),
        ];
        let shown = |scope: &str| -> Vec<String> {
            let allowed = [Scope::parse(scope, &[]).unwrap()];
            visible(&credentials, &allowed, 1_000)
                .iter()
                .map(|credential| credential.id.clone())
                .collect()
        };
        assert_eq!(
            shown("org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential"),
            ["compliance"]
        );
        assert_eq!(
            shown("org.eclipse.dspace.dcp.vc.type:MembershipCredential"),
            ["m"],
            "plain types as before"
        );
    }
}
