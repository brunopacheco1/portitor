// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Deciding a credential request and issuing it (ADR 0018, "Who gets a
//! credential", amended during the 0.6 review):
//!
//! - only registered participants get this far: the issuer service
//!   answers 401 to anyone else (`requests`); a participant deleted after
//!   its request was taken ends `REJECTED`;
//! - a request for an id that is not in the issuer metadata ends
//!   `REJECTED` (DCP 6.4: each id "MUST be one of the `id` values" of the
//!   metadata);
//! - a request that would give the holder more than
//!   `PORTITOR_ISSUER_MAX_ACTIVE_PER_HOLDER` credentials of one
//!   definition that are neither revoked nor expired ends `REJECTED`, and
//!   so does one whose status list is full;
//! - otherwise every asked credential is signed, the request ends
//!   `ISSUED`, and one `CredentialMessage` with all of them goes into the
//!   outbox (DCP 6.5: the status covers the whole request).
//!
//! A rejection is not delivered: DCP sends credentials to the holder "if
//! the request is approved" (issuance flow, step 7); the holder reads the
//! outcome from the request status API (DCP 6.8). So the issuer never
//! calls a DID the authority did not register.
//!
//! Issuing takes three steps, so that nothing is signed inside a store
//! transaction (the key may be in a key store that answers slowly, ADR
//! 0033; Eclipse EDC's `IssuanceProcessManagerImpl` signs outside its
//! transactions too):
//!
//! 1. the store reserves the request for this try, for
//!    [`reservation_seconds`] (longer for more credentials), and holds
//!    one status list position per credential
//!    ([`crate::store::IssuerStore::reserve_issue`]);
//! 2. the credentials are signed, outside any transaction;
//! 3. the store writes them and marks the request `ISSUED`, only if this
//!    try still holds the reservation (compare-and-swap,
//!    [`crate::store::IssuerStore::complete_issue`]).
//!
//! When signing fails, the reservation is released: nothing is written,
//! and the request stays `RECEIVED` for the next round of the outbox.
//! When the process stops between the steps, the reservation ends at its
//! time; the next round, on any replica, reserves the request again with
//! new positions and frees the old ones. Two replicas that decide one
//! request at once: one reserves it, the other finds it reserved and
//! leaves it, as for a request decided already.

use portitor_dcp::issuance::{
    NewCredential, SignedCredential, StatusSlot, credential_message, credential_to_sign,
};
use portitor_dcp::message::RequestStatus;
use portitor_runtime::leases::LEASE_SECONDS;
use portitor_runtime::signer::SignError;
use portitor_runtime::signer::openbao::LONGEST_SIGN;
use portitor_runtime::system::{new_uuid, now_secs};
use serde_json::{Map, Value};

use crate::Issuer;
use crate::definitions::Definition;
use crate::status_lists;
use crate::store::{
    CredentialRequest, IssueOutcome, IssueRules, IssuedCredential, Lease, Participant, Planned,
    Reservation, SignedRequest,
};

/// How long a try holds the request it reserved, in seconds, besides
/// signing: every lease's length (`portitor_runtime::leases`), for the
/// store's calls. Each credential to sign adds [`LONGEST_SIGN`]
/// ([`reservation_seconds`]).
pub const RESERVATION_SECONDS: u64 = LEASE_SECONDS;

/// How long a try holds a request with `credentials` credentials to
/// sign, in seconds: [`RESERVATION_SECONDS`], plus the longest one
/// signature may take with a key store ([`LONGEST_SIGN`]) for each
/// credential. So a try whose calls keep to their time limits still
/// holds the reservation when it writes, and no other replica reserves
/// the request and signs it a second time meanwhile. (A try that loses
/// it anyway writes nothing, [`IssueOutcome::NotReceived`], and says so
/// in the log.)
#[must_use]
pub fn reservation_seconds(credentials: usize) -> u64 {
    let count = u64::try_from(credentials).unwrap_or(u64::MAX);
    RESERVATION_SECONDS.saturating_add(count.saturating_mul(LONGEST_SIGN.as_secs()))
}

/// Seconds in a day.
const DAY: u64 = 86_400;

/// Decides the request `issuer_pid` if it is still `RECEIVED`, then wakes
/// the outbox. Errors are logged; the request then stays `RECEIVED` and
/// the outbox decides it again on its next round ([`decide_waiting`]).
pub async fn decide(issuer: &Issuer, issuer_pid: &str) {
    decide_and_log(issuer, issuer_pid).await;
}

