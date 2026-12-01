// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The Secure Token Service: the participant's own connector (the one
//! client) gets self-issued ID tokens here, signed with the participant's
//! key, which never leaves this component (ADR 0015).
//!
//! The interface is DCP's non-normative `identity-trust-sts-api.yaml` (tag
//! `v1.0.1`), which EDC's STS and the DCP TCK use too: `POST /sts/token`
//! with a form body.
//!
//! | Field | |
//! |---|---|
//! | `grant_type` | must be `client_credentials` |
//! | `client_id`, `client_secret` | the client (`PORTITOR_STS_CLIENT_ID`, `PORTITOR_STS_CLIENT_SECRET_FILE`) |
//! | `audience` | the DID the token is for: its `aud` |
//! | `bearer_access_scope` | optional, space-separated scopes: the token gets a `token` claim, an access token for this participant's credential service that lets `audience` read those credentials |
//! | `token` | optional: an access token from another participant, put as it is into the `token` claim (when this participant is the verifier) |
//!
//! The answer is `{"access_token": <ID token>, "expires_in": 300,
//! "token_type": "Bearer"}`. Errors are a JSON list of `{"error",
//! "error_description"}` (the YAML's `StsTokenErrorResponse`), with HTTP
//! 400, or 401 for a wrong client.

use std::sync::Arc;

use axum::Extension;
use axum::extract::State;
use axum::extract::rejection::FormRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Form, Json};
use portitor_dcp::holder::{AccessToken, TokenFrame};
use portitor_dcp::scope::Scope;
use portitor_dcp::{Claims, Unsigned};
use portitor_runtime::signer::SignError;
use portitor_runtime::system::{new_uuid, now_secs};
use portitor_runtime::telemetry::http::CallerTrace;
use serde::{Deserialize, Serialize};
use tracing::Instrument as _;

use crate::{Identity, TOKEN_SECONDS};

/// The STS token request (form fields as the YAML names them).
#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    grant_type: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    audience: Option<String>,
    bearer_access_scope: Option<String>,
    token: Option<String>,
}

/// The STS answer (`StsTokenResponse`).
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenResponse {
    /// The self-issued ID token.
    pub access_token: String,
    /// Seconds until it expires.
    pub expires_in: u64,
    /// Always `Bearer`.
    pub token_type: String,
}

/// One entry of an error answer (`StsTokenErrorResponse`, with the
/// OAuth 2.0 error codes of RFC 6749, section 5.2).
#[derive(Debug, Serialize)]
struct TokenError {
    error: &'static str,
    error_description: String,
}

/// `POST /sts/token`.
///
/// `caller_trace` is the connector's W3C trace context, present when the
/// server takes it on this route (`serve_with_trusted_routes`). It is
/// joined only once the client is authenticated (ADR 0023, section 4):
/// before that, the caller is anyone on the public port.
pub(crate) async fn token(
    State(identity): State<Arc<Identity>>,
    caller_trace: Option<Extension<CallerTrace>>,
    form: Result<Form<TokenRequest>, FormRejection>,
) -> Response {
    let Ok(Form(request)) = form else {
        return Refusal::bad_request("invalid_request", "not a form").into_response();
    };
    // `Extension(trace)` takes the value out of axum's wrapper
    let caller_trace = caller_trace.map(|Extension(trace)| trace);
    match issue(&identity, request, caller_trace.as_ref()).await {
        Ok(response) => Json(response).into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

/// Why no token was issued.
#[derive(Debug)]
struct Refusal {
    /// The HTTP status: 400, 401 or 500.
    status: StatusCode,
    /// The OAuth error code, for example `invalid_request`.
    code: &'static str,
    /// What went wrong, in words.
    description: String,
}

impl Refusal {
    /// HTTP 400 with the OAuth error `code`.
    fn bad_request(code: &'static str, description: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code,
            description: description.into(),
        }
    }

    /// HTTP 401: the client is unknown or its secret is wrong.
    fn invalid_client() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code: "invalid_client",
            description: "unknown client or wrong secret".to_owned(),
        }
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let body = [TokenError {
            error: self.code,
            error_description: self.description,
        }];
        (self.status, Json(body)).into_response()
    }
}

/// Checks the request and signs an ID token for its audience. Joins
/// `caller_trace` once the client is known.
async fn issue(
    identity: &Identity,
    request: TokenRequest,
    caller_trace: Option<&CallerTrace>,
) -> Result<TokenResponse, Refusal> {
    if request.grant_type.as_deref() != Some("client_credentials") {
        return Err(Refusal::bad_request(
            "unsupported_grant_type",
            "grant_type must be client_credentials",
        ));
    }
    check_client(identity, &request)?;
    // the client is authenticated: from here on, this request belongs to
    // the connector's trace (the span follows the signing across
    // `.await`)
    let span = caller_trace.map_or_else(tracing::Span::current, CallerTrace::joined_span);
    sign_token(identity, request).instrument(span).await
}

