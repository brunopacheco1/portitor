// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! DSP caller authentication with DCP (ADR 0016): what the connector does
//! with the check of `portitor-verifier`. That crate holds the check
//! itself (ADR 0042, decision 3); its names are used from here. In this
//! file: which routes check in two steps, what a refused caller is
//! answered, and the setting for the credentials that policies may use.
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

use axum::Json;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use portitor_dcp::gaiax::COMPLIANCE_SCOPE_TYPE;
use portitor_dcp::scope::Scope;
use portitor_dsp::CatalogError;
use portitor_dsp::negotiation::ContractNegotiationError;
use portitor_dsp::policy::{CallerCredentials, CredentialTypes, MEMBERSHIP};
use portitor_dsp::transfer::TransferError;
use portitor_runtime::BoxFuture;
use portitor_runtime::api_key::problem;
use portitor_runtime::settings::{self, comma_list};
use portitor_runtime::telemetry::metrics::{self, Refusal};

pub use portitor_verifier::{
    AnyVerifier, AuthSettings, Caller, CallerVerifier, DEFAULT_RECHECK, DEFAULT_SCOPE, IssuerTypes,
    Membership, NoTokens, PendingCaller, Prover, RefuseAll, VerifyError, dcp, dcp_adapters, sts,
    with_linked_scopes,
};

/// The same as [`BoxFuture`], which the ports of `portitor-verifier` return. Kept as a
/// public name of this crate; new code writes `BoxFuture`.
pub type AuthFuture<'a, T> = BoxFuture<'a, T>;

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

/// A warning for the start log when the policy types and the DCP
/// `settings` do not fit: as provider, a policy on
/// `ParticipantComplianceCredential` never holds without a trusted
/// Gaia-X compliance service (ADR 0022). Only a warning: a consumer
/// lists the type too, to grant the scopes, and needs no compliance
/// service.
#[must_use]
pub fn policy_types_warning(settings: &AuthSettings, types: &CredentialTypes) -> Option<String> {
    if types.scope(COMPLIANCE_SCOPE_TYPE).is_some() && settings.gaiax_compliance_issuers.is_empty()
    {
        return Some(format!(
            "PORTITOR_POLICY_CREDENTIALS lists {COMPLIANCE_SCOPE_TYPE} but PORTITOR_GAIAX_COMPLIANCE_ISSUERS is empty: as provider, offers that require Gaia-X compliance admit no one"
        ));
    }
    None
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;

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
    fn a_policy_credentials_list_that_is_empty_or_too_long_is_refused() {
        let commas = vars(&[("PORTITOR_POLICY_CREDENTIALS", ",")]);
        let error = policy_credentials(commas).unwrap_err();
        assert!(
            error.starts_with("PORTITOR_POLICY_CREDENTIALS names nothing"),
            "{error}"
        );
        let entry = format!("{}=org.example:x:read", "T".repeat(5000));
        let policy = vars(&[("PORTITOR_POLICY_CREDENTIALS", entry.as_str())]);
        let error = policy_credentials(policy).unwrap_err();
        assert!(
            error.starts_with("PORTITOR_POLICY_CREDENTIALS has an item that is too long"),
            "{error}"
        );
    }

    /// ADR 0022: a policy on compliance needs a trusted compliance service.
    #[test]
    fn a_compliance_policy_without_a_compliance_service_gives_a_warning() {
        let mut settings = AuthSettings {
            participant_id: "did:web:me.example".to_owned(),
            sts_url: "https://me.example/sts/token".to_owned(),
            sts_allow_http: false,
            sts_client_id: "did:web:me.example".to_owned(),
            sts_client_secret: "s3cret".to_owned(),
            trusted_issuers: vec!["did:web:a".to_owned()],
            issuer_types: IssuerTypes::default(),
            gaiax_compliance_issuers: vec!["did:web:gx.example".to_owned()],
            scopes: vec![DEFAULT_SCOPE.to_owned()],
            allow_http: false,
            status_list_cache_seconds: 300,
            did_cache_seconds: 300,
        };
        let mut types = CredentialTypes::default();
        assert_eq!(policy_types_warning(&settings, &types), None);
        types.add(
            COMPLIANCE_SCOPE_TYPE,
            "org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential:read",
        );
        assert_eq!(policy_types_warning(&settings, &types), None);
        // a compliance policy without a trusted compliance service
        settings.gaiax_compliance_issuers.clear();
        let warning = policy_types_warning(&settings, &types).unwrap();
        assert!(
            warning.contains("PORTITOR_GAIAX_COMPLIANCE_ISSUERS"),
            "{warning}"
        );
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
}
