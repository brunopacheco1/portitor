// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The transfers this connector runs as provider (ADR 0027, section 7.1):
//! list them, read one, and end one. Until 1.1 the provider had no
//! management route for its own transfers. From 1.6 (TD-11) it also
//! suspends, starts again and completes one, with the consumer's route
//! names (`suspension`, `start`, `completion`, ADR 0014 amended in 1.1).
//! These follow the consumer's rules: refused (400) while a message of
//! ours is on its way or when the state machine does not allow the step;
//! the data flow changes first, then the message is sent.
//!
//! A termination here is the provider's own step (ADR 0014, "The
//! provider's own steps"): the data flow is terminated at once, which
//! cuts every download of it that runs, and the DSP termination is sent
//! to the consumer in the background. The view never shows the data
//! plane's token or its hash: the provider keeps only the hash, and it
//! is no one's business.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use portitor_dsp::transfer::provider::{MAX_PAGE, OwnStep, Transfer};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::{
    FORBIDDEN, TerminationView, UNAUTHORIZED, next_after, problem, state_name, transfer_failed,
};
use crate::ProvidedTransfers;
use crate::system::xsd_date_time;
use portitor_runtime::api_key::Problem;

/// The 500 answer of a route that changes a transfer as provider
/// (`TransferFailure::DataPlane` and `TransferFailure::Store` in
/// `management.rs`).
const FAILED: &str = "The data plane refused the step (the transfer stays as it was and nothing is sent), or the store failed";

/// The 503 answer of a route that changes a transfer as provider.
const BUSY: &str = "Another call is changing the transfer now (from 1.2: it holds the transfer's lease in the database while its data plane step runs); nothing was written. Try again after Retry-After";

/// A transfer this connector runs as provider.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProvidedTransferView {
    /// Our process id; also the id of its data flow (`/data/{providerPid}`).
    provider_pid: String,
    /// The consumer's process id.
    consumer_pid: String,
    /// The DSP state, for example `REQUESTED` or `STARTED`.
    #[schema(example = "STARTED")]
    state: String,
    /// Where our messages to the consumer go (its `callbackAddress`).
    counter_party_address: String,
    /// The consumer's participant id (its DID), proven by its DCP token.
    #[schema(example = "did:web:consumer.example")]
    counter_party_id: String,
    /// The agreement the transfer is made under.
    agreement_id: String,
    /// The dataset whose data is transferred.
    dataset_id: String,
    /// The format the consumer asked for.
    #[schema(example = "HttpData-PULL")]
    format: String,
    /// Whether a message of ours is on its way to the consumer (for
    /// example the termination, until the consumer acknowledges it).
    message_on_its_way: bool,
    /// Why it ended, once a termination was sent (and the consumer
    /// acknowledged it, or could not be reached) or received (1.6, TD-81).
    /// A transfer that ended before 1.6 has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    termination: Option<TerminationView>,
    /// When it was requested (UTC), from 1.6. For a transfer requested before
    /// 1.6: the time of the upgrade to 1.6.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-14T10:00:00Z")]
    created_at: Option<String>,
    /// When it last changed (UTC), from 1.6, as `createdAt`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-14T10:00:02Z")]
    updated_at: Option<String>,
}

impl From<Transfer> for ProvidedTransferView {
    fn from(transfer: Transfer) -> Self {
        let times = transfer.times;
        Self {
            termination: transfer.termination.map(TerminationView::from),
            created_at: times.map(|t| xsd_date_time(t.created)),
            updated_at: times.map(|t| xsd_date_time(t.updated)),
            state: state_name(transfer.state),
            message_on_its_way: transfer.pending.is_some(),
            provider_pid: transfer.provider_pid,
            consumer_pid: transfer.consumer_pid,
            counter_party_address: transfer.callback_address,
            counter_party_id: transfer.counter_party,
            agreement_id: transfer.agreement_id,
            dataset_id: transfer.dataset_id,
            format: transfer.format,
        }
    }
}

/// One page of transfers as provider.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProvidedTransferPage {
    /// The transfers, in provider pid order.
    transfers: Vec<ProvidedTransferView>,
    /// Pass as `after` to get the next page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

