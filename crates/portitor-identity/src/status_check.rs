// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The credential status check (TD-20, from 1.4; decided by the
//! maintainer on 2026-11-27, see TD-20): every `PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS` (default
//! 60, 0 off), the identity reads the status lists of the credentials it
//! holds and records what they say, so that the presentation API leaves
//! out a revoked or suspended credential ([`crate::presentation`]).
//! Without it, a verifier refuses the whole presentation that holds one
//! revoked credential (DCP v1.0.1, 5.4.3, step 8), and the operator had
//! to delete the credential by hand. Eclipse EDC's `IdentityHub` does the
//! same with its `CredentialWatchdog`
//! (`edc.iam.credential.status.check.period`).
//!
//! For each held credential with `credentialStatus` entries:
//!
//! 1. its issuer's DID document is read ([`Directory`]);
//! 2. each status list credential is read and checked as the connector
//!    checks it (`portitor_runtime::status_lists`: signed by the
//!    credential's issuer, valid now, a `BitstringStatusList` or
//!    `StatusList2021` credential), through the partner HTTP sender (the
//!    URL is the issuer's choice);
//! 3. a set bit in a `revocation` list makes it [`HeldStatus::Revoked`],
//!    in a `suspension` list [`HeldStatus::Suspended`]; no bit set makes
//!    it [`HeldStatus::Valid`] again, so a lifted suspension shows it
//!    again. A set bit in a list of another purpose makes it
//!    [`HeldStatus::Uncheckable`], with a reason that names the purpose
//!    (TD-79): our verifier and EDC's refuse a credential with any set
//!    bit, so it is not presented, but it is neither revoked nor
//!    suspended. Revoked wins over the others, then suspended;
//! 4. the result is recorded with the time, for that credential's JWT
//!    only ([`IdentityStore::record_credential_status`]).
//!
//! A credential recorded [`HeldStatus::Revoked`] is not checked again
//! (TD-79): W3C Bitstring Status List v1.0 says a revocation "is not
//! reversible", and EDC `IdentityHub`'s `CredentialWatchdog` never checks
//! a revoked credential again either. If the issuer clears the bit, it
//! stays revoked; the holder asks for a new credential. The store
//! refuses to overwrite a recorded revocation, so a late round on
//! another replica cannot undo it.
//!
//! When the lists cannot be read, it depends on why, as in the
//! connector's verifier (`StatusListError`):
//!
//! - for a passing reason (no answer, or 408, 429 or 5xx, from the
//!   issuer's DID host or a list's server), the credential keeps its last
//!   recorded status, and a warning is logged each round: an outage of an
//!   issuer must not cut a member off;
//! - for any other reason (a 404, a list signed by another party, an
//!   index out of range, a DID refused by the block on internal
//!   addresses, more than [`MAX_STATUS_ENTRIES`] entries), it is recorded
//!   as [`HeldStatus::Uncheckable`] and no longer presented: a verifier
//!   would refuse it, and the whole presentation with it (DCP v1.0.1,
//!   5.4.3, step 8). The warning is logged when the state changes, not
//!   each round.
//!
//! A credential never checked is presented.
//!
//! Several replicas: one round runs at a time, under the lease
//! [`STATUS_CHECK_LEASE`] in the identity's database, as the connector's
//! dataset harvest (ADR 0029, decision 6; TD-56). After a round, the
//! lease is kept until a second before the next tick, so no other
//! replica runs one within the period. A round that runs twice (a lease
//! lost during a stall) only records the same answers again.
//!
//! Each round has its own cache of the lists ([`cache_seconds`]):
//! credentials of one issuer share a list, which is then read once per
//! round, and each round reads it fresh, also with a check every second.

use std::sync::Arc;
use std::time::Duration;

use portitor_dcp::credential::Credential;
use portitor_dcp::status_list::Status;
use portitor_runtime::directory::Directory;
use portitor_runtime::leases::{LeaseStore, Leases};
use portitor_runtime::panics::spawn_every;
use portitor_runtime::status_lists::{
    StatusListError, StatusListReader, StatusListSource, cache::MAX_SECONDS, entry_status,
};
use portitor_runtime::system::now_secs;

use crate::store::{CheckedStatus, HeldStatus, IdentityStore, StoredCredential};
use crate::{Identity, LEEWAY};

