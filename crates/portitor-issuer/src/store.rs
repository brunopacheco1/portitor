// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! What the issuer keeps (ADR 0018, "Storage"): the registered
//! participants, the credential requests and where they stand, the issued
//! credentials (id, holder, definition, status list position, dates; not
//! the signed JWT), the outbox of deliveries (ADR 0007) with the lease of
//! the process that sends each one (TD-57), the signed status lists
//! (TD-51), and the token ids callers used (TD-09). [`IssuerStore`] is
//! the port; [`DatabaseStore`] the adapter, on PostgreSQL (several
//! replicas) or a `SQLite` file (one process).
//!
//! Which credentials are revoked is the status list: a list is signed
//! from the revoked credentials and stored with each revocation, in one
//! transaction, so the two cannot disagree.

use portitor_dcp::credential::Profile;
use portitor_dcp::message::RequestStatus;
use portitor_runtime::database::DbError;
use portitor_runtime::used_tokens::UsedTokenStore;
use serde_json::{Map, Value};

mod database;
mod migrations;

pub use database::{DatabaseStore, IssuerSchema};
pub use migrations::MIGRATIONS;

/// A store operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("store: {0}")]
pub struct StoreError(pub String);

/// Lets `?` turn a database error into a [`StoreError`] by itself.
impl From<DbError> for StoreError {
    fn from(e: DbError) -> Self {
        Self(e.message)
    }
}

/// A participant the authority registered: only these get credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Participant {
    /// The participant's DID.
    pub did: String,
    /// What the authority says about it, for example `{"role":
    /// "provider"}`. Free JSON, copied into the credentials whose
    /// definition names the claim, so it is kept as JSON.
    pub claims: Map<String, Value>,
    /// When it was registered, seconds since 1970.
    pub registered_at: u64,
}

/// A holder's credential request (DCP 6.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRequest {
    /// The issuer's id for the request.
    pub issuer_pid: String,
    /// Who asked: the `sub` of its token.
    pub holder_did: String,
    /// The holder's id for the request.
    pub holder_pid: String,
    /// The ids of the credentials asked for, as in the issuer metadata.
    pub credential_ids: Vec<String>,
    /// The access token the holder's token carried (`token` claim), sent
    /// back with the delivery. Forgotten once the delivery ends.
    pub access_token: Option<String>,
    /// Where it stands: `RECEIVED`, then `ISSUED` or `REJECTED`.
    pub status: RequestStatus,
    /// When it arrived, seconds since 1970.
    pub received_at: u64,
}

/// What became of the delivery of a request's credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryState {
    /// Waiting in the outbox, or being retried.
    Pending,
    /// The holder's Storage API took it.
    Delivered,
    /// Every attempt failed; the credentials stay issued.
    Failed,
}

impl DeliveryState {
    /// The text kept in the store and shown by the management API.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Delivered => "DELIVERED",
            Self::Failed => "FAILED",
        }
    }

    fn from_text(text: &str) -> Result<Self, StoreError> {
        match text {
            "PENDING" => Ok(Self::Pending),
            "DELIVERED" => Ok(Self::Delivered),
            "FAILED" => Ok(Self::Failed),
            other => Err(StoreError(format!("unknown delivery state {other}"))),
        }
    }
}

/// A credential the issuer issued. The signed JWT is not kept: the holder
/// has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedCredential {
    /// The credential's id (a `urn:uuid:`).
    pub id: String,
    /// The request it answered.
    pub issuer_pid: String,
    /// The holder's DID.
    pub holder_did: String,
    /// The definition it was issued from.
    pub definition_id: String,
    /// Its type, for example `MembershipCredential`.
    pub credential_type: String,
    /// Its profile; each profile has its own status list.
    pub profile: Profile,
    /// Its position in that status list.
    pub status_index: u64,
    /// Valid from, seconds since 1970.
    pub issued_at: u64,
    /// Valid until, seconds since 1970.
    pub expires_at: u64,
    /// When it was revoked, if it was.
    pub revoked_at: Option<u64>,
}

/// An issued credential with the state of its request's delivery, as the
/// management API lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedWithDelivery {
    /// The credential.
    pub credential: IssuedCredential,
    /// What became of its delivery.
    pub delivery: DeliveryState,
}

/// A `CredentialMessage` waiting in the outbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    /// The request it answers.
    pub issuer_pid: String,
    /// The holder to send it to.
    pub holder_did: String,
    /// The access token to send back, if the holder gave one.
    pub access_token: Option<String>,
    /// The message, as JSON.
    pub message: String,
    /// How many attempts failed so far.
    pub attempts: u32,
    /// When to try next, seconds since 1970.
    pub next_attempt_at: u64,
}

/// A lease on a delivery while a replica sends it (TD-57, as Eclipse
/// EDC's lease columns): who holds it and until when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    /// The id of the replica that holds it, made at its start.
    pub holder: String,
    /// When it ends, seconds since 1970. A replica that stopped while it
    /// held the lease leaves it to end; then another replica may take
    /// the delivery.
    pub until: u64,
}

