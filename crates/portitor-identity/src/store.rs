// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! What the identity component keeps (ADR 0015, "Storage"): the
//! participant's credentials as received, the credential requests it
//! waits on, the offers issuers sent, and the token ids its callers used
//! (TD-09). [`IdentityStore`] is the port; [`DatabaseStore`] the adapter,
//! on PostgreSQL (several replicas) or a `SQLite` file (one process).

use portitor_dcp::credential::Profile;
use portitor_dcp::message::CredentialObject;
use portitor_runtime::database::DbError;
use portitor_runtime::leases::LeaseStore;
use portitor_runtime::used_tokens::UsedTokenStore;

mod database;
mod migrations;

pub use database::{DatabaseStore, IdentitySchema};
pub use migrations::MIGRATIONS;

/// A store operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("store: {0}")]
pub struct StoreError(pub String);

/// Lets `?` turn a database error into a [`StoreError`] by itself, so the
/// SQL calls below need no `.map_err(...)`.
impl From<DbError> for StoreError {
    fn from(e: DbError) -> Self {
        Self(e.message)
    }
}

/// A credential the participant holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCredential {
    /// The credential's `id`, or one Portitor gave it if it had none.
    pub id: String,
    /// The issuer's DID.
    pub issuer: String,
    /// Its types, for example `["VerifiableCredential", "MembershipCredential"]`.
    pub types: Vec<String>,
    /// Its DCP profile.
    pub profile: Profile,
    /// When it expires, seconds since 1970, if it does.
    pub expires_at: Option<i64>,
    /// The request it answered.
    pub holder_pid: String,
    /// The credential as received (a JWT).
    pub jwt: String,
    /// What the last check of its status lists found, and when (1.4,
    /// TD-20); none until one found an answer. Written only by
    /// [`IdentityStore::record_credential_status`]; ignored when a
    /// credential is stored.
    pub last_status_check: Option<CheckedStatus>,
}

/// What the status lists of a held credential say (TD-20). A credential
/// without status entries is [`HeldStatus::Valid`] once checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldStatus {
    /// No status bit is set.
    Valid,
    /// Its bit in a `revocation` list is set: it ends for good, and is
    /// not checked again (TD-79).
    Revoked,
    /// Its bit in a `suspension` list is set: it may come back when the
    /// issuer clears the bit.
    Suspended,
    /// Its status cannot be checked or understood, and not for a passing
    /// reason: a list is gone (404), signed by another party, or not a
    /// status list for it; its issuer's DID document cannot be used; it
    /// has too many status entries; or a bit is set in a list whose
    /// purpose is neither `revocation` nor `suspension` (TD-79). A
    /// verifier refuses such a credential, and the whole presentation
    /// with it, as it does a revoked one. It may come back when its lists
    /// can be read again, or the bit is cleared.
    Uncheckable,
}

impl HeldStatus {
    /// How it is written: `VALID`, `REVOKED`, `SUSPENDED` or
    /// `UNCHECKABLE`.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Valid => "VALID",
            Self::Revoked => "REVOKED",
            Self::Suspended => "SUSPENDED",
            Self::Uncheckable => "UNCHECKABLE",
        }
    }

    fn from_text(text: &str) -> Result<Self, StoreError> {
        match text {
            "VALID" => Ok(Self::Valid),
            "REVOKED" => Ok(Self::Revoked),
            "SUSPENDED" => Ok(Self::Suspended),
            "UNCHECKABLE" => Ok(Self::Uncheckable),
            other => Err(StoreError(format!("unknown credential status {other}"))),
        }
    }

    /// Whether a credential in this state is shown to verifiers: not when
    /// revoked, suspended or uncheckable, as a verifier would refuse the
    /// whole presentation (DCP v1.0.1, 5.4.3, step 8).
    #[must_use]
    pub fn is_presented(self) -> bool {
        match self {
            Self::Valid => true,
            Self::Revoked | Self::Suspended | Self::Uncheckable => false,
        }
    }
}

/// A recorded status check of a held credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedStatus {
    /// What the status lists said.
    pub state: HeldStatus,
    /// When they were read, seconds since 1970.
    pub checked_at: u64,
}

/// Where a credential request stands. Only a request that is still
/// `Requested` takes a delivery; the issuer's answer, `Issued` or
/// `Rejected`, closes it (ADR 0015). A renewal is a new request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStatus {
    /// Waiting for the issuer.
    Requested,
    /// The issuer delivered credentials.
    Issued,
    /// The issuer refused.
    Rejected,
}

impl RequestStatus {
    /// How the status is written: `REQUESTED`, `ISSUED` or `REJECTED`.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Requested => "REQUESTED",
            Self::Issued => "ISSUED",
            Self::Rejected => "REJECTED",
        }
    }

    fn from_text(text: &str) -> Result<Self, StoreError> {
        match text {
            "REQUESTED" => Ok(Self::Requested),
            "ISSUED" => Ok(Self::Issued),
            "REJECTED" => Ok(Self::Rejected),
            other => Err(StoreError(format!("unknown request status {other}"))),
        }
    }
}