/// The kind and the id of the lease of the status check in the
/// database (`portitor_runtime::leases`).
pub const STATUS_CHECK_LEASE: (&str, &str) = ("job", "credential_status_check");

/// The `statusPurpose` whose set bit means "revoked for good".
pub const REVOCATION: &str = "revocation";

/// The `statusPurpose` whose set bit means "suspended for now".
pub const SUSPENSION: &str = "suspension";

/// The most status entries read from one credential, as the connector
/// (one revocation and one suspension list is usual). A credential with
/// more is [`HeldStatus::Uncheckable`].
pub const MAX_STATUS_ENTRIES: usize = 4;

/// The status check of one identity process: its period, how long a
/// round keeps a list, where the lists are fetched, and the leases of
/// this process.
pub struct StatusCheck {
    every: Duration,
    cache_seconds: u64,
    source: Arc<dyn StatusListSource>,
    leases: Leases,
}

impl std::fmt::Debug for StatusCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusCheck")
            .field("every", &self.every)
            .finish_non_exhaustive()
    }
}

impl StatusCheck {
    /// The check every `every_seconds`, fetching lists from `source` and
    /// keeping its lease in `leases` (the identity's database). `None`
    /// for 0: the check is off.
    #[must_use]
    pub fn new(
        every_seconds: u64,
        source: Arc<dyn StatusListSource>,
        leases: Arc<dyn LeaseStore>,
    ) -> Option<Self> {
        if every_seconds == 0 {
            return None;
        }
        Some(Self {
            every: Duration::from_secs(every_seconds),
            cache_seconds: cache_seconds(every_seconds),
            source,
            leases: Leases::new(leases, portitor_runtime::system::process_id()),
        })
    }

    /// The period.
    #[must_use]
    pub fn every(&self) -> Duration {
        self.every
    }
}

/// How long a round keeps a status list in its cache, for a check every
/// `every_seconds`: a second less than the period, so a round never
/// outlives it, but at least a second, so the credentials of one round
/// share a list also with a check every second; at most the cache's own
/// limit. A new round starts with an empty cache ([`round`]).
#[must_use]
pub fn cache_seconds(every_seconds: u64) -> u64 {
    every_seconds.saturating_sub(1).clamp(1, MAX_SECONDS)
}

/// What one round found.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RoundCounts {
    /// Credentials whose status was recorded as valid (no bit set, or no
    /// status entry).
    pub valid: usize,
    /// Credentials recorded as revoked, in this round or before (a
    /// revoked credential is not checked again).
    pub revoked: usize,
    /// Credentials recorded as suspended.
    pub suspended: usize,
    /// Credentials recorded as uncheckable: their lists cannot be used,
    /// and not for a passing reason, or a bit of another purpose than
    /// revocation or suspension is set.
    pub uncheckable: usize,
    /// Credentials whose lists could not be read now, for a passing
    /// reason: their last status is kept.
    pub unreadable: usize,
}

/// Starts the check in the background, every period, the first round
/// one period after now ([`spawn_every`]). `None` when the check is off.
/// Must be called inside the Tokio runtime; aborting the handle stops it.
#[must_use]
pub fn schedule(identity: &Arc<Identity>) -> Option<tokio::task::JoinHandle<()>> {
    let every = identity.status_check.as_ref()?.every;
    let identity = Arc::clone(identity);
    // one round; `spawn_every` runs it on the timer, supervised
    let round = move || {
        let identity = Arc::clone(&identity);
        async move {
            // the counts are logged by the round itself
            let _counts = run_if_due(&identity).await;
        }
    };
    Some(spawn_every("credential_status_check", every, round))
}

/// One tick: a round, if this process can take the lease. `None` when the
/// check is off, another replica holds the lease in this period, or the
/// store failed (logged): the next tick tries again. After the round, the
/// lease is kept until a second before this process's next tick.
pub async fn run_if_due(identity: &Identity) -> Option<RoundCounts> {
    let check = identity.status_check.as_ref()?;
    let ticked = check.leases.now();
    let (kind, id) = STATUS_CHECK_LEASE;
    let Some(lease) = check.leases.claim(kind, id).taken() else {
        tracing::debug!("credential status check: another process runs it in this period");
        return None;
    };
    let counts = round(identity, check, now_secs()).await;
    let next_due = ticked
        .saturating_add(check.every.as_secs())
        .saturating_sub(1);
    lease.hold_until(next_due);
    Some(counts)
}