/// What [`IssuerStore::revoke`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revocation {
    /// Revoked now; the list of this profile is signed again and stored.
    Revoked(Profile),
    /// It was revoked before; its list was stored with that revocation.
    AlreadyRevoked(Profile),
    /// No credential with this id.
    NotFound,
}

/// One credential to issue for a request: from which definition, in
/// which profile (each profile has its own status list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// The definition's id.
    pub definition_id: String,
    /// The definition's profile.
    pub profile: Profile,
}

/// What [`IssuerStore::issue`] needs besides the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IssueRules {
    /// The most credentials of one definition a holder may have that are
    /// neither revoked nor expired.
    pub max_active_per_holder: u64,
    /// The time, seconds since 1970: what has expired, and when the
    /// delivery is due.
    pub now: u64,
}

/// What [`IssuerStore::issue`] did. Only `Issued` wrote anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueOutcome {
    /// The request is `ISSUED`, its credentials recorded, its message in
    /// the outbox.
    Issued,
    /// The request is unknown or no longer `RECEIVED`.
    NotReceived,
    /// The holder has [`IssueRules::max_active_per_holder`] active
    /// credentials of this definition already.
    LimitReached(String),
    /// The status list of this profile has no free position.
    ListFull(Profile),
}

/// What [`SignCredentials`] returns: the signed credentials of one
/// request, ready to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedRequest {
    /// The credentials to record, one per [`Planned`] credential.
    pub records: Vec<IssuedCredential>,
    /// The `CredentialMessage` that carries them, as JSON, for the outbox.
    pub message_json: String,
}

/// Signs a request's credentials once their status list positions are
/// chosen: gets one position per [`Planned`] credential, in the same
/// order. [`IssuerStore::issue`] calls it inside its transaction.
///
/// Why a `dyn FnMut` and not a generic `impl FnMut`: the store is used as
/// `dyn IssuerStore` (the issuer holds an `Arc<dyn IssuerStore>`), and a
/// method of a trait used that way cannot be generic. `FnMut`, not `Fn`
/// or `FnOnce`: on PostgreSQL the transaction may run again after a
/// collision (`Database::transaction`), so the closure may be called more
/// than once, and it may keep state between the calls.
pub type SignCredentials<'a> = dyn FnMut(&[u64]) -> Result<SignedRequest, String> + 'a;

/// What [`SignStatusList`] returns: a status list credential, signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedStatusList {
    /// The credential, a JWT.
    pub credential: String,
    /// The id of the key that signed it.
    pub kid: String,
}

/// Signs the status list of a profile, given the positions of its
/// revoked credentials. [`IssuerStore::revoke`] and
/// [`IssuerStore::sign_status_list_if_needed`] call it inside their
/// transaction, so the list stored always has every revocation stored
/// with it. A `dyn FnMut` for the reason [`SignCredentials`] is one.
pub type SignStatusList<'a> = dyn FnMut(Profile, &[u64]) -> Result<SignedStatusList, String> + 'a;

/// Port: the issuer's storage. It keeps the used token ids too
/// ([`UsedTokenStore`]).
pub trait IssuerStore: UsedTokenStore + Send + Sync {
    /// Registers a participant. Returns false if the DID is registered
    /// already (nothing changes).
    ///
    /// # Errors
    /// The store fails.
    fn add_participant(&self, participant: &Participant) -> Result<bool, StoreError>;

    /// The participant with this DID, if registered.
    ///
    /// # Errors
    /// The store fails.
    fn participant(&self, did: &str) -> Result<Option<Participant>, StoreError>;

    /// Every registered participant, by DID.
    ///
    /// # Errors
    /// The store fails.
    fn participants(&self) -> Result<Vec<Participant>, StoreError>;

    /// Replaces the claims of a registered participant (TD-46), in one
    /// statement: two processes that replace them at once leave one of
    /// the two sets, whole. Credentials issued already keep their
    /// claims; a request decided from now on gets the new ones. Returns
    /// false if the DID is not registered (nothing changes).
    ///
    /// # Errors
    /// The store fails.
    fn replace_claims(&self, did: &str, claims: &Map<String, Value>) -> Result<bool, StoreError>;

    /// Removes a registration. Issued credentials stay valid until
    /// revoked. Returns false if there was none.
    ///
    /// # Errors
    /// The store fails.
    fn delete_participant(&self, did: &str) -> Result<bool, StoreError>;

    /// Records a new request. Returns false if the same holder made a
    /// request with the same `holder_pid` before (nothing is recorded).
    ///
    /// # Errors
    /// The store fails.
    fn add_request(&self, request: &CredentialRequest) -> Result<bool, StoreError>;

    /// The request with this `issuer_pid`, if any.
    ///
    /// # Errors
    /// The store fails.
    fn request(&self, issuer_pid: &str) -> Result<Option<CredentialRequest>, StoreError>;