/// Whether the key store could be used while deciding a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyStore {
    /// It signed, or nothing needed signing.
    Usable,
    /// It did not answer ([`SignError::Unavailable`]).
    Unavailable,
}

/// [`decide`], saying whether the key store did not answer.
async fn decide_and_log(issuer: &Issuer, issuer_pid: &str) -> KeyStore {
    match try_decide(issuer, issuer_pid).await {
        Ok(Decision::Issued(count)) => {
            tracing::info!(issuer_pid, count, "credentials issued");
            issuer.outbox.notify_one();
        }
        Ok(Decision::Rejected(reason)) => {
            tracing::info!(issuer_pid, reason, "credential request rejected");
        }
        Ok(Decision::Unchanged) => {}
        // the key store does not answer: tried again on the next round
        Err(DecideError::Sign(SignError::Unavailable(error))) => {
            tracing::warn!(issuer_pid, %error, "credential request not decided yet");
            return KeyStore::Unavailable;
        }
        Err(error) => tracing::error!(issuer_pid, %error, "credential request not decided"),
    }
    KeyStore::Usable
}

/// Decides every request still `RECEIVED`: after a restart, and on each
/// round of the outbox, for a decision that failed.
///
/// Each request is decided on its own ([`decide_guarded`]): a panic in
/// one decision does not keep the others, or the deliveries the outbox
/// sends after this, from happening. A request another replica has
/// reserved is left to it.
///
/// The round stops at the first request that the key store could not
/// sign: the next ones would each wait for it too (up to
/// [`LONGEST_SIGN`]), one after the other, and hold up the deliveries.
/// They stay `RECEIVED`, and the next round tries again.
pub async fn decide_waiting(issuer: &Issuer) {
    let waiting = match issuer.store.received_requests() {
        Ok(waiting) => waiting,
        Err(error) => {
            tracing::error!(%error, "cannot read the waiting credential requests");
            return;
        }
    };
    let mut left = waiting.len();
    for issuer_pid in waiting {
        left -= 1;
        if decide_guarded(issuer, &issuer_pid).await == KeyStore::Unavailable {
            if left > 0 {
                tracing::warn!(
                    left,
                    "the key store does not answer; the other waiting credential requests \
                     are decided on the next round"
                );
            }
            return;
        }
    }
}

/// [`decide`], with a panic in it (a bug) logged and counted
/// (`portitor.task.panicked`, task `credential_decision`) instead of
/// ending the outbox.
///
/// There is no state for "the decision panicked": the request stays
/// `RECEIVED`, the store's transaction is rolled back (a reservation
/// already made ends at its time), and the next round of the outbox
/// tries it again. A request that panics every time is therefore logged
/// and counted on every round until the bug is fixed; the other requests
/// are not held up by it.
async fn decide_guarded(issuer: &Issuer, issuer_pid: &str) -> KeyStore {
    let deciding = decide_and_log(issuer, issuer_pid);
    match portitor_runtime::panics::catch_panic(deciding).await {
        Ok(key_store) => key_store,
        Err(_panicked) => {
            tracing::error!(
                task = "credential_decision",
                issuer_pid,
                "deciding this credential request panicked; it stays RECEIVED and is tried again"
            );
            portitor_runtime::telemetry::metrics::task_panicked("credential_decision");
            KeyStore::Usable
        }
    }
}