/// Checks every held credential once (module doc) at `now`.
async fn round(identity: &Identity, check: &StatusCheck, now: u64) -> RoundCounts {
    let mut counts = RoundCounts::default();
    let credentials = match identity.store.credentials() {
        Ok(credentials) => credentials,
        Err(error) => {
            tracing::warn!(%error, "credential status check: cannot read the credentials");
            return counts;
        }
    };
    // this round's cache: the next round reads every list fresh
    let reader = StatusListReader::new(check.cache_seconds);
    for credential in &credentials {
        // a revocation is for good: never checked again (TD-79)
        if is_revoked(credential) {
            counts.revoked += 1;
            continue;
        }
        let (state, why_uncheckable) =
            match status_of(identity.directory.as_ref(), check, &reader, credential, now).await {
                Ok(Found::State(state)) => (state, None),
                Ok(Found::OtherPurposeSet(purpose)) => (
                    HeldStatus::Uncheckable,
                    Some(other_purpose_reason(&purpose)),
                ),
                Err(NotRead::Unavailable(reason)) => {
                    tracing::warn!(
                        credential = %credential.id,
                        issuer = %credential.issuer,
                        %reason,
                        "credential status cannot be read now; its last known status is kept"
                    );
                    counts.unreadable += 1;
                    continue;
                }
                Err(NotRead::Rejected(reason)) => (HeldStatus::Uncheckable, Some(reason)),
            };
        record(
            identity.store.as_ref(),
            credential,
            state,
            why_uncheckable.as_deref(),
            now,
        );
        match state {
            HeldStatus::Valid => counts.valid += 1,
            HeldStatus::Revoked => counts.revoked += 1,
            HeldStatus::Suspended => counts.suspended += 1,
            HeldStatus::Uncheckable => counts.uncheckable += 1,
        }
    }
    if counts.revoked + counts.suspended + counts.uncheckable + counts.unreadable > 0 {
        tracing::info!(
            valid = counts.valid,
            revoked = counts.revoked,
            suspended = counts.suspended,
            uncheckable = counts.uncheckable,
            unreadable = counts.unreadable,
            "credential status check"
        );
    }
    counts
}

/// The reason logged when a bit of `purpose`, neither revocation nor
/// suspension, is set (TD-79). The purpose is the issuer's text: quoted
/// and escaped (`{:?}`), so it cannot forge a log line.
fn other_purpose_reason(purpose: &str) -> String {
    format!(
        "a status bit is set in a list of purpose {purpose:?}, which is neither \
         revocation nor suspension; verifiers refuse a credential with any set bit"
    )
}

/// Whether the last check of `credential` found it revoked.
fn is_revoked(credential: &StoredCredential) -> bool {
    match credential.last_status_check {
        Some(checked) => checked.state == HeldStatus::Revoked,
        None => false,
    }
}

/// Records `state` for `credential`, and logs a change: at WARN, with
/// `why_uncheckable`, when it becomes uncheckable. A store failure is
/// logged; the next round records it again.
fn record(
    store: &dyn IdentityStore,
    credential: &StoredCredential,
    state: HeldStatus,
    why_uncheckable: Option<&str>,
    now: u64,
) {
    let before = credential.last_status_check.map(|checked| checked.state);
    let checked = CheckedStatus {
        state,
        checked_at: now,
    };
    match store.record_credential_status(&credential.id, &credential.jwt, checked) {
        Ok(true) => {
            // a first check that finds it valid is no news
            let changed = match before {
                Some(before) => before != state,
                None => state != HeldStatus::Valid,
            };
            if changed && state == HeldStatus::Uncheckable {
                tracing::warn!(
                    credential = %credential.id,
                    issuer = %credential.issuer,
                    reason = why_uncheckable.unwrap_or_default(),
                    "credential status cannot be checked; it is no longer presented"
                );
            } else if changed {
                tracing::info!(
                    credential = %credential.id,
                    issuer = %credential.issuer,
                    status = state.text(),
                    "credential status changed"
                );
            }
        }
        // replaced or deleted meanwhile (the next round checks the new
        // one), or found revoked by another replica's round, which stays
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(%error, credential = %credential.id, "cannot record a credential status");
        }
    }
}

/// What [`status_of`] found in the lists.
enum Found {
    /// A state: no bit set, or one in a `revocation` or `suspension`
    /// list.
    State(HeldStatus),
    /// Only a bit in a list of this other purpose is set.
    OtherPurposeSet(String),
}