    /// The `issuer_pid` of every request still `RECEIVED` (to decide after
    /// a restart).
    ///
    /// # Errors
    /// The store fails.
    fn received_requests(&self) -> Result<Vec<String>, StoreError>;

    /// Rejects a request that is still `RECEIVED`. Returns false if it is
    /// not (unknown, or decided already).
    ///
    /// # Errors
    /// The store fails.
    fn reject(&self, issuer_pid: &str) -> Result<bool, StoreError>;

    /// Issues a request that is still `RECEIVED`, all in one transaction:
    /// checks the holder's limit for each planned credential, picks a
    /// random free position in its status list (W3C Bitstring Status List
    /// v1.0: "implementations SHOULD assign indexes randomly"), has
    /// `sign` sign them, then marks the request `ISSUED`, records the
    /// credentials and puts the message into the outbox, due at
    /// [`IssueRules::now`]. A position is never given twice, and none is
    /// used up when the request is not issued.
    ///
    /// # Errors
    /// The store or `sign` fails; then nothing is written.
    fn issue(
        &self,
        issuer_pid: &str,
        planned: &[Planned],
        rules: IssueRules,
        sign: &mut SignCredentials<'_>,
    ) -> Result<IssueOutcome, StoreError>;

    /// The deliveries due at `now`, oldest first, whether a process holds
    /// them or not. Only a read: to send one, claim it with
    /// [`IssuerStore::claim_due_delivery`].
    ///
    /// # Errors
    /// The store fails.
    fn due_deliveries(&self, now: u64) -> Result<Vec<Delivery>, StoreError>;

    /// Claims the oldest delivery due at `now` that no process holds: a
    /// lease for `lease.holder` until `lease.until` (TD-57). Of several
    /// processes that claim at once, one gets each delivery. A lease that
    /// has ended (its holder stopped before it finished) is taken over.
    /// `None` when no delivery is due and free.
    ///
    /// # Errors
    /// The store fails.
    fn claim_due_delivery(&self, now: u64, lease: Lease) -> Result<Option<Delivery>, StoreError>;

    /// When the outbox has work next: the earliest time a waiting
    /// delivery is due and its lease, if any, has ended.
    ///
    /// # Errors
    /// The store fails.
    fn next_delivery_at(&self) -> Result<Option<u64>, StoreError>;

    /// A delivery attempt failed: try again at `next_attempt_at`, and the
    /// lease of `holder` ends. Returns false, and changes nothing, when
    /// `holder` no longer holds the delivery (its lease ended and another
    /// process took it).
    ///
    /// # Errors
    /// The store fails.
    fn retry_later(
        &self,
        issuer_pid: &str,
        holder: &str,
        attempts: u32,
        next_attempt_at: u64,
    ) -> Result<bool, StoreError>;

    /// The delivery ended (`Delivered` or `Failed`): it leaves the outbox
    /// and the access token is forgotten. Returns false, and changes
    /// nothing, when `holder` no longer holds the delivery.
    ///
    /// # Errors
    /// The store fails.
    fn end_delivery(
        &self,
        issuer_pid: &str,
        holder: &str,
        state: DeliveryState,
    ) -> Result<bool, StoreError>;

    /// The issued credentials, newest first; only those of `holder` if
    /// given.
    ///
    /// # Errors
    /// The store fails.
    fn issued(&self, holder: Option<&str>) -> Result<Vec<IssuedWithDelivery>, StoreError>;

    /// Revokes a credential at `now`, and stores the status list of its
    /// profile signed again by `sign`, in one transaction (TD-51; as
    /// Eclipse EDC's `IssuerService` does): every process serves the new
    /// list at once. Revocation cannot be undone.
    ///
    /// # Errors
    /// The store or `sign` fails; then nothing is written.
    fn revoke(
        &self,
        id: &str,
        now: u64,
        sign: &mut SignStatusList<'_>,
    ) -> Result<Revocation, StoreError>;

    /// The signed status list credential of `profile`, as stored by
    /// [`IssuerStore::revoke`] or
    /// [`IssuerStore::sign_status_list_if_needed`].
    ///
    /// # Errors
    /// The store fails.
    fn status_list(&self, profile: Profile) -> Result<Option<SignedStatusList>, StoreError>;

    /// At start: signs the status list of `profile` with `sign` and
    /// stores it, when none is stored or the stored one was signed by
    /// another key than `kid` (a key rotation). Returns whether it signed.
    /// Several processes that start at once store one list.
    ///
    /// # Errors
    /// The store or `sign` fails; then nothing is written.
    fn sign_status_list_if_needed(
        &self,
        profile: Profile,
        kid: &str,
        sign: &mut SignStatusList<'_>,
    ) -> Result<bool, StoreError>;

    /// The positions of the revoked credentials of `profile`.
    ///
    /// # Errors
    /// The store fails.
    fn revoked_indexes(&self, profile: Profile) -> Result<Vec<u64>, StoreError>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod poison_tests;
