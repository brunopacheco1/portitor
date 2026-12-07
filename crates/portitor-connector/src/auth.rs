// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! DSP caller authentication with DCP (ADR 0016).
//!
//! Two ports, so tests and the TCK build can swap the adapters:
//!
//! - [`CallerVerifier`]: who is calling, and with which credentials?
//!   Every DSP endpoint (provider endpoints and consumer callbacks; not
//!   `/.well-known/dspace-version`, not the data plane) runs it through
//!   [`require_caller`] before the handler. The adapter
//!   [`dcp::DcpVerifier`] follows DCP v1.0.1: it checks the caller's
//!   self-issued ID token and asks the caller's Credential Service for a
//!   `MembershipCredential`. On the routes whose answer depends on a
//!   policy ([`is_policy_route`]: catalog and dataset requests, contract
//!   requests, negotiation events, transfer requests), [`require_caller`]
//!   checks only the token and passes on a [`PendingCaller`]; the handler
//!   reads the message, works out the scopes the policy needs, and
//!   [`CallerVerifier::complete`] asks the Credential Service once, for
//!   the configured scopes and those (ADR 0045, R-52).
//! - [`Prover`]: the `Authorization` header for each DSP request we send.
//!   The adapter [`sts::StsProver`] asks our identity's Secure Token
//!   Service for a fresh token for each request, letting the
//!   counter-party read the configured credentials, and those an offer's
//!   constraints need.
//!
//! [`AuthSettings`] reads the configuration and [`dcp_adapters`] builds
//! both adapters.
//!
//! Two additions of 1.1:
//!
//! - The check keeps the caller's `MembershipCredential`s
//!   ([`Membership`]: issuer, end of validity, status entries), so the
//!   data plane can check them again on every `/data` request
//!   ([`CallerVerifier::check_membership`]; ADR 0027, section 7.2).
//! - A caller whose token is valid but whose credentials no longer pass
//!   ([`VerifyError::NotAMember`]) may still end a transfer it shares
//!   with us: [`require_caller`] lets it reach the transfer termination
//!   routes only, marked [`Caller::without_membership`] (TD-47; ADR 0016,
//!   amended in 1.1).

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use portitor_dcp::gaiax::{COMPLIANCE_SCOPE_TYPE, LEGAL_PERSON_SCOPE_TYPE};
use portitor_dcp::scope::{Scope, VC_ID, merge_scopes};
use portitor_dcp::status_list::StatusEntry;
pub use portitor_dcp::trust::IssuerTypes;
use portitor_dsp::CatalogError;
use portitor_dsp::negotiation::ContractNegotiationError;
use portitor_dsp::policy::{CallerCredentials, CredentialTypes, HeldCredential, MEMBERSHIP};
use portitor_dsp::transfer::TransferError;
use portitor_runtime::BoxFuture;
use portitor_runtime::api_key::problem;
use portitor_runtime::did::ResolveError;
use portitor_runtime::settings::{self, comma_list};
use portitor_runtime::telemetry::metrics::{self, Refusal};
use serde::{Deserialize, Serialize};

pub mod dcp;
mod dcp_settings;
pub mod sts;

pub use dcp_settings::AuthSettings;

/// The same as [`BoxFuture`], which the ports below return. Kept as a
/// public name of this crate; new code writes `BoxFuture`.
pub type AuthFuture<'a, T> = BoxFuture<'a, T>;

/// A DSP request's caller, as [`require_caller`] proved it. The handlers
/// take it from the request.
#[derive(Clone, PartialEq, Eq)]
pub struct Caller {
    /// The proven participant id (DID).
    pub id: String,
    /// The caller's credentials that the check verified (trusted issuer,
    /// about the caller, valid now, not revoked): those of the configured
    /// scopes.
    pub credentials: Vec<HeldCredential>,
    /// The caller's `MembershipCredential`s that the check verified, as
    /// the data plane checks them again (ADR 0027, section 7.2). Empty
    /// for a caller [`Caller::without_membership`], and for adapters that
    /// do not read credentials.
    pub memberships: Vec<Membership>,
    /// The access token from the caller's ID token, which lets us query its
    /// Credential Service again (ADR 0019); `None` when there is none.
    access_token: Option<String>,
    /// Why the caller's credentials did not pass, when its token did
    /// (TD-47): such a caller reaches only the transfer termination
    /// routes. `None` for a caller that passed every check.
    refused_membership: Option<String>,
}

/// One `MembershipCredential` of a caller, as the check verified it:
/// enough to check it again later without the caller (ADR 0027, section
/// 7.2). Kept with the data flow of each transfer the caller asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Membership {
    /// The issuer's DID; it must stay in `PORTITOR_TRUSTED_ISSUERS`.
    pub issuer: String,
    /// When it stops being valid, in seconds since 1970; `None` when it
    /// states no end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<i64>,
    /// Its `credentialStatus` entries: where its revocation and
    /// suspension bits are.
    #[serde(default)]
    pub status: Vec<StatusEntry>,
    /// Its types (`MembershipCredential` and any other), so the check
    /// again asks whether the issuer is still trusted for each of them, as
    /// the first check did (`PORTITOR_TRUSTED_ISSUER_TYPES`, R-48). Empty
    /// for a membership kept before 1.4: then `MembershipCredential` only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
}

/// How often a running download is checked again by default: once a
/// minute (ADR 0027, section 7.2;
/// [`CallerVerifier::membership_recheck_interval`]).
pub const DEFAULT_RECHECK: Duration = Duration::from_secs(60);