/// Paging for the transfers as provider.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ProvidedPageQuery {
    /// Return transfers whose provider pid sorts after this one.
    after: Option<String>,
    /// How many to return, 1 to 100 (default 100).
    limit: Option<usize>,
}

/// The transfers this connector runs as provider, a page at a time.
#[utoipa::path(
    get,
    path = "/v1/provided-transfers",
    params(ProvidedPageQuery),
    responses(
        (status = 200, description = "One page", body = ProvidedTransferPage),
        (status = 400, description = "Invalid query", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Provided transfers"
)]
pub(super) async fn list(
    State(provided_transfers): State<ProvidedTransfers>,
    query: Result<Query<ProvidedPageQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return problem(StatusCode::BAD_REQUEST, &e.body_text()),
    };
    let limit = q.limit.unwrap_or(MAX_PAGE).clamp(1, MAX_PAGE);
    match provided_transfers.list(q.after.as_deref(), limit) {
        Ok(found) => {
            let next = next_after(&found, limit, |transfer| &transfer.provider_pid);
            Json(ProvidedTransferPage {
                transfers: found.into_iter().map(ProvidedTransferView::from).collect(),
                next,
            })
            .into_response()
        }
        Err(f) => transfer_failed(&f),
    }
}

/// One transfer this connector runs as provider.
#[utoipa::path(
    get,
    path = "/v1/provided-transfers/{providerPid}",
    params(("providerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 200, description = "The transfer", body = ProvidedTransferView),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Provided transfers"
)]
pub(super) async fn one(
    State(provided_transfers): State<ProvidedTransfers>,
    Path(pid): Path<String>,
) -> Response {
    match provided_transfers.get(&pid) {
        Ok(transfer) => Json(ProvidedTransferView::from(transfer)).into_response(),
        Err(f) => transfer_failed(&f),
    }
}

/// End a transfer this connector runs as provider. Access ends at once:
/// the data flow is terminated and every download of it that runs is
/// cut. The DSP termination is sent to the consumer in the background;
/// the state becomes `TERMINATED` once the consumer acknowledges it, or
/// when it cannot be reached. Asked again while the termination is on
/// its way, it answers the same and sends nothing more. Answered 503
/// while another call is changing the transfer (added in 1.2).
#[utoipa::path(
    post,
    path = "/v1/provided-transfers/{providerPid}/termination",
    params(("providerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 202, description = "Access ended; termination on its way", body = ProvidedTransferView),
        (status = 400, description = "The transfer has ended", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
        (status = 500, description = FAILED, body = Problem, content_type = "application/problem+json"),
        (status = 503, description = BUSY, body = Problem, content_type = "application/problem+json",
            headers(("Retry-After" = u32, description = "Seconds to wait before trying again: 1"))),
    ),
    security(("api_key" = [])),
    tag = "Provided transfers"
)]
pub(super) async fn terminate(
    State(provided_transfers): State<ProvidedTransfers>,
    Path(pid): Path<String>,
) -> Response {
    match provided_transfers.terminate(&pid) {
        Ok(transfer) => {
            tracing::info!(transfer = %pid, "transfer terminated by the provider's operator");
            let view = ProvidedTransferView::from(transfer);
            (StatusCode::ACCEPTED, Json(view)).into_response()
        }
        Err(f) => transfer_failed(&f),
    }
}

/// Suspend a `STARTED` transfer this connector runs as provider (TD-11,
/// added in 1.6). Access stops at once: the data flow is suspended, which
/// cuts every download or push of it that runs, and the token is refused
/// until the transfer is started again. The DSP suspension is sent to the
/// consumer in the background (DSP 2025-1, "Transfer Suspension
/// Message": sent by consumer or provider); the state becomes `SUSPENDED`
/// once the consumer acknowledges it. No body.
#[utoipa::path(
    post,
    path = "/v1/provided-transfers/{providerPid}/suspension",
    params(("providerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 202, description = "Access suspended; suspension on its way", body = ProvidedTransferView),
        (status = 400, description = "The transfer is not STARTED, or a message is still on its way", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
        (status = 500, description = FAILED, body = Problem, content_type = "application/problem+json"),
        (status = 503, description = BUSY, body = Problem, content_type = "application/problem+json",
            headers(("Retry-After" = u32, description = "Seconds to wait before trying again: 1"))),
    ),
    security(("api_key" = [])),
    tag = "Provided transfers"
)]
pub(super) async fn suspend(
    State(provided_transfers): State<ProvidedTransfers>,
    Path(pid): Path<String>,
) -> Response {
    act(&provided_transfers, &pid, OwnStep::Suspend)
}