/// Why [`status_of`] found no answer.
enum NotRead {
    /// No answer, or 408, 429 or 5xx: trying later may help.
    Unavailable(String),
    /// Anything else: a verifier would refuse the credential too.
    Rejected(String),
}

/// What the status lists of `credential` say at `now`: revoked wins,
/// then suspended, then a bit of another purpose.
///
/// # Errors
/// Why they cannot be read (see [`NotRead`]): the credential, its
/// issuer's DID document or a list cannot be read or checked.
async fn status_of(
    directory: &dyn Directory,
    check: &StatusCheck,
    reader: &StatusListReader,
    credential: &StoredCredential,
    now: u64,
) -> Result<Found, NotRead> {
    let parsed = Credential::parse(&credential.jwt)
        .map_err(|e| NotRead::Rejected(format!("credential: {e}")))?;
    if parsed.status.is_empty() {
        return Ok(Found::State(HeldStatus::Valid));
    }
    if parsed.status.len() > MAX_STATUS_ENTRIES {
        return Err(NotRead::Rejected(format!(
            "the credential has more than {MAX_STATUS_ENTRIES} status entries"
        )));
    }
    let issuer_document = match directory.resolve_did_document(&parsed.issuer).await {
        Ok(document) => document,
        Err(error) if error.is_temporary() => return Err(NotRead::Unavailable(error.reason)),
        Err(error) => return Err(NotRead::Rejected(error.reason)),
    };
    let mut suspended = false;
    let mut other_purpose_set: Option<String> = None;
    for entry in &parsed.status {
        let url = &entry.status_list_credential;
        let read = reader
            .list_credential(
                check.source.as_ref(),
                &parsed.issuer,
                &issuer_document,
                url,
                now,
                LEEWAY,
            )
            .await
            .map_err(|error| match error {
                StatusListError::Unavailable(reason) => NotRead::Unavailable(reason),
                StatusListError::Rejected(reason) => NotRead::Rejected(reason),
            })?;
        if entry_status(&read.credential, entry).map_err(NotRead::Rejected)? == Status::Clear {
            continue;
        }
        match entry.status_purpose.as_str() {
            REVOCATION => return Ok(Found::State(HeldStatus::Revoked)),
            SUSPENSION => suspended = true,
            other => {
                if other_purpose_set.is_none() {
                    other_purpose_set = Some(other.to_owned());
                }
            }
        }
    }
    if suspended {
        return Ok(Found::State(HeldStatus::Suspended));
    }
    match other_purpose_set {
        Some(purpose) => Ok(Found::OtherPurposeSet(purpose)),
        None => Ok(Found::State(HeldStatus::Valid)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_kept_a_second_less_than_the_period_and_at_least_a_second() {
        assert_eq!(cache_seconds(1), 1);
        assert_eq!(cache_seconds(2), 1);
        assert_eq!(cache_seconds(60), 59);
        assert_eq!(cache_seconds(86_400), MAX_SECONDS);
    }

    #[test]
    fn the_reason_for_a_bit_of_another_purpose_names_it_and_says_it_is_not_a_suspension() {
        let reason = other_purpose_reason("refresh");
        assert!(reason.contains("purpose \"refresh\""), "{reason}");
        assert!(
            reason.contains("neither revocation nor suspension"),
            "{reason}"
        );
        // the issuer's text cannot start a new log line
        assert!(!other_purpose_reason("a\nb").contains('\n'));
    }

    #[test]
    fn only_a_recorded_revocation_is_skipped() {
        let held = |state: Option<HeldStatus>| StoredCredential {
            id: "c-1".to_owned(),
            issuer: "did:web:issuer.example".to_owned(),
            types: Vec::new(),
            profile: portitor_dcp::credential::Profile::Vc20,
            expires_at: None,
            holder_pid: "h-1".to_owned(),
            jwt: "a.b.c".to_owned(),
            last_status_check: state.map(|state| CheckedStatus {
                state,
                checked_at: 1,
            }),
        };
        assert!(is_revoked(&held(Some(HeldStatus::Revoked))));
        for state in [
            None,
            Some(HeldStatus::Valid),
            Some(HeldStatus::Suspended),
            Some(HeldStatus::Uncheckable),
        ] {
            assert!(!is_revoked(&held(state)));
        }
    }
}