impl Caller {
    /// A caller known by `id` only, with no credentials and no access
    /// token (tests, and the TCK's fixed header).
    #[must_use]
    pub fn new(id: &str) -> Self {
        Self::with_credentials(id, Vec::new())
    }

    /// A caller with verified `credentials`, but no access token to ask
    /// for more.
    #[must_use]
    pub fn with_credentials(id: &str, credentials: Vec<HeldCredential>) -> Self {
        Self {
            id: id.to_owned(),
            credentials,
            memberships: Vec::new(),
            access_token: None,
            refused_membership: None,
        }
    }

    /// The same caller, holding `memberships` (for adapters other than
    /// [`dcp::DcpVerifier`], and tests).
    #[must_use]
    pub fn with_memberships(self, memberships: Vec<Membership>) -> Self {
        Self {
            memberships,
            ..self
        }
    }

    /// A caller whose token is valid, so `id` is proven, but whose
    /// credentials did not pass, for `reason` (TD-47). It has no
    /// credentials, and [`require_caller`] lets it reach the transfer
    /// termination routes only.
    #[must_use]
    pub fn refused_membership(id: &str, reason: &str) -> Self {
        Self {
            refused_membership: Some(reason.to_owned()),
            ..Self::new(id)
        }
    }

    /// Why the caller's credentials did not pass, if they did not: see
    /// [`Caller::refused_membership`]. `None` for a member.
    #[must_use]
    pub fn without_membership(&self) -> Option<&str> {
        self.refused_membership.as_deref()
    }

    /// The same caller, with `access_token` for its Credential Service
    /// (for adapters other than [`dcp::DcpVerifier`], and tests).
    #[must_use]
    pub fn with_access_token(self, access_token: &str) -> Self {
        Self {
            access_token: Some(access_token.to_owned()),
            ..self
        }
    }

    /// The access token for the caller's Credential Service, if any.
    #[must_use]
    pub fn access_token(&self) -> Option<&str> {
        self.access_token.as_deref()
    }
}

impl std::fmt::Debug for Caller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never the access token
        f.debug_struct("Caller")
            .field("id", &self.id)
            .field("credentials", &self.credentials.len())
            .field("memberships", &self.memberships.len())
            .field("refused_membership", &self.refused_membership)
            .finish_non_exhaustive()
    }
}

/// A caller whose token is checked, but not yet its credentials (ADR
/// 0045). [`require_caller`] passes it to the handlers of the policy
/// routes ([`is_policy_route`]). It gives a handler nothing to act on but
/// the proven DID, to look up what the policy needs; only
/// [`CallerVerifier::complete`] turns it into a [`Caller`], with one
/// presentation query that also checks the membership. So a policy
/// route cannot reach a process without the membership check.
#[derive(Clone)]
pub struct PendingCaller {
    /// The proven DID: the token's signature, issuer and audience passed.
    id: String,
    /// What the verifier needs to finish the check.
    stage: Stage,
}

/// How far a [`PendingCaller`] was checked.
#[derive(Clone)]
enum Stage {
    /// Fully checked already: adapters that make no presentation query
    /// (the TCK's fixed header, test doubles) check everything at once.
    Done(Box<Caller>),
    /// The ID token passed; the presentation query is still to be made,
    /// with the access token from the ID token (DCP v1.0.1,
    /// "Verifiable Presentation Access Token").
    Token {
        /// The caller's DID document.
        document: Arc<portitor_dcp::DidDocument>,
        /// The access token for the caller's Credential Service.
        access_token: String,
    },
}

impl PendingCaller {
    /// A caller that is fully checked already, `caller`: what
    /// [`CallerVerifier::check_token`] gives by default.
    #[must_use]
    pub fn checked(caller: Caller) -> Self {
        Self {
            id: caller.id.clone(),
            stage: Stage::Done(Box::new(caller)),
        }
    }

    /// A caller whose ID token passed: `document` is its DID document,
    /// `access_token` the token for its Credential Service.
    pub(crate) fn with_token(
        document: Arc<portitor_dcp::DidDocument>,
        access_token: String,
    ) -> Self {
        Self {
            id: document.id.clone(),
            stage: Stage::Token {
                document,
                access_token,
            },
        }
    }

    /// The proven DID. Only to look up what to ask for (for example the
    /// offer of a negotiation); the caller is not a member until
    /// [`CallerVerifier::complete`] says so.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The caller, when it was fully checked already
    /// ([`PendingCaller::checked`]); otherwise the pending caller back.
    ///
    /// # Errors
    ///
    /// The pending caller itself, when a presentation query is still to
    /// be made.
    pub fn into_checked(self) -> Result<Caller, Self> {
        match self.stage {
            Stage::Done(caller) => Ok(*caller),
            Stage::Token { .. } => Err(self),
        }
    }

    /// The DID document and access token of a caller whose ID token
    /// passed; `None` for one fully checked already.
    pub(crate) fn token(&self) -> Option<(&Arc<portitor_dcp::DidDocument>, &str)> {
        match &self.stage {
            Stage::Done(_) => None,
            Stage::Token {
                document,
                access_token,
            } => Some((document, access_token)),
        }
    }
}

impl std::fmt::Debug for PendingCaller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never the access token
        let stage = match self.stage {
            Stage::Done(_) => "checked",
            Stage::Token { .. } => "token checked",
        };
        f.debug_struct("PendingCaller")
            .field("id", &self.id)
            .field("stage", &stage)
            .finish()
    }
}

