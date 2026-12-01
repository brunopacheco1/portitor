// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Sending to holders: the outbox of `CredentialMessage`s (ADR 0007, ADR
//! 0018) and credential offers (DCP 6.6).
//!
//! An issued request leaves one message in the outbox, written together
//! with the decision. [`run_outbox`] sends each due message to the
//! holder's Storage API, `POST <CredentialService>/credentials` (DCP 6.5;
//! the service is found in the holder's DID document, DCP 5.2), with a
//! self-issued ID token of the issuer whose `token` claim carries back
//! the holder's access token (issuance flow, step 7).
//!
//! A send that failed for a passing reason (no answer, the holder's DID
//! or credential service not found, or the answers 401, 408, 429 and
//! 5xx) is tried again later, waiting twice as long each time, at most
//! an hour (`portitor_runtime::retry`); after
//! [`MAX_ATTEMPTS`] the delivery is given up. Any other 4xx answer (400,
//! 403, 404, ...) means the holder will not take this message: it is
//! given up at once. Either way it is logged and shown as `FAILED` by the
//! management API; the credentials stay issued. A holder answers 2xx to a
//! message it took before (same `issuerPid`), so a lost answer costs one
//! more try, not a `FAILED` delivery. Messages still in the outbox at a
//! restart are sent then.
//!
//! Several issuer processes may share one database (TD-57). A process
//! claims a delivery before it sends it: a lease in the store, held for
//! [`LEASE_SECONDS`] by its process id, which the store gives to one
//! process only (as Eclipse EDC's lease columns). The lease ends when the
//! try is recorded. A process that stops in the middle leaves its lease
//! to run out; then another process takes the delivery over. A try that
//! outlasts the lease may be sent twice, which the holder takes (see
//! above).
//!
//! A process sends up to [`PARALLEL_SENDS`] deliveries at once, never two
//! to the same holder (R-44): one slow holder does not hold up the
//! others, and no holder gets several messages of the issuer at once.
//! The store decides both, on every replica: it does not give out a
//! delivery whose holder has another delivery under a lease that has not
//! ended ([`crate::store::IssuerStore::claim_due_delivery`]).
//!
//! The token of a delivery is signed for each try. When it cannot be
//! signed because the key store does not answer, nothing was sent: the
//! try does not count toward [`MAX_ATTEMPTS`] (an outage of the key
//! store must not make deliveries `FAILED`), and is tried again after
//! [`KEY_STORE_WAIT_SECONDS`]. Other signing failures count as a failed
//! try.
//!
//! A try never sends after its lease could have ended: the holder's DID
//! document (up to 10 seconds) and the token (up to
//! `signer::openbao::LONGEST_SIGN`) come first; if what is left of the
//! lease is shorter than [`POST_TIME`], the try stops before the POST,
//! is not counted, and the delivery is tried again after
//! [`KEY_STORE_WAIT_SECONDS`]. So another replica that takes the
//! delivery over when the lease ends never sends at the same time
//! (R-44).

use std::sync::Arc;
use std::time::Duration;

use portitor_dcp::issuance::{TokenTimes, delivery_token};
use portitor_runtime::http::answered_status;
use portitor_runtime::retry::retry_delay;
use portitor_runtime::signer::SignError;
use portitor_runtime::system::{new_uuid, now_secs};
use portitor_runtime::telemetry::metrics;
use serde_json::Value;
use tokio::task::JoinSet;
// tokio's clock, so that a test can pause it
use tokio::time::Instant;

use crate::store::{Delivery, DeliveryState, Lease};
use crate::{Issuer, TOKEN_SECONDS, issue};

/// How many times a delivery is tried. With the waits of
/// [`retry_delay`], the last try is about 8 hours after the first.
pub const MAX_ATTEMPTS: u32 = 20;

/// How long the outbox sleeps when nothing is due, unless woken.
const IDLE: Duration = Duration::from_secs(60);

/// How many deliveries one process sends at once (R-44), each to
/// another holder. A fixed number, not a setting.
pub const PARALLEL_SENDS: usize = 4;

/// How long a replica holds a delivery it claimed, in seconds: every
/// lease's length (`portitor_runtime::leases`). A try (the holder's DID
/// document, the token, then the send) starts the send only while
/// [`POST_TIME`] is left of it.
pub use portitor_runtime::leases::LEASE_SECONDS;

