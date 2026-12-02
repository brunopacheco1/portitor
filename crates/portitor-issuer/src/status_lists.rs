// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The issuer's status lists (ADR 0018): one Bitstring Status List
//! credential per profile, 131,072 entries, purpose `revocation`, served
//! at `<issuer service>/status-lists/vc11` and `.../vc20`.
//!
//! A list is built from the revoked credentials in the store, and every
//! process serves it from the store, so a list stored by one replica is
//! served by all of them at once (TD-51). Signing happens outside any
//! store transaction: the key may be in a key store that answers slowly
//! (ADR 0033). So a revocation is recorded first; then the process that
//! revoked signs the list from every revoked credential and stores it,
//! unless the stored list was built from more revocations
//! ([`crate::store::IssuerStore::store_status_list`], compare-and-swap).
//! Revocations are never undone, so the list built from the most
//! revocations has them all: two replicas that revoke at once end with
//! a stored list that has both, whichever stores last, without trying
//! again.
//!
//! A list is behind when the store has none, when it was built from
//! fewer revocations than the store holds (signing failed after a
//! revocation), or when an older key than the one that signs now signed
//! it (a key rotation, or a new key version in a key store): a key the
//! DID document no longer lists, or one listed after the signing key
//! (the signer lists its keys newest first,
//! `portitor_runtime::signer::PublicKeys::listed`). [`refresh`] signs
//! such a list again; each process runs it at start and every
//! [`REFRESH_SECONDS`]. So after a rotation the lists move to the new
//! key within a minute. A list signed by a newer key than this process's
//! signing key is up to date for it: two replicas whose clocks differ
//! sign with two versions for a few seconds after the signing delay of
//! a key store ends (`signer::key_versions`), and the one still on the
//! older version leaves the newer list alone, instead of the two signing
//! each other's list again every minute. Two processes that sign at
//! once store the same revocations; either list is good, and a list of
//! the older key that won is moved on by the next check.
//!
//! Eclipse EDC's `IssuerService` signs the new list inside the
//! revocation's transaction (`CredentialStatusServiceImpl.revokeCredential`
//! in `eclipse-edc/IdentityHub`); Portitor did too until 1.5. EDC signs
//! credentials outside its transactions (`IssuanceProcessManagerImpl`),
//! which is what 1.6 does for both.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use portitor_dcp::credential::Profile;
use portitor_dcp::issuance::{status_list_to_sign, status_list_with};
use portitor_dcp::{Jws, Unsigned};
use portitor_runtime::api_key::{internal_error, problem};
use portitor_runtime::did_document::key_id;
use portitor_runtime::signer::{FileSigner, PublicKeys, SignError};
use portitor_runtime::system::now_secs;

use crate::Issuer;
use crate::store::{SignedStatusList, StoreError};

/// The media type of a status list credential (a JWT, VC Data Model 2.0).
pub const MEDIA_TYPE: &str = "application/vc+jwt";

/// How often each process checks that the stored lists are up to date
/// ([`refresh`]), in seconds: a new key version of a key store signs the
/// lists within this time.
pub const REFRESH_SECONDS: u64 = 60;

/// Every profile; each has its own status list.
pub(crate) const PROFILES: [Profile; 2] = [Profile::Vc11, Profile::Vc20];

/// Why a list could not be brought up to date.
#[derive(Debug, thiserror::Error)]
pub enum ListError {
    /// The store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Signing failed, or the key store does not answer.
    #[error(transparent)]
    Sign(#[from] SignError),
}

/// The last part of a list's URL. The one place that maps a profile to
/// its list name; [`from_name`] maps back through it.
#[must_use]
pub fn name(profile: Profile) -> &'static str {
    match profile {
        Profile::Vc11 => "vc11",
        Profile::Vc20 => "vc20",
    }
}

/// The profile whose list has this name, if any.
#[must_use]
pub fn from_name(list_name: &str) -> Option<Profile> {
    PROFILES
        .into_iter()
        .find(|profile| name(*profile) == list_name)
}

/// The public URL of the status list of `profile`: the credentials of
/// that profile point to it, so it must stay the same.
#[must_use]
pub fn url(issuer: &Issuer, profile: Profile) -> String {
    format!("{}/status-lists/{}", issuer.service_url, name(profile))
}

/// The ids (`kid`) of the issuer's keys: the one that signs now, and
/// every listed one, newest first (as [`PublicKeys::listed`]).
struct KeyIds {
    signing: String,
    listed: Vec<String>,
}

