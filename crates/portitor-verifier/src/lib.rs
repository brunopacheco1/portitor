// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Who sent a DSP request, checked with DCP (ADR 0016), and how we prove
//! who we are on the requests we send. An adapter crate, so that every
//! component that answers DSP requests can use the same check: the
//! connector, and later the registry (ADR 0042, decision 3). Until 1.8 it
//! was part of the connector.
//!
//! - [`CallerVerifier`]: the port for the check, in one step
//!   ([`CallerVerifier::verify`]) or in two (ADR 0045):
//!   [`CallerVerifier::check_token`], then [`CallerVerifier::complete`]
//!   with the scopes a policy needs. Its adapter is [`dcp::DcpVerifier`].
//!   **A caller is a member only after the whole check.** After the first
//!   step there is only a [`PendingCaller`].
//! - [`Prover`]: the port for the `Authorization` header of a request we
//!   send. Its adapter [`sts::StsProver`] asks our identity's Secure Token
//!   Service for a fresh token each time.
//! - [`AuthSettings`]: the settings of both (`PORTITOR_STS_*`,
//!   `PORTITOR_TRUSTED_ISSUERS` and others); [`dcp_adapters`] builds both.
//! - [`own_identity::OwnIdentityCheck`]: the readiness check that our own
//!   DID document resolves and our STS signs for it.
//!
//! What a component answers to a caller that is refused, and on which
//! routes it checks in two steps, stays in the component
//! (`portitor_connector::auth`).

use std::sync::Arc;
use std::time::Duration;

use portitor_dcp::gaiax::{COMPLIANCE_SCOPE_TYPE, LEGAL_PERSON_SCOPE_TYPE};
use portitor_dcp::scope::{VC_ID, merge_scopes};
use portitor_dcp::status_list::StatusEntry;
pub use portitor_dcp::trust::IssuerTypes;
use portitor_dsp::policy::HeldCredential;
use portitor_runtime::BoxFuture;
use portitor_runtime::did::ResolveError;
use serde::{Deserialize, Serialize};

pub mod dcp;
mod dcp_settings;
pub mod own_identity;
pub mod sts;

pub use dcp_settings::AuthSettings;

/// A DSP request's caller, as `require_caller` proved it. The handlers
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
    /// A caller known by `id` only, with no credentials (tests, and the
    /// TCK's fixed header).
    #[must_use]
    pub fn new(id: &str) -> Self {
        Self::with_credentials(id, Vec::new())
    }

    /// A caller with verified `credentials`.
    #[must_use]
    pub fn with_credentials(id: &str, credentials: Vec<HeldCredential>) -> Self {
        Self {
            id: id.to_owned(),
            credentials,
            memberships: Vec::new(),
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
    /// credentials, and `require_caller` lets it reach the transfer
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
}

impl std::fmt::Debug for Caller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // the credentials as a count: their claims do not go to a log
        f.debug_struct("Caller")
            .field("id", &self.id)
            .field("credentials", &self.credentials.len())
            .field("memberships", &self.memberships.len())
            .field("refused_membership", &self.refused_membership)
            .finish_non_exhaustive()
    }
}

/// A caller whose token is checked, but not yet its credentials (ADR
/// 0045). `require_caller` passes it to the handlers of the policy
/// routes (`is_policy_route`). It gives a handler nothing to act on but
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
    /// `require_caller` answers HTTP 404, or 401 on the catalog routes.
    Rejected(String),
    /// The check could not finish: a service it needs (the caller's DID
    /// document or Credential Service, an issuer's DID document or status
    /// list, our own STS) did not answer in time, or answered 408, 429 or
    /// 5xx. The caller may be fine. `require_caller` answers HTTP 503,
    /// so the caller can try again later.
    Unavailable(String),
    /// The caller's token is valid, so its DID `caller` is proven, but its
    /// credentials did not pass (`reason`): no `MembershipCredential` from
    /// a trusted issuer, a revoked or expired one, an invalid
    /// presentation, or a Credential Service that refused. Refused like
    /// [`VerifyError::Rejected`], except on the transfer termination
    /// routes (TD-47, `require_caller`).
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

/// Adapter: refuses every caller. What the connector's `Ports::new` starts
/// with, so a connector without a configured verifier is closed, not open.
#[derive(Debug, Clone, Copy, Default)]
pub struct RefuseAll;

impl CallerVerifier for RefuseAll {
    fn verify<'a>(&'a self, _: Option<&'a str>) -> BoxFuture<'a, Result<Caller, VerifyError>> {
        Box::pin(async { Err(VerifyError::from("no caller verifier configured")) })
    }
}

/// Adapter: has no tokens, so nothing is sent. What
/// the connector's `Ports::new` starts with.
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

/// The scope asked for when `PORTITOR_DCP_SCOPES` is not set: the DCP
/// alias for "credentials of type `MembershipCredential`", the DCP TCK's
/// default too.
pub const DEFAULT_SCOPE: &str = portitor_dsp::policy::DEFAULT_MEMBERSHIP_SCOPE;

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
/// `used_token_ids` (the component's database, TD-09). Before it returns,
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