/// How long a delivery waits when its try did not count (the key store
/// did not answer, or the lease would have ended before the POST), in
/// seconds: one minute, whatever the attempts so far, as the status
/// lists' check (`status_lists::REFRESH_SECONDS`). Fixed, so the wait
/// stays short when the key store comes back; one try a minute per
/// delivery while it is down.
pub const KEY_STORE_WAIT_SECONDS: u64 = 60;

/// The time a try needs left on its lease to start the POST: the HTTP
/// client's 10 seconds for the call, up to 3 seconds more to read a
/// refusal's body, and 2 seconds to record the outcome.
pub const POST_TIME: Duration = Duration::from_secs(15);

/// Whether a failed send should not be tried again: the holder answered
/// with a 4xx status other than 401 (its check of our token may pass
/// later), 408 (timeout) and 429 (too many requests). No answer at all,
/// and 5xx answers, are worth another try.
#[must_use]
pub fn is_permanent(error: &str) -> bool {
    // the delivery goes through the `Sender` port, whose errors are text;
    // `answered_status` reads the status back from the text that
    // `HttpError` writes (`HTTP 404 Not Found`)
    match answered_status(error) {
        Some(401 | 408 | 429) | None => false,
        Some(code) => (400..500).contains(&code),
    }
}

/// The outbox: on each round, decides the requests still `RECEIVED`
/// (left by a restart, or whose decision failed), then sends the due
/// deliveries, until the process stops. Woken at once when a request is
/// issued, otherwise at the next due delivery or after a minute. A
/// decision that panics is logged and counted, and the round goes on
/// with the next request and the deliveries (`issue::decide_waiting`).
pub async fn run_outbox(issuer: Arc<Issuer>) {
    loop {
        issue::decide_waiting(&issuer).await;
        send_due(&issuer).await;
        let wait = match issuer.store.next_delivery_at() {
            Ok(Some(at)) => Duration::from_secs(at.saturating_sub(now_secs())).min(IDLE),
            Ok(None) => IDLE,
            Err(error) => {
                tracing::error!(%error, "cannot read the outbox");
                IDLE
            }
        };
        tokio::select! {
            () = issuer.outbox.notified() => {}
            () = tokio::time::sleep(wait) => {}
        }
    }
}

/// What the outbox reads the time from: seconds since 1970.
pub type Clock<'a> = &'a (dyn Fn() -> u64 + Sync);

/// Sends every delivery due now, [`PARALLEL_SENDS`] at a time.
pub async fn send_due(issuer: &Arc<Issuer>) {
    send_due_with(issuer, &now_secs).await;
}

/// [`send_due_with`] on a clock that stands still at `now`: for tests,
/// which pass a later time instead of waiting.
pub async fn send_due_at(issuer: &Arc<Issuer>, now: u64) {
    send_due_with(issuer, &move || now).await;
}

/// Sends every delivery that is due when the round begins and that no
/// other process holds, up to [`PARALLEL_SENDS`] at once and never two
/// to one holder, and schedules the next try of a failed one.
///
/// The time is read from `clock` again for each claim and each record,
/// not once for the round: one try may take 20 seconds, so a lease taken
/// for the third delivery with the round's first time could end at once,
/// and another process would send that delivery too.
///
/// Only the sends run on their own tasks (a [`JoinSet`]); the claims and
/// the records are made here, one after the other.
pub async fn send_due_with(issuer: &Arc<Issuer>, clock: Clock<'_>) {
    // what is due when the round begins: a recorded try ends the lease
    // and moves the delivery at least a second after that time (or out
    // of the outbox), so the loop ends
    let due = clock();
    let mut sending: JoinSet<(Delivery, Result<(), SendError>)> = JoinSet::new();
    loop {
        // start sends until PARALLEL_SENDS run, or nothing is free: a
        // delivery to a holder that has one running is not free
        while sending.len() < PARALLEL_SENDS {
            let Some(delivery) = claim_next(issuer, due, clock()) else {
                break;
            };
            if delivery.attempts > 0 {
                metrics::outbox_resent(metrics::Outbox::CredentialDelivery);
            }
            // the lease ends LEASE_SECONDS from the claim, on any clock:
            // measured on this process's monotonic clock for the send
            let lease_ends = Instant::now() + Duration::from_secs(LEASE_SECONDS);
            let for_task = Arc::clone(issuer);
            sending.spawn(async move {
                let outcome = send(&for_task, &delivery, lease_ends).await;
                (delivery, outcome)
            });
        }
        // wait for one send to end, then record it; none running: done
        let Some(ended) = sending.join_next().await else {
            break;
        };
        match ended {
            Ok((delivery, outcome)) => record(issuer, &delivery, outcome, clock()),
            // the send panicked (a bug): nothing is recorded, its lease
            // ends at its time and the delivery is tried again then
            Err(error) => {
                tracing::error!(%error, "a delivery try stopped unexpectedly");
                metrics::task_panicked("credential_delivery");
            }
        }
    }
}