/// Why a request could not be decided now; it stays `RECEIVED`.
#[derive(Debug, thiserror::Error)]
enum DecideError {
    /// The store failed.
    #[error("{0}")]
    Store(String),
    /// Signing failed, or the key store does not answer.
    #[error(transparent)]
    Sign(#[from] SignError),
}

/// What [`try_decide`] did with a request, for the log. (The store's
/// [`IssueOutcome`] is what its `issue` step did; a rejection can also
/// come before that step.)
enum Decision {
    /// Issued this many credentials.
    Issued(usize),
    /// Rejected, for this reason.
    Rejected(String),
    /// Nothing: the request is unknown or was decided already.
    Unchanged,
}

/// The store's error, as a [`DecideError`].
fn stored<T>(result: Result<T, crate::store::StoreError>) -> Result<T, DecideError> {
    result.map_err(|e| DecideError::Store(e.to_string()))
}

/// Decides the request `issuer_pid`, as the module documentation says:
/// rejects it, or issues it in three steps (reserve, sign, write). A
/// request that is unknown, decided already or reserved by another try
/// is left as it is ([`Decision::Unchanged`]).
///
/// # Errors
/// The store fails, or signing does; the request then stays `RECEIVED`
/// (a reservation made is released, or ends at its time).
async fn try_decide(issuer: &Issuer, issuer_pid: &str) -> Result<Decision, DecideError> {
    let store = &issuer.store;
    let Some(request) = stored(store.request(issuer_pid))? else {
        return Ok(Decision::Unchanged);
    };
    if request.status != RequestStatus::Received {
        return Ok(Decision::Unchanged);
    }
    let Some(participant) = stored(store.participant(&request.holder_did))? else {
        return reject(issuer, issuer_pid, "the holder is no longer registered");
    };
    let definitions = match asked_definitions(&issuer.definitions, &request.credential_ids) {
        Ok(definitions) => definitions,
        Err(reason) => return reject(issuer, issuer_pid, &reason),
    };
    let mut planned = Vec::new();
    for definition in &definitions {
        planned.push(Planned {
            definition_id: definition.id.clone(),
            profile: definition.profile,
        });
    }
    let rules = IssueRules {
        max_active_per_holder: issuer.max_active_per_holder,
        now: now_secs(),
    };
    // 1. reserve: this try's own id, so that a late try of this process
    // cannot complete a reservation it no longer holds
    let reservation = Lease {
        owner: format!("{}:{}", issuer.process_id, new_uuid()),
        until: rules
            .now
            .saturating_add(reservation_seconds(definitions.len())),
    };
    let reserved = stored(store.reserve_issue(issuer_pid, &planned, rules, &reservation))?;
    let positions = match reserved {
        Reservation::Reserved(positions) => positions,
        Reservation::NotReceived => return Ok(Decision::Unchanged),
        Reservation::LimitReached(definition_id) => {
            return reject(issuer, issuer_pid, &limit_reason(&definition_id));
        }
        Reservation::ListFull(profile) => {
            let reason = format!("the {} status list is full", profile.alias());
            return reject(issuer, issuer_pid, &reason);
        }
    };
    // 2. sign, outside any transaction
    let owner = reservation.owner.as_str();
    let signed = sign_all(
        issuer,
        &request,
        &participant,
        &definitions,
        &positions,
        rules.now,
    )
    .await;
    let signed = match signed {
        Ok(signed) => signed,
        Err(error) => {
            // a failed signing writes nothing: the positions are freed
            // now (or, if this fails too, when the reservation ends)
            if let Err(release_error) = store.release_issue(issuer_pid, owner) {
                tracing::warn!(issuer_pid, error = %release_error, "reservation not released; it ends at its time");
            }
            return Err(DecideError::Sign(error));
        }
    };
    // 3. write, if this try still holds the reservation
    let outcome = stored(store.complete_issue(issuer_pid, owner, &planned, rules, &signed))?;
    match outcome {
        IssueOutcome::Issued => Ok(Decision::Issued(planned.len())),
        IssueOutcome::NotReceived => {
            // signed for nothing: the reservation ended and another try
            // took the request over, or it was decided meanwhile
            tracing::warn!(
                issuer_pid,
                "credentials signed but not written: this try no longer holds the request \
                 (its reservation ended, or the request was decided meanwhile)"
            );
            Ok(Decision::Unchanged)
        }
        IssueOutcome::LimitReached(definition_id) => {
            reject(issuer, issuer_pid, &limit_reason(&definition_id))
        }
    }
}

/// Why a request over the holder's limit is rejected.
fn limit_reason(definition_id: &str) -> String {
    format!("the holder has the most active {definition_id} credentials allowed")
}

/// Signs one credential per definition, at the given status list
/// positions, and the `CredentialMessage` that carries them all.
async fn sign_all(
    issuer: &Issuer,
    request: &CredentialRequest,
    participant: &Participant,
    definitions: &[&Definition],
    positions: &[u64],
    now: u64,
) -> Result<SignedRequest, SignError> {
    let mut signed = Vec::new();
    let mut records = Vec::new();
    for (definition, position) in definitions.iter().zip(positions) {
        let one = sign_one(issuer, request, participant, definition, *position, now).await?;
        signed.push(one.credential);
        records.push(one.record);
    }
    let message = credential_message(&request.issuer_pid, &request.holder_pid, signed);
    let message_json =
        serde_json::to_string(&message).map_err(|e| SignError::Failed(e.to_string()))?;
    Ok(SignedRequest {
        records,
        message_json,
    })
}

/// Marks the request `issuer_pid` `REJECTED` for `reason` (logged by
/// [`decide`], never sent: the holder reads the status, DCP 6.8), if it
/// is still `RECEIVED`; [`Decision::Unchanged`] if it was decided
/// meanwhile.
///
/// # Errors
/// The store fails.
fn reject(issuer: &Issuer, issuer_pid: &str, reason: &str) -> Result<Decision, DecideError> {
    if stored(issuer.store.reject(issuer_pid))? {
        Ok(Decision::Rejected(reason.to_owned()))
    } else {
        Ok(Decision::Unchanged)
    }
}

/// The definitions asked for, each once, in the order asked.
///
/// # Errors
/// An id is not in the issuer metadata.
fn asked_definitions<'a>(
    definitions: &'a [Definition],
    ids: &[String],
) -> Result<Vec<&'a Definition>, String> {
    let mut chosen: Vec<&Definition> = Vec::new();
    for id in ids {
        let Some(definition) = definitions.iter().find(|definition| definition.id == *id) else {
            return Err(format!("unknown credential id {id:?}"));
        };
        if !chosen.iter().any(|already| already.id == definition.id) {
            chosen.push(definition);
        }
    }
    Ok(chosen)
}