/// Why [`CallerVerifier::verify`] did not accept a caller. The text
/// says why; it goes to the log, never to the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    /// The caller is refused: no token or a bad one, a replayed token, an
    /// invalid or revoked credential, an untrusted issuer, or a service
    /// of the caller that answered with a final error (such as 404).
    /// [`require_caller`] answers HTTP 404, or 401 on the catalog routes.
    Rejected(String),
    /// The check could not finish: a service it needs (the caller's DID
    /// document or Credential Service, an issuer's DID document or status
    /// list, our own STS) did not answer in time, or answered 408, 429 or
    /// 5xx. The caller may be fine. [`require_caller`] answers HTTP 503,
    /// so the caller can try again later.
    Unavailable(String),
    /// The caller's token is valid, so its DID `caller` is proven, but its
    /// credentials did not pass (`reason`): no `MembershipCredential` from
    /// a trusted issuer, a revoked or expired one, an invalid
    /// presentation, or a Credential Service that refused. Refused like
    /// [`VerifyError::Rejected`], except on the transfer termination
    /// routes (TD-47, [`require_caller`]).
    NotAMember {
        /// The proven DID.
        caller: String,
        /// Why its credentials did not pass.
        reason: String,
    },
}

impl VerifyError {
    /// [`VerifyError::Unavailable`] when `temporary`, otherwise
    /// [`VerifyError::Rejected`].
    #[must_use]
    pub fn new(reason: String, temporary: bool) -> Self {
        if temporary {
            Self::Unavailable(reason)
        } else {
            Self::Rejected(reason)
        }
    }

    /// Whether trying again later may help ([`VerifyError::Unavailable`]).
    #[must_use]
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::Rejected(_) | Self::NotAMember { .. } => false,
            Self::Unavailable(_) => true,
        }
    }

    /// Why, for the log.
    #[must_use]
    pub fn reason(&self) -> &str {
        match self {
            Self::Rejected(reason)
            | Self::Unavailable(reason)
            | Self::NotAMember { reason, .. } => reason,
        }
    }
}

impl std::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

/// Lets `?` turn a text error into a [`VerifyError::Rejected`]: a check
/// that fails with text refuses the caller. Only the fetches mark a
/// failure as temporary, explicitly.
impl From<String> for VerifyError {
    fn from(reason: String) -> Self {
        Self::Rejected(reason)
    }
}

/// As `From<String>`, for fixed texts.
impl From<&str> for VerifyError {
    fn from(reason: &str) -> Self {
        Self::Rejected(reason.to_owned())
    }
}

/// Lets `?` turn a failed DID resolution into a [`VerifyError`]:
/// temporary when the DID's host did not answer or answered 408, 429 or
/// 5xx ([`ResolveError::is_temporary`]), a rejection otherwise.
impl From<ResolveError> for VerifyError {
    fn from(error: ResolveError) -> Self {
        let temporary = error.is_temporary();
        Self::new(error.reason, temporary)
    }
}

/// Port: who sent a DSP request.
pub trait CallerVerifier: Send + Sync {
    /// Checks `authorization`, the request's `Authorization` header, and
    /// returns the caller, with its verified credentials.
    ///
    /// # Errors
    ///
    /// The caller is refused ([`VerifyError::Rejected`]), or could not be
    /// checked now ([`VerifyError::Unavailable`]).
    fn verify<'a>(
        &'a self,
        authorization: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Caller, VerifyError>>;

    /// The first half of [`CallerVerifier::verify`]: checks the token in
    /// `authorization` only, and makes no presentation query (ADR 0045).
    /// By default it runs [`CallerVerifier::verify`] whole, which is right
    /// for an adapter that queries nothing.
    ///
    /// # Errors
    ///
    /// As [`CallerVerifier::verify`].
    fn check_token<'a>(
        &'a self,
        authorization: Option<&'a str>,
    ) -> BoxFuture<'a, Result<PendingCaller, VerifyError>> {
        Box::pin(async move {
            let caller = self.verify(authorization).await?;
            Ok(PendingCaller::checked(caller))
        })
    }

    /// The second half: the one presentation query for `pending`, with the
    /// configured scopes and `scopes`, those a policy needs (ADR 0019,
    /// ADR 0045), checked like [`CallerVerifier::verify`] checks its own,
    /// the membership included. By default the caller
    /// [`PendingCaller::checked`] holds, and a pending caller is refused.
    ///
    /// # Errors
    ///
    /// The query could not be made now ([`VerifyError::Unavailable`]: no
    /// answer, 408, 429 or 5xx), or the caller's credentials did not pass
    /// ([`VerifyError::NotAMember`], [`VerifyError::Rejected`]).
    fn complete<'a>(
        &'a self,
        pending: PendingCaller,
        scopes: &'a [String],
    ) -> BoxFuture<'a, Result<Caller, VerifyError>> {
        let _ = scopes;
        Box::pin(async move {
            pending
                .into_checked()
                .map_err(|_| VerifyError::from("this caller verifier cannot query credentials"))
        })
    }

    /// Checks `membership` again, without the caller: its issuer is
    /// still trusted, it has not expired, and no status bit is set (ADR
    /// 0027, section 7.2). The data plane calls it on every `/data`
    /// request, while a download runs, and before and while a push runs.
    /// The default refuses: an adapter that cannot check lets no data flow.
    ///
    /// # Errors
    ///
    /// The membership no longer holds ([`VerifyError::Rejected`]), or the
    /// check could not finish ([`VerifyError::Unavailable`]).
    fn check_membership<'a>(
        &'a self,
        membership: &'a Membership,
    ) -> BoxFuture<'a, Result<(), VerifyError>> {
        let _ = membership;
        Box::pin(async {
            Err(VerifyError::from(
                "this caller verifier cannot check a membership again",
            ))
        })
    }

    /// How often a running download is checked again with
    /// [`CallerVerifier::check_membership`]. Default [`DEFAULT_RECHECK`].
    fn membership_recheck_interval(&self) -> Duration {
        DEFAULT_RECHECK
    }
}