/// Claims the next delivery due at `due` for this process, from `now`
/// for [`LEASE_SECONDS`]. `None` when none is due and free, or the store
/// fails (logged).
fn claim_next(issuer: &Issuer, due: u64, now: u64) -> Option<Delivery> {
    let lease = Lease {
        owner: issuer.process_id.clone(),
        until: now.saturating_add(LEASE_SECONDS),
    };
    // `due` also says which leases have ended: the earlier time, so a
    // lease is never taken over early
    match issuer.store.claim_due_delivery(due, lease) {
        Ok(claimed) => claimed,
        Err(error) => {
            tracing::error!(%error, "cannot read the outbox");
            None
        }
    }
}

/// Why a try failed.
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    /// The issuer's token could not be signed: tried again later,
    /// whatever the reason (never a refusal by the holder). A key store
    /// that does not answer ([`SignError::Unavailable`]) does not count
    /// as a try.
    #[error("the delivery token cannot be signed: {0}")]
    Signing(SignError),
    /// Not sent: what was left of the lease was shorter than
    /// [`POST_TIME`]. Does not count as a try.
    #[error("not sent: the lease on the delivery would end before the call does")]
    LeaseEnding,
    /// The holder's DID, its credential service or the call failed.
    #[error("{0}")]
    Holder(String),
}

impl SendError {
    /// Whether nothing reached the holder for a reason on the issuer's
    /// side that may pass (the key store, the lease): the try is not
    /// counted toward [`MAX_ATTEMPTS`].
    fn is_not_counted(&self) -> bool {
        matches!(
            self,
            Self::Signing(SignError::Unavailable(_)) | Self::LeaseEnding
        )
    }
}

/// Records what became of one try at `now`, and so ends this process's
/// lease.
fn record(issuer: &Issuer, delivery: &Delivery, outcome: Result<(), SendError>, now: u64) {
    let pid = delivery.issuer_pid.as_str();
    let owner = issuer.process_id.as_str();
    let stored = match outcome {
        Ok(()) => {
            tracing::info!(issuer_pid = pid, holder = %delivery.holder_did, "credentials delivered");
            issuer
                .store
                .end_delivery(pid, owner, DeliveryState::Delivered)
        }
        Err(error) if error.is_not_counted() => {
            let attempts = delivery.attempts;
            let next = now + KEY_STORE_WAIT_SECONDS;
            tracing::warn!(issuer_pid = pid, %error, attempts, "delivery not tried now; tried again in a minute, not counted");
            issuer.store.retry_later(pid, owner, attempts, next)
        }
        Err(error) => {
            let failed = delivery.attempts + 1;
            let refused = match &error {
                SendError::Holder(reason) => is_permanent(reason),
                SendError::Signing(_) | SendError::LeaseEnding => false,
            };
            if refused {
                tracing::error!(issuer_pid = pid, %error, failed, "delivery refused by the holder, given up");
                metrics::outbox_given_up(metrics::Outbox::CredentialDelivery);
                issuer.store.end_delivery(pid, owner, DeliveryState::Failed)
            } else if failed >= MAX_ATTEMPTS {
                tracing::error!(issuer_pid = pid, %error, failed, "delivery given up");
                metrics::outbox_given_up(metrics::Outbox::CredentialDelivery);
                issuer.store.end_delivery(pid, owner, DeliveryState::Failed)
            } else {
                let next = now + retry_delay(failed);
                tracing::warn!(issuer_pid = pid, %error, failed, "delivery failed, will retry");
                issuer.store.retry_later(pid, owner, failed, next)
            }
        }
    };
    match stored {
        Ok(true) => {}
        // the try took longer than the lease, and another process took
        // the delivery over: it records what becomes of it
        Ok(false) => {
            tracing::warn!(
                issuer_pid = pid,
                "the lease on the delivery ended before the try did; another process holds it now"
            );
        }
        Err(error) => tracing::error!(issuer_pid = pid, %error, "cannot record the delivery"),
    }
}