/// Signs the ID token, and the access token in it if asked, for a
/// client already checked.
async fn sign_token(identity: &Identity, request: TokenRequest) -> Result<TokenResponse, Refusal> {
    let Some(audience) = request.audience.filter(|a| !a.is_empty()) else {
        return Err(Refusal::bad_request(
            "invalid_request",
            "audience is required",
        ));
    };
    let now = now_secs();
    let frame = TokenFrame {
        audience: &audience,
        jti: &new_uuid(),
        issued_at: now,
        expires_at: now + TOKEN_SECONDS,
    };
    let inner = inner_token(identity, frame, request.bearer_access_scope, request.token).await?;
    let claims = Claims {
        iss: identity.participant_id.clone(),
        sub: identity.participant_id.clone(),
        aud: audience.clone(),
        jti: frame.jti.to_owned(),
        exp: frame.expires_at,
        iat: now,
        nbf: None,
        token: inner,
    };
    let unsigned = Unsigned::new("JWT", &claims).map_err(|e| server_error(&e.to_string()))?;
    let id_token = identity.sign(&unsigned).await.map_err(|e| sign_error(&e))?;
    tracing::info!(%audience, "STS token issued");
    Ok(TokenResponse {
        access_token: id_token,
        expires_in: TOKEN_SECONDS,
        token_type: "Bearer".to_owned(),
    })
}

/// Checks that the request comes from the one client, with its secret
/// (compared in constant time, [`portitor_runtime::api_key::ApiKey::matches`]).
fn check_client(identity: &Identity, request: &TokenRequest) -> Result<(), Refusal> {
    let known_client = request.client_id.as_deref() == Some(identity.sts_client_id.as_str());
    let right_secret = request
        .client_secret
        .as_deref()
        .is_some_and(|secret| identity.sts_client_secret.matches(secret.as_bytes()));
    if known_client && right_secret {
        Ok(())
    } else {
        tracing::info!(client_id = ?request.client_id, "STS client refused");
        Err(Refusal::invalid_client())
    }
}

/// The `token` claim of the ID token, if any: a new access token for
/// this participant's Credential Service (`bearer_access_scope`), or an
/// access token from another participant passed on as it is (`token`).
async fn inner_token(
    identity: &Identity,
    frame: TokenFrame<'_>,
    bearer_access_scope: Option<String>,
    token: Option<String>,
) -> Result<Option<String>, Refusal> {
    match (bearer_access_scope, token) {
        (Some(_), Some(_)) => Err(Refusal::bad_request(
            "invalid_request",
            "send bearer_access_scope or token, not both",
        )),
        (Some(scopes), None) => Ok(Some(access_token(identity, frame, &scopes).await?)),
        (None, Some(token)) => Ok(Some(token)),
        (None, None) => Ok(None),
    }
}

/// An access token for `frame.audience` that allows the
/// space-separated `scopes`, each of which must be a scope this
/// component understands.
async fn access_token(
    identity: &Identity,
    frame: TokenFrame<'_>,
    scopes: &str,
) -> Result<String, Refusal> {
    let scopes: Vec<&str> = scopes.split_whitespace().collect();
    let aliases = identity.type_aliases();
    for scope in &scopes {
        if let Err(e) = Scope::parse(scope, &aliases) {
            return Err(Refusal::bad_request("invalid_scope", e.to_string()));
        }
    }
    let unsigned = AccessToken::new(
        &identity.participant_id,
        TokenFrame {
            jti: &new_uuid(),
            ..frame
        },
        &scopes,
    )
    .to_sign()
    .map_err(|e| server_error(&e.to_string()))?;
    identity.sign(&unsigned).await.map_err(|e| sign_error(&e))
}

/// HTTP 500: the key cannot sign. Logged, since it is our fault.
fn server_error(e: &str) -> Refusal {
    tracing::error!(error = %e, "STS cannot sign");
    Refusal {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        code: "server_error",
        description: "cannot sign".to_owned(),
    }
}

/// HTTP 503 when the key store does not answer, HTTP 500 otherwise.
///
/// The code `temporarily_unavailable` is borrowed from the errors of
/// OAuth 2.0's authorization endpoint (RFC 6749, section 4.1.2.1): the
/// token endpoint's errors (section 5.2) have no code for a server that
/// cannot answer now, and this one says what happened.
fn sign_error(e: &SignError) -> Refusal {
    match e {
        SignError::Unavailable(_) => {
            tracing::warn!(error = %e, "STS cannot sign now");
            Refusal {
                status: StatusCode::SERVICE_UNAVAILABLE,
                code: "temporarily_unavailable",
                description: "the key store is not available; try again later".to_owned(),
            }
        }
        SignError::Failed(_) => server_error(&e.to_string()),
    }
}