impl KeyIds {
    /// The ids of `keys`, the keys of `did`.
    fn of(did: &str, keys: &PublicKeys) -> Self {
        let mut listed = Vec::new();
        for key in &keys.listed {
            listed.push(key_id(did, key));
        }
        Self {
            signing: key_id(did, &keys.signing),
            listed,
        }
    }
}

/// Whether `stored`, the list in the store, must be signed again: there
/// is none, it was built from fewer than `revoked` revoked credentials,
/// or an older key than the one that signs now signed it (see the
/// module documentation): a key no longer listed, or one listed after
/// the signing key. A list of a newer key is up to date.
fn is_behind(stored: Option<&SignedStatusList>, keys: &KeyIds, revoked: usize) -> bool {
    let Some(list) = stored else {
        return true;
    };
    let count = u64::try_from(revoked).unwrap_or(u64::MAX);
    if list.revoked_count < count {
        return true;
    }
    if list.kid == keys.signing {
        return false;
    }
    let stored_at = keys.listed.iter().position(|kid| *kid == list.kid);
    let signing_at = keys.listed.iter().position(|kid| *kid == keys.signing);
    match (stored_at, signing_at) {
        // listed after (older than) the signing key
        (Some(stored_at), Some(signing_at)) => stored_at > signing_at,
        // no longer listed: what it signed does not verify any more (or
        // the signing key is not listed, which a signer never does)
        (None, _) | (Some(_), None) => true,
    }
}

/// The list of `profile` to sign, the positions in `revoked` set.
///
/// # Errors
/// A position is outside the list ([`SignError::Failed`]).
fn to_sign(issuer: &Issuer, profile: Profile, revoked: &[u64]) -> Result<Unsigned, SignError> {
    let bits = status_list_with(revoked).map_err(|e| SignError::Failed(e.to_string()))?;
    status_list_to_sign(&issuer.did, &url(issuer, profile), &bits, now_secs())
        .map_err(|e| SignError::Failed(e.to_string()))
}

/// The signed list `jws`, built from `revoked`, as the store keeps it:
/// with the key id the signature names (the key that signed it, even if
/// another started signing meanwhile).
fn as_stored(jws: String, revoked: &[u64]) -> Result<SignedStatusList, SignError> {
    let kid = Jws::parse(&jws)
        .ok()
        .and_then(|parsed| parsed.kid().map(str::to_owned))
        .ok_or_else(|| SignError::Failed("the signed list names no key".to_owned()))?;
    Ok(SignedStatusList {
        credential: jws,
        kid,
        revoked_count: u64::try_from(revoked.len()).unwrap_or(u64::MAX),
    })
}

/// A list that is behind: what to sign, and the revoked positions it
/// is built from.
struct ListToSign {
    unsigned: Unsigned,
    revoked: Vec<u64>,
}

/// The first step of bringing the list of `profile` up to date: `None`
/// when the stored list is up to date for `keys`, otherwise the list to
/// sign, built from the revoked credentials read now.
///
/// # Errors
/// The store fails, or the list cannot be built.
fn list_to_sign(
    issuer: &Issuer,
    profile: Profile,
    keys: &KeyIds,
) -> Result<Option<ListToSign>, ListError> {
    // two reads, in this order: the revoked positions first (their
    // number is the length of that one read, so the two agree), then the
    // stored list. A list stored between the reads was built from at
    // least as many revocations, so it never looks older than it is.
    let revoked = issuer.store.revoked_indexes(profile)?;
    let stored = issuer.store.status_list(profile)?;
    if !is_behind(stored.as_ref(), keys, revoked.len()) {
        return Ok(None);
    }
    let unsigned = to_sign(issuer, profile, &revoked)?;
    Ok(Some(ListToSign { unsigned, revoked }))
}

/// The last step: stores the signed list `jws`, built from `revoked`,
/// unless a list built from more revocations was stored meanwhile.
/// Returns whether it stored it.
///
/// # Errors
/// The store fails, or `jws` names no key.
fn store_signed(
    issuer: &Issuer,
    profile: Profile,
    jws: String,
    revoked: &[u64],
) -> Result<bool, ListError> {
    let list = as_stored(jws, revoked)?;
    Ok(issuer.store.store_status_list(profile, &list)?)
}

/// Signs the list of `profile` again if it is behind, from the revoked
/// credentials read now, and stores it unless a newer one is stored
/// meanwhile. Returns whether it stored a list. Signs outside any store
/// transaction.
///
/// # Errors
/// The store fails, or signing does (the key store does not answer:
/// [`SignError::Unavailable`]).
pub async fn bring_up_to_date(issuer: &Issuer, profile: Profile) -> Result<bool, ListError> {
    let keys = KeyIds::of(&issuer.did, &issuer.signer.keys().await?);
    let Some(list) = list_to_sign(issuer, profile, &keys)? else {
        return Ok(false);
    };
    let jws = issuer.sign(&list.unsigned).await?;
    store_signed(issuer, profile, jws, &list.revoked)
}