/// A credential request the participant made, so the Storage API knows
/// which `CredentialMessage` to accept (DCP 6.5: `holderPid`).
///
/// A request is either sent to the issuer by this component (DCP 6.4,
/// with `credential_ids`, a status URL and an access token), or only
/// recorded, for an issuer that is asked out of band (the DCP TCK, the
/// test credential tool).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRequest {
    /// The holder's id of the request.
    pub holder_pid: String,
    /// The issuer that may answer it.
    pub issuer: String,
    /// Where it stands.
    pub status: RequestStatus,
    /// The ids (in the issuer's metadata) of the credentials asked for;
    /// empty for a request that was only recorded.
    pub credential_ids: Vec<String>,
    /// Where the issuer serves the request's status (the `Location` of
    /// its `201 Created`, DCP 6.4 and 6.8), once known.
    pub status_url: Option<String>,
    /// The `jti` of the access token sent to the issuer in the `token`
    /// claim (DCP 6.1); its delivery must carry this token back. None for
    /// a request that was only recorded.
    pub access_token_id: Option<String>,
    /// When the request was made, seconds since 1970 (0 for requests
    /// recorded before 0.6).
    pub created_at: u64,
    /// The issuer's id of the request (`issuerPid`), from its delivery,
    /// once delivered.
    pub issuer_pid: Option<String>,
    /// Why the issuer's answer to the request is not known (no answer in
    /// time, or a server error): the issuer may have taken it, so a
    /// delivery is still accepted. None once the issuer answered.
    pub send_error: Option<String>,
}

impl CredentialRequest {
    /// A request for `issuer`, still open, with nothing sent yet.
    #[must_use]
    pub fn recorded(holder_pid: String, issuer: String, created_at: u64) -> Self {
        Self {
            holder_pid,
            issuer,
            status: RequestStatus::Requested,
            credential_ids: Vec::new(),
            status_url: None,
            access_token_id: None,
            created_at,
            issuer_pid: None,
            send_error: None,
        }
    }
}

/// What became of a delivery given to [`IdentityStore::deliver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivered {
    /// The answer closed the request; its credentials are stored.
    Stored,
    /// The same answer (same `issuerPid` and status) closed the request
    /// before: the issuer sent it again, for example because our first
    /// reply was lost. Nothing is stored twice.
    Repeated,
}

/// An issuer's answer to a request: its id of the request and the
/// status it gave (DCP 6.5, `CredentialMessage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer<'a> {
    /// The issuer's id of the request (`issuerPid`).
    pub issuer_pid: &'a str,
    /// `Issued` or `Rejected`.
    pub status: RequestStatus,
}

/// One credential an issuer offered (DCP 6.6).
#[derive(Debug, Clone, PartialEq)]
pub struct StoredOffer {
    /// The issuer's DID.
    pub issuer: String,
    /// The offered credential, as the issuer described it.
    pub credential: CredentialObject,
    /// When the offer arrived, seconds since 1970.
    pub received_at: u64,
}

/// Port: the identity component's storage. It keeps the used token ids
/// ([`UsedTokenStore`]) and the leases ([`LeaseStore`]) too.
pub trait IdentityStore: UsedTokenStore + LeaseStore + Send + Sync {
    /// Records a new request. Returns false if one with the same
    /// `holder_pid` exists already.
    ///
    /// # Errors
    /// The store fails.
    fn add_request(&self, request: &CredentialRequest) -> Result<bool, StoreError>;

    /// The request with this `holder_pid`, if any.
    ///
    /// # Errors
    /// The store fails.
    fn request(&self, holder_pid: &str) -> Result<Option<CredentialRequest>, StoreError>;

    /// Every request, newest first.
    ///
    /// # Errors
    /// The store fails.
    fn requests(&self) -> Result<Vec<CredentialRequest>, StoreError>;

    /// Keeps where the issuer serves the status of request `holder_pid`.
    ///
    /// # Errors
    /// The store fails.
    fn set_status_url(&self, holder_pid: &str, status_url: &str) -> Result<(), StoreError>;

    /// Keeps why the issuer's answer to request `holder_pid` is not
    /// known; the request stays open.
    ///
    /// # Errors
    /// The store fails.
    fn set_send_error(&self, holder_pid: &str, reason: &str) -> Result<(), StoreError>;

    /// Removes request `holder_pid` if it is still open, so a late
    /// delivery for it is refused; used when the issuer refused it, or
    /// was never asked. Returns false if there was no open request.
    ///
    /// # Errors
    /// The store fails.
    fn withdraw_request(&self, holder_pid: &str) -> Result<bool, StoreError>;

    /// Records an issuer's answer (`issuer_pid`, `status`) to a request
    /// that is still [`RequestStatus::Requested`], with the credentials it
    /// delivered, all at once; the answer closes the request. A credential
    /// with the `id` of one already held from the same issuer replaces
    /// it. The same answer again, for a request it closed, is
    /// [`Delivered::Repeated`] and stores nothing.
    ///
    /// # Errors
    /// The store fails, the request is unknown or closed by another
    /// answer, or a credential has the `id` of one from another issuer.
    /// Then nothing is stored.
    fn deliver(
        &self,
        holder_pid: &str,
        answer: Answer<'_>,
        credentials: &[StoredCredential],
    ) -> Result<Delivered, StoreError>;

