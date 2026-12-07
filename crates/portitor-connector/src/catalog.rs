// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The provider's catalog routes (DSP 2025-1, "Catalog Protocol"):
//! `POST /catalog/request` ([`catalog_request`]) and
//! `GET /catalog/datasets/{id}` ([`dataset`]). The rules are in
//! `portitor_dsp::catalog`; here, the HTTP side and the caller's
//! credentials for the datasets' access policies (ADR 0019, amendment in
//! 1.4).

use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use portitor_dsp::CatalogError;
use portitor_dsp::catalog::{Outcome, Requester, read_catalog_request};
use serde::Serialize;

use crate::{AppState, auth, system};

fn respond<T: Serialize>(outcome: Outcome<T>) -> Response {
    match outcome {
        Outcome::Ok(body) => Json(body).into_response(),
        Outcome::BadRequest(e) => (StatusCode::BAD_REQUEST, Json(e)).into_response(),
        Outcome::NotFound(e) => (StatusCode::NOT_FOUND, Json(e)).into_response(),
        Outcome::StoreFailed(e) => {
            tracing::error!(error = %e.0, "catalog: the stored datasets cannot be read");
            let e = CatalogError::new("500", "internal error");
            (StatusCode::INTERNAL_SERVER_ERROR, Json(e)).into_response()
        }
    }
}

/// `POST /catalog/request`. Any authenticated caller may read the
/// catalog; a dataset with an access policy is shown only to the callers
/// it holds for (ADR 0019, amendment in 1.4).
pub(crate) async fn catalog_request(
    State(app): State<Arc<AppState>>,
    Extension(pending): Extension<auth::PendingCaller>,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Response {
    let refused = |reason: &str| {
        portitor_runtime::telemetry::metrics::dsp_request_refused(
            portitor_runtime::telemetry::metrics::Refusal::InvalidMessage,
        );
        respond::<()>(Outcome::BadRequest(CatalogError::new("400", reason)))
    };
    let msg = match body {
        Ok(Json(value)) => match read_catalog_request(value) {
            Ok(msg) => msg,
            Err(reason) => return refused(&reason),
        },
        Err(e) => return refused(&e.body_text()),
    };
    // the scopes of every access policy, asked for once per request
    let scopes = match app.catalog.access_scopes(&app.credential_types) {
        Ok(scopes) => scopes,
        Err(e) => return respond::<()>(Outcome::StoreFailed(e)),
    };
    let path = format!("{}/catalog/request", crate::DSP_PATH);
    let credentials = match caller_credentials(&app, pending, &scopes, &path).await {
        Ok(credentials) => credentials,
        Err(answer) => return answer,
    };
    let now = system::xsd_date_time(system::now_secs());
    let requester = Requester {
        now: &now,
        credentials: &credentials,
    };
    respond(app.catalog.request(&msg, &requester))
}

/// `GET /catalog/datasets/{id}`: a dataset whose access policy does not
/// hold for the caller gets the same answer as an unknown one.
pub(crate) async fn dataset(
    State(app): State<Arc<AppState>>,
    Extension(pending): Extension<auth::PendingCaller>,
    Path(id): Path<String>,
) -> Response {
    let scopes = match app
        .catalog
        .dataset_access_scopes(&id, &app.credential_types)
    {
        Ok(scopes) => scopes,
        Err(e) => return respond::<()>(Outcome::StoreFailed(e)),
    };
    let path = format!("{}/catalog/datasets/{id}", crate::DSP_PATH);
    let credentials = match caller_credentials(&app, pending, &scopes, &path).await {
        Ok(credentials) => credentials,
        Err(answer) => return answer,
    };
    let now = system::xsd_date_time(system::now_secs());
    let requester = Requester {
        now: &now,
        credentials: &credentials,
    };
    respond(app.catalog.dataset(&id, &requester))
}

/// The caller's credentials, checked in one presentation query with the
/// configured scopes and `scopes`, those of the access policies (ADR
/// 0045). A caller whose credentials do not pass is refused as on any
/// other route (401, `auth::refused`).
///
/// # Errors
///
/// The answer to a refused caller, or, when the query could not be made
/// now (the caller's credential service did not answer, or answered 408,
/// 429 or 5xx), HTTP 503 with a `CatalogError`, as DSP 2025-1, "Catalog
/// HTTPS Binding", "Catalog Error" asks ("an appropriate HTTP code and a
/// Catalog Error in the response body"). A partner may try again later,
/// and no dataset is hidden because a service was down. No reason: it
/// would tell the caller which service failed (as
/// `auth::require_caller`'s 503).
async fn caller_credentials(
    app: &AppState,
    pending: auth::PendingCaller,
    scopes: &[String],
    path: &str,
) -> Result<portitor_dsp::policy::CallerCredentials, Response> {
    let caller_id = pending.id().to_owned();
    match app.verifier.complete(pending, scopes).await {
        Ok(caller) => Ok(auth::credentials_of(&app.credential_types, &caller)),
        Err(error) if error.is_temporary() => {
            let reason = error.reason();
            tracing::warn!(caller = %caller_id, %reason, "catalog: the caller's credentials could not be read now; answered 503");
            let error = CatalogError::new(
                "503",
                "the caller's credentials cannot be read now; try again later",
            );
            Err((StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response())
        }
        Err(error) => Err(auth::refused(&error, path)),
    }
}