/// Start a `SUSPENDED` transfer this connector runs as provider again,
/// whichever party suspended it (TD-11, added in 1.6). For a pull
/// transfer the data flow gets a new token and the old one stops
/// working; the DSP start message carries the new address, as DSP 2025-1
/// requires ("Transfer Start Message": "The `dataAddress` MUST be
/// provided if the current transfer is a pull transfer"; ADR 0014). A
/// push transfer sends its data again from the start once the consumer
/// has our start message. The start message is sent in the background;
/// the state becomes `STARTED` once the consumer acknowledges it. No
/// body.
#[utoipa::path(
    post,
    path = "/v1/provided-transfers/{providerPid}/start",
    params(("providerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 202, description = "Access given again; start message on its way", body = ProvidedTransferView),
        (status = 400, description = "The transfer is not SUSPENDED (or REQUESTED), or a message is still on its way", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
        (status = 500, description = FAILED, body = Problem, content_type = "application/problem+json"),
        (status = 503, description = BUSY, body = Problem, content_type = "application/problem+json",
            headers(("Retry-After" = u32, description = "Seconds to wait before trying again: 1"))),
    ),
    security(("api_key" = [])),
    tag = "Provided transfers"
)]
pub(super) async fn start_again(
    State(provided_transfers): State<ProvidedTransfers>,
    Path(pid): Path<String>,
) -> Response {
    act(&provided_transfers, &pid, OwnStep::Start)
}

/// Complete a `STARTED` transfer this connector runs as provider (TD-11,
/// added in 1.6): the data flow ends normally, so no new download
/// starts (one that runs is not cut, as after the consumer's completion),
/// and the DSP completion is sent to the consumer in the background (DSP 2025-1, "Transfer Completion Message": sent by
/// consumer or provider). The state becomes `COMPLETED` once the consumer
/// acknowledges it. No body.
#[utoipa::path(
    post,
    path = "/v1/provided-transfers/{providerPid}/completion",
    params(("providerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 202, description = "Data flow completed; completion on its way", body = ProvidedTransferView),
        (status = 400, description = "The transfer is not STARTED, or a message is still on its way", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
        (status = 500, description = FAILED, body = Problem, content_type = "application/problem+json"),
        (status = 503, description = BUSY, body = Problem, content_type = "application/problem+json",
            headers(("Retry-After" = u32, description = "Seconds to wait before trying again: 1"))),
    ),
    security(("api_key" = [])),
    tag = "Provided transfers"
)]
pub(super) async fn complete(
    State(provided_transfers): State<ProvidedTransfers>,
    Path(pid): Path<String>,
) -> Response {
    act(&provided_transfers, &pid, OwnStep::Complete)
}

/// The operator's step on a transfer as provider: the data flow changes
/// at once and the message is sent in the background. Answers 202 with
/// the transfer, or the refusal (400 wrong state or a message on its way,
/// 404 unknown, 500 the data plane refused the step or the store failed,
/// 503 busy).
fn act(provided_transfers: &ProvidedTransfers, provider_pid: &str, step: OwnStep) -> Response {
    match provided_transfers.act(provider_pid, step) {
        Ok(transfer) => {
            tracing::info!(transfer = %provider_pid, step = ?step, "transfer step taken by the provider's operator");
            let view = ProvidedTransferView::from(transfer);
            (StatusCode::ACCEPTED, Json(view)).into_response()
        }
        Err(f) => transfer_failed(&f),
    }
}