/// The claims of `participant` that `definition` names; a claim the
/// participant does not have is left out (ADR 0018).
#[must_use]
pub fn subject_claims(participant: &Participant, definition: &Definition) -> Map<String, Value> {
    let mut claims = Map::new();
    for name in &definition.claims {
        if let Some(value) = participant.claims.get(name) {
            claims.insert(name.clone(), value.clone());
        }
    }
    claims
}

/// One credential [`sign_one`] signed.
struct SignedOne {
    /// The signed credential, for the `CredentialMessage`.
    credential: SignedCredential,
    /// What the store records of it.
    record: IssuedCredential,
}

/// Signs one credential of `definition` for the request, at position
/// `index` of its profile's status list, valid from `now`.
async fn sign_one(
    issuer: &Issuer,
    request: &CredentialRequest,
    participant: &Participant,
    definition: &Definition,
    index: u64,
    now: u64,
) -> Result<SignedOne, SignError> {
    let id = new_uuid();
    let until = now + definition.validity_days * DAY;
    let list_url = status_lists::url(issuer, definition.profile);
    let claims = subject_claims(participant, definition);
    let to_sign = NewCredential {
        id: &id,
        credential_type: &definition.credential_type,
        profile: definition.profile,
        holder: &request.holder_did,
        claims: &claims,
        status: StatusSlot {
            list_url: &list_url,
            index,
        },
        valid_from: now,
        valid_until: until,
    };
    let unsigned =
        credential_to_sign(&issuer.did, &to_sign).map_err(|e| SignError::Failed(e.to_string()))?;
    let jwt = issuer.sign(&unsigned).await?;
    let record = IssuedCredential {
        id,
        issuer_pid: request.issuer_pid.clone(),
        holder_did: request.holder_did.clone(),
        definition_id: definition.id.clone(),
        credential_type: definition.credential_type.clone(),
        profile: definition.profile,
        status_index: index,
        issued_at: now,
        expires_at: until,
        revoked_at: None,
    };
    let credential = SignedCredential {
        credential_type: definition.credential_type.clone(),
        profile: definition.profile,
        jwt,
    };
    Ok(SignedOne { credential, record })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use portitor_dcp::credential::Profile;

    fn definition(id: &str, claims: &[&str]) -> Definition {
        Definition {
            id: id.to_owned(),
            credential_type: "MembershipCredential".to_owned(),
            profile: Profile::Vc20,
            validity_days: 1,
            credential_schema: "https://example.com/membership-credential-schema.json".to_owned(),
            claims: claims.iter().map(|claim| (*claim).to_owned()).collect(),
        }
    }

    #[test]
    fn asked_ids_must_be_known_and_count_once() {
        let definitions = [definition("a", &[]), definition("b", &[])];
        let ids = |list: &[&str]| list.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        let chosen = asked_definitions(&definitions, &ids(&["b", "a", "b"])).unwrap();
        let chosen_ids: Vec<&str> = chosen.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(chosen_ids, ["b", "a"]);
        assert!(asked_definitions(&definitions, &ids(&["a", "c"])).is_err());
    }

    #[test]
    fn only_named_claims_are_copied() {
        let mut claims = Map::new();
        claims.insert("role".to_owned(), Value::from("provider"));
        claims.insert("secret".to_owned(), Value::from("x"));
        let participant = Participant {
            did: "did:web:p.example".to_owned(),
            claims,
            registered_at: 0,
        };
        let copied = subject_claims(&participant, &definition("a", &["role", "level"]));
        assert_eq!(
            Value::Object(copied),
            serde_json::json!({"role": "provider"})
        );
    }
}