    /// Every credential held.
    ///
    /// # Errors
    /// The store fails.
    fn credentials(&self) -> Result<Vec<StoredCredential>, StoreError>;

    /// Deletes a credential. Returns false if there was none with `id`.
    ///
    /// # Errors
    /// The store fails.
    fn delete_credential(&self, id: &str) -> Result<bool, StoreError>;

    /// Records what the status lists of credential `id` said (TD-20),
    /// if it is still the credential `jwt`: one replaced or deleted
    /// while its lists were read is left alone. A recorded
    /// [`HeldStatus::Revoked`] is never overwritten (TD-79): a revocation
    /// is for good, also when a late round on another replica read the
    /// lists before it. Returns whether it was recorded.
    ///
    /// # Errors
    /// The store fails.
    fn record_credential_status(
        &self,
        id: &str,
        jwt: &str,
        status: CheckedStatus,
    ) -> Result<bool, StoreError>;

    /// Records offered credentials. An offer of the same credential id by
    /// the same issuer replaces the earlier one, so a repeated offer
    /// changes nothing.
    ///
    /// # Errors
    /// The store fails.
    fn record_offer(
        &self,
        issuer: &str,
        offered: &[CredentialObject],
        received_at: u64,
    ) -> Result<(), StoreError>;

    /// Every offer recorded, newest first.
    ///
    /// # Errors
    /// The store fails.
    fn offers(&self) -> Result<Vec<StoredOffer>, StoreError>;

    /// Replaces the credentials of the last Gaia-X compliance run (those
    /// whose `holder_pid` starts with [`GAIAX_HOLDER_PID_PREFIX`]) with
    /// `credentials`, all at once (ADR 0021). A credential with the `id`
    /// of one held from another issuer is not replaced.
    ///
    /// # Errors
    /// The store fails, or a credential has the `id` of one from another
    /// issuer. Then nothing is changed.
    fn replace_gaiax_credentials(&self, credentials: &[StoredCredential])
    -> Result<(), StoreError>;

    /// Records that a Gaia-X compliance run started at `started_at`, and
    /// returns its id. Only the last [`GAIAX_RUNS_KEPT`] runs are kept.
    ///
    /// # Errors
    /// The store fails.
    fn start_gaiax_run(&self, started_at: u64) -> Result<i64, StoreError>;

    /// Records how run `id` ended.
    ///
    /// # Errors
    /// The store fails.
    fn finish_gaiax_run(
        &self,
        id: i64,
        finished_at: u64,
        outcome: RunOutcome,
        error: Option<&str>,
    ) -> Result<(), StoreError>;

    /// Marks the runs still `RUNNING` as failed at `now`: the process that
    /// ran them stopped. Call it only while holding the lease of the runs
    /// (TD-56): then no other process runs one. Returns how many.
    ///
    /// # Errors
    /// The store fails.
    fn abandon_gaiax_runs(&self, now: u64) -> Result<usize, StoreError>;

    /// The last `limit` Gaia-X compliance runs, newest first.
    ///
    /// # Errors
    /// The store fails.
    fn gaiax_runs(&self, limit: usize) -> Result<Vec<GaiaxRun>, StoreError>;
}

/// The `holder_pid` of the credentials a Gaia-X compliance run stores
/// starts with this, followed by the credential's name (`legal-person`,
/// `terms-and-conditions`, `registration-number`, `compliance`).
pub const GAIAX_HOLDER_PID_PREFIX: &str = "gaiax:";

/// How many Gaia-X compliance runs are kept.
pub const GAIAX_RUNS_KEPT: i64 = 100;

/// How a Gaia-X compliance run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// Still running.
    Running,
    /// The compliance credential was received, checked and stored.
    Succeeded,
    /// It failed; the credentials stored before stay.
    Failed,
}

impl RunOutcome {
    /// How the outcome is written: `RUNNING`, `SUCCEEDED` or `FAILED`.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Running => "RUNNING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
        }
    }

    fn from_text(text: &str) -> Result<Self, StoreError> {
        match text {
            "RUNNING" => Ok(Self::Running),
            "SUCCEEDED" => Ok(Self::Succeeded),
            "FAILED" => Ok(Self::Failed),
            other => Err(StoreError(format!("unknown run outcome {other}"))),
        }
    }
}

/// One Gaia-X compliance run (ADR 0021).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GaiaxRun {
    /// The run's id, counting up.
    pub id: i64,
    /// When it started, seconds since 1970.
    pub started_at: u64,
    /// When it ended, seconds since 1970; none while it runs.
    pub finished_at: Option<u64>,
    /// How it ended.
    pub outcome: RunOutcome,
    /// Why it failed.
    pub error: Option<String>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod poison_tests;