/// One try: the holder's credential service, a fresh token, the POST,
/// started only while at least [`POST_TIME`] is left before
/// `lease_ends`.
async fn send(issuer: &Issuer, delivery: &Delivery, lease_ends: Instant) -> Result<(), SendError> {
    let body: Value =
        serde_json::from_str(&delivery.message).map_err(|e| SendError::Holder(e.to_string()))?;
    post_to_holder(
        issuer,
        &delivery.holder_did,
        "credentials",
        &body,
        delivery.access_token.as_deref(),
        Some(lease_ends),
    )
    .await
}

/// POSTs `body` to `<holder's CredentialService>/<path>`, with a fresh
/// self-issued ID token of the issuer for `holder`, carrying
/// `access_token` if given. With `lease_ends`, the POST starts only if
/// at least [`POST_TIME`] is left before it.
///
/// # Errors
/// The holder's DID cannot be resolved, has no credential service, or the
/// call fails ([`SendError::Holder`]); the token cannot be signed
/// ([`SendError::Signing`]); too little of the lease is left
/// ([`SendError::LeaseEnding`]).
pub async fn post_to_holder(
    issuer: &Issuer,
    holder: &str,
    path: &str,
    body: &Value,
    access_token: Option<&str>,
    lease_ends: Option<Instant>,
) -> Result<(), SendError> {
    let document = issuer
        .directory
        .did_document(holder)
        .await
        .map_err(|e| SendError::Holder(format!("cannot resolve {holder}: {e}")))?;
    let Some(service) = document.credential_service() else {
        return Err(SendError::Holder(format!(
            "{holder} has no CredentialService"
        )));
    };
    let url = format!("{}/{path}", service.trim_end_matches('/'));
    let times = TokenTimes {
        now: now_secs(),
        lifetime: TOKEN_SECONDS,
    };
    let unsigned = delivery_token(&issuer.did, holder, access_token, &new_uuid(), times)
        .map_err(|e| SendError::Signing(SignError::Failed(e.to_string())))?;
    let token = issuer.sign(&unsigned).await.map_err(SendError::Signing)?;
    // a slow DID document or key store left too little of the lease: a
    // POST now could still run when another replica takes the delivery
    // over and sends it too
    if let Some(lease_ends) = lease_ends
        && lease_ends.saturating_duration_since(Instant::now()) < POST_TIME
    {
        return Err(SendError::LeaseEnding);
    }
    issuer
        .sender
        .post_authorized(&url, body, &format!("Bearer {token}"))
        .await
        .map(|_answer| ())
        .map_err(SendError::Holder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_try_is_about_8_hours_after_the_first() {
        let total: u64 = (1..MAX_ATTEMPTS).map(retry_delay).sum();
        assert!(total > 7 * 3_600 && total < 9 * 3_600, "{total}");
    }

    #[test]
    fn only_a_refusal_by_the_holder_is_permanent() {
        for permanent in [
            "HTTP 400 Bad Request",
            "HTTP 403 Forbidden",
            "HTTP 404 Not Found",
        ] {
            assert!(is_permanent(permanent), "{permanent}");
        }
        for passing in [
            "HTTP 401 Unauthorized",
            "HTTP 408 Request Timeout",
            "HTTP 429 Too Many Requests",
            "HTTP 500 Internal Server Error",
            "HTTP 503 Service Unavailable",
            "no answer within 30s",
            "cannot resolve did:web:holder.example: HTTP 404 Not Found",
            "did:web:holder.example has no CredentialService",
        ] {
            assert!(!is_permanent(passing), "{passing}");
        }
    }
}