/// Port: how we authenticate ourselves on a DSP request.
pub trait Prover: Send + Sync {
    /// The `Authorization` header value for one request to the participant
    /// `audience` (its DID), for example `Bearer <token>`. The token lets
    /// `audience` read the configured scopes from our Credential Service,
    /// and `scopes` as well (the scopes an offer's credential constraints
    /// need, ADR 0019; usually none).
    ///
    /// # Errors
    ///
    /// No token could be had; the request is not sent.
    fn authorization<'a>(
        &'a self,
        audience: &'a str,
        scopes: &'a [String],
    ) -> BoxFuture<'a, Result<String, String>>;
}

/// What the domain evaluates a policy against for `caller` (ADR 0019):
/// the configured `types`, and the credentials its one presentation
/// query verified ([`CallerVerifier::complete`], ADR 0045).
#[must_use]
pub fn credentials_of(types: &CredentialTypes, caller: &Caller) -> CallerCredentials {
    CallerCredentials {
        understood: types.clone(),
        held: caller.credentials.clone(),
    }
}

/// [`CallerVerifier::complete`] for a handler of a policy route at
/// `path`: the caller, or the answer to send, as [`require_caller`]
/// answers on the other routes (503 when the check could not finish; 401
/// on the catalog routes, 404 on the others, when it was refused).
///
/// # Errors
///
/// The answer for a caller that could not be checked or was refused.
pub async fn complete_or_refuse(
    verifier: &dyn CallerVerifier,
    pending: PendingCaller,
    scopes: &[String],
    path: &str,
) -> Result<Caller, Response> {
    match verifier.complete(pending, scopes).await {
        Ok(caller) => Ok(caller),
        Err(error) => Err(refused(&error, path)),
    }
}

/// Adapter: refuses every caller. What [`crate::Ports::new`] starts with,
/// so a connector without a configured verifier is closed, not open.
#[derive(Debug, Clone, Copy, Default)]
pub struct RefuseAll;

impl CallerVerifier for RefuseAll {
    fn verify<'a>(&'a self, _: Option<&'a str>) -> BoxFuture<'a, Result<Caller, VerifyError>> {
        Box::pin(async { Err(VerifyError::from("no caller verifier configured")) })
    }
}

/// Adapter: has no tokens, so nothing is sent. What
/// [`crate::Ports::new`] starts with.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTokens;

impl Prover for NoTokens {
    fn authorization<'a>(
        &'a self,
        _: &'a str,
        _: &'a [String],
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async { Err("no token source configured".to_owned()) })
    }
}

/// The verifier chosen at start.
pub type AnyVerifier = Arc<dyn CallerVerifier>;

/// Middleware for every DSP route: runs the verifier, and either passes
/// the request on with its [`Caller`], or answers as below. On a policy
/// route ([`is_policy_route`]) it checks the token only
/// ([`CallerVerifier::check_token`]) and passes a [`PendingCaller`]; the
/// handler finishes the check with [`complete_or_refuse`], which answers
/// the same way (ADR 0045).
///
/// - when the caller is refused ([`VerifyError::Rejected`]): HTTP 404 on
///   the negotiation and transfer routes, HTTP 401 on the catalog routes
///   ([`refusal_status`]), with a DSP error that says no more than
///   "unauthorized";
/// - HTTP 503 with a problem body when the check could not finish
///   because a service it needs is down ([`VerifyError::Unavailable`]).
///   A partner's outbox tries a 503 again, but takes a 401 or a 404 as
///   final (ADR 0007), so a short outage at its issuer does not end a
///   negotiation.
///
/// One exception (TD-47; ADR 0016, amended in 1.1): a caller whose token
/// is valid but whose credentials did not pass
/// ([`VerifyError::NotAMember`]) reaches a transfer termination route,
/// as provider or consumer ([`is_transfer_termination`]), marked
/// [`Caller::without_membership`]. The handler accepts the termination
/// only when that DID is the transfer's counter-party; otherwise it
/// answers 404 as for any unknown transfer.
///
/// The reason goes to the log only (WARN), never the token.
pub async fn require_caller(
    State(verifier): State<AnyVerifier>,
    mut request: Request,
    next: Next,
) -> Response {
    let authorization = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    // the route's template, such as `/dsp/2025-1/negotiations/{pid}`:
    // which kind of check the route gets is decided by its template,
    // never by the ids in the path
    let template = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_default();
    if is_policy_route(&template) {
        // the token now; the credentials once the handler knows the
        // policy (ADR 0045)
        return match verifier.check_token(authorization).await {
            Ok(pending) => {
                request.extensions_mut().insert(pending);
                next.run(request).await
            }
            Err(error) => refused(&error, request.uri().path()),
        };
    }
    match verifier.verify(authorization).await {
        Ok(caller) => {
            request.extensions_mut().insert(caller);
            next.run(request).await
        }
        Err(VerifyError::NotAMember { caller, reason })
            if is_transfer_termination(request.uri().path()) =>
        {
            // the handler decides, and logs when it accepts (TD-47)
            let caller = Caller::refused_membership(&caller, &reason);
            request.extensions_mut().insert(caller);
            next.run(request).await
        }
        Err(error) => refused(&error, request.uri().path()),
    }
}