/// [`bring_up_to_date`] for every list, logging each list stored.
///
/// # Errors
/// As [`bring_up_to_date`], for the first list that failed; the other
/// lists are still tried.
pub async fn bring_all_up_to_date(issuer: &Issuer) -> Result<(), ListError> {
    let mut first_error = None;
    for profile in PROFILES {
        match bring_up_to_date(issuer, profile).await {
            Ok(true) => tracing::info!(list = name(profile), "status list signed and stored"),
            Ok(false) => {}
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// One round of the periodic check (every [`REFRESH_SECONDS`]): brings
/// every list up to date; a failure is logged, and the next round tries
/// again.
pub async fn refresh(issuer: &Issuer) {
    if let Err(error) = bring_all_up_to_date(issuer).await {
        tracing::warn!(%error, "status list not brought up to date; tried again later");
    }
}

/// At start, with the PEM key `signer` (it signs without waiting): the
/// steps of [`bring_up_to_date`] ([`list_to_sign`], then
/// [`store_signed`]) for every list, without an async runtime, so that
/// [`Issuer::new`] needs none.
///
/// # Errors
/// The store or signing fails.
pub(crate) fn sign_at_start(issuer: &Issuer, signer: &FileSigner) -> Result<(), String> {
    let keys = KeyIds::of(&issuer.did, &signer.public_keys());
    for profile in PROFILES {
        let Some(list) = list_to_sign(issuer, profile, &keys).map_err(|e| e.to_string())? else {
            continue;
        };
        let jws = signer.sign_now(&list.unsigned).map_err(|e| e.to_string())?;
        if store_signed(issuer, profile, jws, &list.revoked).map_err(|e| e.to_string())? {
            tracing::info!(list = name(profile), "status list signed and stored");
        }
    }
    Ok(())
}

/// `GET <issuer service>/status-lists/{name}`: the signed list, as
/// `application/vc+jwt`, read from the store.
pub(crate) async fn serve(State(issuer): State<Arc<Issuer>>, Path(list): Path<String>) -> Response {
    let Some(profile) = from_name(&list) else {
        return problem(StatusCode::NOT_FOUND, "no such status list");
    };
    match issuer.store.status_list(profile) {
        Ok(Some(signed)) => {
            ([(header::CONTENT_TYPE, MEDIA_TYPE)], signed.credential).into_response()
        }
        // signed at start, so only a store emptied behind the issuer's
        // back has none
        Ok(None) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "status list not signed yet",
        ),
        Err(e) => internal_error("status list", &e),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Keys that sign with `signing`, listing `listed` (newest first).
    fn keys(signing: &str, listed: &[&str]) -> KeyIds {
        KeyIds {
            signing: signing.to_owned(),
            listed: listed.iter().map(|kid| (*kid).to_owned()).collect(),
        }
    }

    #[test]
    fn a_list_is_behind_without_it_after_a_new_key_or_a_revocation() {
        let list = SignedStatusList {
            credential: "jwt".to_owned(),
            kid: "k-1".to_owned(),
            revoked_count: 2,
        };
        let only_k1 = keys("k-1", &["k-1"]);
        assert!(is_behind(None, &only_k1, 0));
        assert!(!is_behind(Some(&list), &only_k1, 2));
        assert!(is_behind(Some(&list), &only_k1, 3));
        // built from more than the store holds now: never older
        assert!(!is_behind(Some(&list), &only_k1, 1));
        // a newer key signs: the list of the older one is behind
        assert!(is_behind(Some(&list), &keys("k-2", &["k-2", "k-1"]), 2));
        // ... and so is one of a key no longer listed
        assert!(is_behind(Some(&list), &keys("k-2", &["k-2"]), 2));
    }

    /// A replica that still signs with the older key (its clock is a
    /// little behind) leaves a list of the newer key alone.
    #[test]
    fn a_list_of_a_newer_key_is_up_to_date() {
        let list = SignedStatusList {
            credential: "jwt".to_owned(),
            kid: "k-2".to_owned(),
            revoked_count: 2,
        };
        let lagging = keys("k-1", &["k-2", "k-1"]);
        assert!(!is_behind(Some(&list), &lagging, 2));
        // but not one with fewer revocations
        assert!(is_behind(Some(&list), &lagging, 3));
    }
}