/// The routes whose answer depends on a policy, so the handler asks for
/// the caller's credentials once it has read the message (ADR 0045),
/// written as the router writes them: the catalog and dataset requests
/// (dataset access policies), new and counter contract requests (the
/// offer and its dataset's access policy), negotiation events (an
/// acceptance needs the offer's credentials) and transfer requests (the
/// agreement). Every other DSP route gets the whole check before its
/// handler runs, with the configured scopes.
const POLICY_ROUTES: &[&str] = &[
    "/catalog/request",
    "/catalog/datasets/{id}",
    "/negotiations/request",
    "/negotiations/{pid}/request",
    "/negotiations/{pid}/events",
    "/transfers/request",
];

/// Whether the route with the template `template` is a policy route
/// ([`POLICY_ROUTES`], below the DSP prefix). The consumer's callbacks
/// are below the callback prefix, so they never are.
#[must_use]
pub fn is_policy_route(template: &str) -> bool {
    match template.strip_prefix(crate::DSP_PATH) {
        Some(below_prefix) => POLICY_ROUTES.contains(&below_prefix),
        None => false,
    }
}

/// The answer to a caller that the check refused or could not finish,
/// at `path`, with its log line and metric: 503 when trying again may
/// help, otherwise [`unauthorized`] (401 on the catalog routes, 404 on
/// the others). The reason goes to the log only (WARN), never the token.
pub(crate) fn refused(error: &VerifyError, path: &str) -> Response {
    let reason = error.reason();
    if error.is_temporary() {
        tracing::warn!(%path, %reason, "DSP request not checked: a service the check needs is unavailable; answered 503");
        return check_unavailable();
    }
    let protocol = protocol_of(path);
    let status = refusal_status(protocol).as_u16();
    // the caller sees 404 on most routes, which looks like a
    // missing process: this line is where an operator finds why
    tracing::warn!(%path, %reason, status, "DSP request refused: caller not authenticated");
    metrics::dsp_request_refused(Refusal::Unauthenticated);
    unauthorized(protocol)
}

/// Whether `path` is a transfer termination route: the provider's
/// `/dsp/2025-1/transfers/{pid}/termination` or the consumer's
/// `/dsp/2025-1/callback/transfers/{pid}/termination` (TD-47).
fn is_transfer_termination(path: &str) -> bool {
    protocol_of(path) == Protocol::Transfer && path.ends_with("/termination")
}

/// HTTP 503 with a problem body: the caller could not be checked now.
/// No reason: it would tell the caller which service failed.
fn check_unavailable() -> Response {
    problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "the caller cannot be checked now; try again later",
    )
}

/// Which of the three DSP protocols the endpoint at `path` belongs to.
/// Each has its own error type and its own rule for a refused caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Protocol {
    Catalog,
    Negotiation,
    Transfer,
}

/// The protocol of the DSP endpoint at `path`, read from the first path
/// segment after the DSP prefix (or the callback prefix, for the
/// consumer's endpoints). Only that segment counts: later ones are ids,
/// the caller's text, and may hold any word. Anything else is taken as
/// the catalog, whose answer tells the least.
fn protocol_of(path: &str) -> Protocol {
    match first_segment_below_prefix(path) {
        "negotiations" => Protocol::Negotiation,
        "transfers" => Protocol::Transfer,
        _ => Protocol::Catalog,
    }
}

/// The first path segment of `path` after the DSP prefix, or after the
/// callback prefix for the consumer's endpoints:
/// `/dsp/2025-1/callback/transfers/x/start` gives `transfers`. A path
/// with neither prefix is read from its start. Empty when nothing
/// follows the prefix.
fn first_segment_below_prefix(path: &str) -> &str {
    // the callback prefix first: it starts with the DSP prefix
    let below_prefix = if let Some(rest) = path.strip_prefix(crate::CALLBACK_PATH) {
        rest
    } else if let Some(rest) = path.strip_prefix(crate::DSP_PATH) {
        rest
    } else {
        path
    };
    let segments = below_prefix.trim_start_matches('/');
    // up to the next `/`, or all of it when there is none
    match segments.split_once('/') {
        Some((first, _later_segments)) => first,
        None => segments,
    }
}

/// The HTTP status for a caller that is refused at an endpoint of
/// `protocol`:
///
/// - negotiation and transfer routes, also the consumer's callbacks: 404.
///   DSP 2025-1, "Contract Negotiation HTTPS Binding" and "Transfer
///   Process HTTPS Binding", "Unauthorized Access": "If the client is not
///   authorized, the Consumer or Provider MUST return an HTTP 404 (Not
///   Found) response." A caller so cannot tell whether a process exists.
/// - catalog routes: 401. The "Catalog HTTPS Binding" only asks for "an
///   appropriate HTTP code", and 401 says more.
///
/// Eclipse EDC 1.0.0-RC7 does the same (`DspRequestHandlerImpl`,
/// `unauthorizedStatus`). ADR 0016, amended in 0.12.
fn refusal_status(protocol: Protocol) -> StatusCode {
    match protocol {
        Protocol::Catalog => StatusCode::UNAUTHORIZED,
        Protocol::Negotiation | Protocol::Transfer => StatusCode::NOT_FOUND,
    }
}

/// The answer to a refused caller: the status [`refusal_status`] gives,
/// with the DSP error type of `protocol` (DSP 2025-1: `CatalogError`,
/// `ContractNegotiationError`, `TransferError`). The error's `code` is
/// the HTTP status. No process ids: the caller is unknown.
fn unauthorized(protocol: Protocol) -> Response {
    const REASON: &str = "unauthorized";
    let status = refusal_status(protocol);
    let code = status.as_str();
    match protocol {
        Protocol::Catalog => (status, Json(CatalogError::new(code, REASON))).into_response(),
        Protocol::Negotiation => {
            let error = ContractNegotiationError::new("", "", code, REASON);
            (status, Json(error)).into_response()
        }
        Protocol::Transfer => {
            (status, Json(TransferError::new("", "", code, REASON))).into_response()
        }
    }
}

/// The scope asked for when `PORTITOR_DCP_SCOPES` is not set: the DCP
/// alias for "credentials of type `MembershipCredential`", the DCP TCK's
/// default too.
pub const DEFAULT_SCOPE: &str = portitor_dsp::policy::DEFAULT_MEMBERSHIP_SCOPE;

/// The DCP alias for "credentials of this type", followed by `:`.
const VC_TYPE_PREFIX: &str = "org.eclipse.dspace.dcp.vc.type:";

/// Reads `PORTITOR_POLICY_CREDENTIALS` (ADR 0019): the credential types
/// that policies may use, comma-separated, each `Type` or `Type=scope`. A
/// type alone gets the scope `org.eclipse.dspace.dcp.vc.type:<Type>:read`
/// (`:read` for EDC, reported upstream: <https://github.com/eclipse-edc/IdentityHub/issues/1278>).
/// `MembershipCredential` is always there; unless listed, its scope is
/// the `MembershipCredential` scope of `PORTITOR_DCP_SCOPES` (default
/// [`DEFAULT_SCOPE`]), which every query asks for anyway.
///
/// # Errors
///
/// An entry with an empty or odd type (it must not hold `.`, `:`, `/` or
/// spaces), a type listed twice, or a scope that is not a DCP scope by
/// that same type.
pub fn policy_credentials(
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<CredentialTypes, String> {
    let text = |name: &str| settings::text(&var, name);
    let dcp_scopes = text("PORTITOR_DCP_SCOPES").map(|scopes| comma_list(&scopes));
    let membership_scope = dcp_scopes
        .unwrap_or_default()
        .into_iter()
        .find(|scope| scope_type(scope).as_deref() == Some(MEMBERSHIP))
        .unwrap_or_else(|| DEFAULT_SCOPE.to_owned());
    let mut types = CredentialTypes::new(&membership_scope);
    let mut listed: Vec<String> = Vec::new();
    let entries = settings::list(&var, "PORTITOR_POLICY_CREDENTIALS")
        .map_err(|e| format!("PORTITOR_POLICY_CREDENTIALS {e}"))?;
    for entry in entries.unwrap_or_default() {
        let (credential_type, scope) = parse_policy_entry(&entry)?;
        let credential_type = credential_type.as_str();
        if listed.iter().any(|t| t == credential_type) {
            return Err(format!(
                "PORTITOR_POLICY_CREDENTIALS lists {credential_type} twice"
            ));
        }
        if scope_type(&scope).as_deref() != Some(credential_type) {
            return Err(format!(
                "PORTITOR_POLICY_CREDENTIALS: the scope {scope:?} is not a DCP scope for credentials of type {credential_type}"
            ));
        }
        types.add(credential_type, &scope);
        listed.push(credential_type.to_owned());
    }
    Ok(types)
}

/// One entry of `PORTITOR_POLICY_CREDENTIALS`: `Type` or `Type=scope`,
/// read as the type and its scope (for `Type` alone,
/// `org.eclipse.dspace.dcp.vc.type:<Type>:read`; see <https://github.com/eclipse-edc/IdentityHub/issues/1278>). Whether the scope fits
/// the type is checked by the caller.
///
/// # Errors
/// The type is empty or has a character a type name cannot have.
fn parse_policy_entry(entry: &str) -> Result<(String, String), String> {
    let (credential_type, scope) = match entry.split_once('=') {
        Some((credential_type, scope)) => (credential_type.trim(), scope.trim().to_owned()),
        None => (entry, format!("{VC_TYPE_PREFIX}{entry}:read")),
    };
    if credential_type.is_empty() || credential_type.contains(not_in_type_name) {
        return Err(format!(
            "PORTITOR_POLICY_CREDENTIALS: {entry:?} is not Type or Type=scope"
        ));
    }
    Ok((credential_type.to_owned(), scope))
}

/// Whether `c` cannot be part of a credential type name here: `.` and
/// `/` would make the left operand `<Type>.<claim>` ambiguous, `:` would
/// break the scope, and spaces are a typo.
fn not_in_type_name(c: char) -> bool {
    c == '.' || c == ':' || c == '/' || c.is_whitespace()
}

/// The credential type a DCP "by type" scope asks for; `None` for any
/// other scope.
fn scope_type(scope: &str) -> Option<String> {
    match Scope::parse(scope, &[]) {
        Ok(Scope::ByType {
            credential_type, ..
        }) => Some(credential_type),
        _ => None,
    }
}

/// The scopes `scopes`, and after them, for each "by type" scope of
/// `ParticipantComplianceCredential`, the scope of `LegalPerson` with the
/// same alias and access part (ADR 0022). A verifier can only accept a
/// Gaia-X compliance credential together with the legal person credential
/// it names, so both sides ask for both: the consumer when it asks its
/// STS for a token, the provider when it queries the consumer's
/// Credential Service. Each scope is listed once.
///
/// For example `org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential:read`
/// adds `org.eclipse.dspace.dcp.vc.type:LegalPerson:read`.
#[must_use]
pub fn with_linked_scopes(scopes: &[String]) -> Vec<String> {
    let mut linked = Vec::new();
    for scope in scopes {
        if let Some(legal_person) = legal_person_scope(scope) {
            linked.push(legal_person);
        }
    }
    merge_scopes(scopes, &linked)
}

/// The `LegalPerson` scope that goes with `scope`, when `scope` asks for
/// credentials of type `ParticipantComplianceCredential` (any alias, so
/// EDC's own aliases work too); `None` for any other scope.
fn legal_person_scope(scope: &str) -> Option<String> {
    // a scope is alias:type, or alias:type:access (see portitor_dcp::scope)
    let (alias, discriminator) = scope.split_once(':')?;
    if alias == VC_ID {
        // one credential by its id, not a type
        return None;
    }
    let (credential_type, access) = match discriminator.split_once(':') {
        Some((credential_type, access)) => (credential_type, Some(access)),
        None => (discriminator, None),
    };
    if credential_type != COMPLIANCE_SCOPE_TYPE {
        return None;
    }
    match access {
        Some(access) => Some(format!("{alias}:{LEGAL_PERSON_SCOPE_TYPE}:{access}")),
        None => Some(format!("{alias}:{LEGAL_PERSON_SCOPE_TYPE}")),
    }
}

/// The DCP adapters for `settings`: the verifier and the prover, both
/// using our STS; the verifier records the callers' token ids in
/// `used_token_ids` (the connector's database, TD-09). Before it returns,
/// it checks that our identity is the one configured
/// ([`dcp::DcpVerifier::check_own_identity`]).
///
/// # Errors
///
/// The HTTP client cannot be built, or the identity check failed.
pub async fn dcp_adapters(
    settings: &AuthSettings,
    used_token_ids: Arc<dyn portitor_runtime::used_tokens::UsedTokenStore>,
    internal_addresses: &portitor_runtime::internal_addresses::InternalAddresses,
) -> Result<(Arc<dyn CallerVerifier>, Arc<dyn Prover>), String> {
    let sts: Arc<dyn sts::SecureTokenService> = Arc::new(sts::StsClient::new(settings)?);
    let verifier = dcp::DcpVerifier::for_partner_urls(
        settings,
        Arc::clone(&sts),
        used_token_ids,
        internal_addresses,
    )?;
    verifier.check_own_identity().await?;
    let prover = sts::StsProver::new(sts, settings.scopes.clone());
    Ok((Arc::new(verifier), Arc::new(prover)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use portitor_runtime::testing::vars;

    #[test]
    fn policy_credentials_are_read_and_checked() {
        let types = policy_credentials(vars(&[])).unwrap();
        assert_eq!(types, CredentialTypes::default());
        let types = policy_credentials(vars(&[
            (
                "PORTITOR_POLICY_CREDENTIALS",
                " DataProcessorCredential , Other=org.eclipse.dspace.dcp.vc.type:Other",
            ),
            (
                "PORTITOR_DCP_SCOPES",
                "org.eclipse.dspace.dcp.vc.id:x,org.eclipse.dspace.dcp.vc.type:MembershipCredential:read",
            ),
        ]))
        .unwrap();
        let listed: Vec<(&str, &str)> = types.iter().collect();
        assert_eq!(
            listed,
            [
                (
                    "DataProcessorCredential",
                    "org.eclipse.dspace.dcp.vc.type:DataProcessorCredential:read"
                ),
                (
                    "MembershipCredential",
                    "org.eclipse.dspace.dcp.vc.type:MembershipCredential:read"
                ),
                ("Other", "org.eclipse.dspace.dcp.vc.type:Other"),
            ]
        );
        // the membership's scope may be set here too
        let types = policy_credentials(vars(&[(
            "PORTITOR_POLICY_CREDENTIALS",
            "MembershipCredential=org.eclipse.dspace.dcp.vc.type:MembershipCredential:read",
        )]))
        .unwrap();
        assert_eq!(
            types.scope("MembershipCredential"),
            Some("org.eclipse.dspace.dcp.vc.type:MembershipCredential:read")
        );
        for (value, reason) in [
            ("A.b", "not Type or Type=scope"),
            (
                "=org.eclipse.dspace.dcp.vc.type:A",
                "not Type or Type=scope",
            ),
            ("ex:A", "not Type or Type=scope"),
            ("A,A", "twice"),
            ("A=org.eclipse.dspace.dcp.vc.type:B", "not a DCP scope"),
            ("A=org.eclipse.dspace.dcp.vc.id:A", "not a DCP scope"),
            ("A=com.example:A", "not a DCP scope"),
            ("VerifiableCredential", "not a DCP scope"),
        ] {
            let err =
                policy_credentials(vars(&[("PORTITOR_POLICY_CREDENTIALS", value)])).unwrap_err();
            assert!(err.contains(reason), "{value}: {err}");
        }
    }

    #[test]
    fn a_compliance_scope_brings_the_legal_person_scope() {
        let list = |scopes: &[&str]| -> Vec<String> {
            scopes.iter().map(|scope| (*scope).to_owned()).collect()
        };
        let cases = [
            (vec![], vec![]),
            (vec![DEFAULT_SCOPE], vec![DEFAULT_SCOPE]),
            (
                vec![
                    DEFAULT_SCOPE,
                    "org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential:read",
                ],
                vec![
                    DEFAULT_SCOPE,
                    "org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential:read",
                    "org.eclipse.dspace.dcp.vc.type:LegalPerson:read",
                ],
            ),
            // the same alias and access part, EDC's alias too
            (
                vec!["org.eclipse.edc.vc.type:ParticipantComplianceCredential"],
                vec![
                    "org.eclipse.edc.vc.type:ParticipantComplianceCredential",
                    "org.eclipse.edc.vc.type:LegalPerson",
                ],
            ),
            // listed already: once
            (
                vec![
                    "org.eclipse.dspace.dcp.vc.type:LegalPerson",
                    "org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential",
                ],
                vec![
                    "org.eclipse.dspace.dcp.vc.type:LegalPerson",
                    "org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential",
                ],
            ),
            // a credential id is not a type
            (
                vec!["org.eclipse.dspace.dcp.vc.id:ParticipantComplianceCredential"],
                vec!["org.eclipse.dspace.dcp.vc.id:ParticipantComplianceCredential"],
            ),
        ];
        for (scopes, expected) in cases {
            assert_eq!(
                with_linked_scopes(&list(&scopes)),
                list(&expected),
                "{scopes:?}"
            );
        }
    }

    /// DSP 2025-1, "Unauthorized Access" in the negotiation and transfer
    /// HTTPS bindings: 404. The catalog binding: "an appropriate HTTP
    /// code", here 401 (as Eclipse EDC, `unauthorizedStatus`).
    #[tokio::test]
    async fn refusals_have_the_endpoint_error_type_and_status() {
        let (unauthorized_401, not_found) = (StatusCode::UNAUTHORIZED, StatusCode::NOT_FOUND);
        for (path, kind, status) in [
            (
                "/dsp/2025-1/catalog/request",
                "CatalogError",
                unauthorized_401,
            ),
            (
                "/dsp/2025-1/catalog/datasets/d1",
                "CatalogError",
                unauthorized_401,
            ),
            // a dataset id that looks like another protocol's path
            (
                "/dsp/2025-1/catalog/datasets/negotiations",
                "CatalogError",
                unauthorized_401,
            ),
            (
                "/dsp/2025-1/negotiations/request",
                "ContractNegotiationError",
                not_found,
            ),
            (
                "/dsp/2025-1/callback/negotiations/x/agreement",
                "ContractNegotiationError",
                not_found,
            ),
            ("/dsp/2025-1/transfers/x", "TransferError", not_found),
            // process ids that look like another protocol's path
            (
                "/dsp/2025-1/transfers/negotiations",
                "TransferError",
                not_found,
            ),
            (
                "/dsp/2025-1/negotiations/catalog/events",
                "ContractNegotiationError",
                not_found,
            ),
            (
                "/dsp/2025-1/callback/transfers/x/start",
                "TransferError",
                not_found,
            ),
        ] {
            let response = unauthorized(protocol_of(path));
            assert_eq!(response.status(), status, "{path}");
            let body = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["@type"], kind, "{path}");
            assert_eq!(body["code"], status.as_str(), "{path}");
            assert_eq!(body["reason"][0], "unauthorized", "{path}");
        }
    }

    #[tokio::test]
    async fn a_check_that_could_not_finish_answers_503_and_a_refusal_401_or_404() {
        use axum::routing::get;
        use tower::ServiceExt as _;

        /// Fails every check with `error`.
        struct Fails(VerifyError);

        impl CallerVerifier for Fails {
            fn verify<'a>(
                &'a self,
                _: Option<&'a str>,
            ) -> BoxFuture<'a, Result<Caller, VerifyError>> {
                Box::pin(async { Err(self.0.clone()) })
            }
        }

        const CATALOG: &str = "/dsp/2025-1/catalog/request";
        const NEGOTIATION: &str = "/dsp/2025-1/negotiations/p1";
        const TRANSFER: &str = "/dsp/2025-1/transfers/p1";
        let down = VerifyError::Unavailable("status list: no answer within 10s".to_owned());
        let refused = VerifyError::Rejected("a credential is revoked".to_owned());
        for (error, path, expected) in [
            // a check that could not finish: 503 on every route
            (down.clone(), CATALOG, StatusCode::SERVICE_UNAVAILABLE),
            (down.clone(), NEGOTIATION, StatusCode::SERVICE_UNAVAILABLE),
            (down, TRANSFER, StatusCode::SERVICE_UNAVAILABLE),
            (refused.clone(), CATALOG, StatusCode::UNAUTHORIZED),
            (refused.clone(), NEGOTIATION, StatusCode::NOT_FOUND),
            (refused, TRANSFER, StatusCode::NOT_FOUND),
        ] {
            let verifier: AnyVerifier = Arc::new(Fails(error));
            let app = axum::Router::new()
                .route(CATALOG, get(|| async { "ok" }))
                .route(NEGOTIATION, get(|| async { "ok" }))
                .route(TRANSFER, get(|| async { "ok" }))
                .route_layer(axum::middleware::from_fn_with_state(
                    verifier,
                    require_caller,
                ));
            let request = Request::get(path).body(axum::body::Body::empty()).unwrap();
            let response = app.oneshot(request).await.unwrap();
            assert_eq!(response.status(), expected, "{path}");
        }
    }

    #[test]
    fn verify_errors_say_whether_to_try_again() {
        let down = VerifyError::new("x".to_owned(), true);
        assert!(down.is_temporary());
        assert_eq!(down, VerifyError::Unavailable("x".to_owned()));
        assert!(!VerifyError::new("x".to_owned(), false).is_temporary());
        // text errors are refusals
        assert!(!VerifyError::from("bad signature").is_temporary());
        let resolve = |temporary| ResolveError {
            reason: "r".to_owned(),
            temporary,
        };
        assert!(VerifyError::from(resolve(true)).is_temporary());
        assert!(!VerifyError::from(resolve(false)).is_temporary());
    }

    #[tokio::test]
    async fn the_defaults_refuse() {
        assert!(RefuseAll.verify(Some("Bearer x")).await.is_err());
        assert!(NoTokens.authorization("did:web:x", &[]).await.is_err());
        assert!(RefuseAll.check_token(Some("Bearer x")).await.is_err());
        let checked = PendingCaller::checked(Caller::new("did:web:x"));
        assert_eq!(
            RefuseAll.complete(checked, &[]).await,
            Ok(Caller::new("did:web:x"))
        );
    }
}
