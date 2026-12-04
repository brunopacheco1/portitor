// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The transfers this connector runs as consumer: request one, read and
//! list them, and its own steps on one (complete, terminate, suspend,
//! start again). Each step is saved with its message (outbox, ADR 0007),
//! which is sent in the background.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use portitor_dsp::transfer::consumer::{ConsumerTransfer, ConsumerTransferDecision, MAX_PAGE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

use super::{
    FORBIDDEN, PageQuery, TerminationView, UNAUTHORIZED, next_after, problem, state_name,
    transfer_failed,
};
use crate::Transfers;
use crate::system::xsd_date_time;
use portitor_runtime::access::{DataAddressShown, ManagementCaller};
use portitor_runtime::api_key::Problem;

/// The format a transfer request gets when it names none: pull over HTTP.
const PULL_FORMAT: &str = "HttpData-PULL";

fn pull_format() -> String {
    PULL_FORMAT.to_owned()
}

/// Request a transfer as consumer.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartTransfer {
    /// The `@id` of the agreement of one of our `FINALIZED` negotiations.
    /// The transfer is requested from the provider of that negotiation.
    #[schema(example = "urn:uuid:agreement-1")]
    agreement_id: String,
    /// A format of one of the dataset's distributions: `HttpData-PULL`
    /// (the default), or, since 1.1, `HttpData-PUSH`, where the provider
    /// sends the data to this connector, which stores it in its push
    /// bucket. `HttpData-PUSH` needs the object storage settings and
    /// `PORTITOR_PUSH_BUCKET`; without them the request is refused (400).
    #[serde(default = "pull_format")]
    #[schema(example = "HttpData-PULL")]
    format: String,
}

/// A transfer this connector runs as consumer.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransferView {
    /// Our process id.
    consumer_pid: String,
    /// The provider's process id, once it has answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_pid: Option<String>,
    /// The DSP state, for example `REQUESTED` or `STARTED`.
    #[schema(example = "STARTED")]
    state: String,
    /// The other party's DSP endpoint: the provider's, as this connector
    /// is the consumer of every transfer it lists.
    counter_party_address: String,
    /// The other party's participant id: the provider's.
    counter_party_id: String,
    /// The agreement the transfer is made under.
    agreement_id: String,
    /// The format asked for.
    format: String,
    /// Where to fetch the data, with the access token (DSP 2025-1
    /// `DataAddress`): send `GET <endpoint>` with `Authorization: Bearer
    /// <the authorization property>` (its `authType` property says
    /// `bearer`). Present while the transfer is `STARTED` or `SUSPENDED`;
    /// the token works only while it is `STARTED`. The token is an opaque
    /// string: send it as it is and do not parse it; a 1.x release may
    /// issue another form. Left out for a caller whose access token lacks
    /// the scope `management-api:edrs:read` (from 1.7, ADR 0034); the API
    /// key always gets it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    data_address: Option<Value>,
    /// A push transfer (`HttpData-PUSH`, since 1.1): the key of the object
    /// in the push bucket (`PORTITOR_PUSH_BUCKET`) that holds the data,
    /// once data has arrived. A push transfer never has a `dataAddress`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "urn:uuid:4f1c2d3e-0000-4000-8000-000000000001")]
    object_key: Option<String>,
    /// Why it ended, once a termination was sent (and the provider
    /// acknowledged it, or could not be reached) or received (1.6, TD-81).
    /// A transfer that ended before 1.6 has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    termination: Option<TerminationView>,
    /// When it was requested (UTC), from 1.6. For a transfer requested before
    /// 1.6: the time of the upgrade to 1.6. Absent in the answer
    /// that requests it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-14T10:00:00Z")]
    created_at: Option<String>,
    /// When it last changed (UTC), from 1.6, as `createdAt`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-14T10:00:02Z")]
    updated_at: Option<String>,
}

impl From<ConsumerTransfer> for TransferView {
    fn from(transfer: ConsumerTransfer) -> Self {
        let times = transfer.times;
        Self {
            termination: transfer.termination.map(TerminationView::from),
            created_at: times.map(|t| xsd_date_time(t.created)),
            updated_at: times.map(|t| xsd_date_time(t.updated)),
            state: state_name(transfer.state),
            data_address: transfer
                .data_address
                .as_ref()
                .and_then(|a| serde_json::to_value(a).ok()),
            consumer_pid: transfer.consumer_pid,
            provider_pid: transfer.provider_pid,
            counter_party_address: transfer.provider_address,
            counter_party_id: transfer.provider_id,
            agreement_id: transfer.agreement_id,
            format: transfer.format,
            object_key: None,
        }
    }
}

/// The view of `transfer` for `caller`, with the key of the object its
/// pushed data went into, if any. The data address is left out unless
/// the caller may read it (ADR 0034).
fn view(
    transfers: &Transfers,
    transfer: ConsumerTransfer,
    caller: &ManagementCaller,
) -> TransferView {
    let object_key = transfers.object_key(&transfer.consumer_pid);
    let mut view = TransferView {
        object_key,
        ..TransferView::from(transfer)
    };
    if !caller.may_read_data_address {
        view.data_address = None;
    }
    view
}

/// `response`, marked for the audit line when it holds a data address
/// (`shown`).
fn marked(mut response: Response, shown: bool) -> Response {
    if shown {
        response.extensions_mut().insert(DataAddressShown);
    }
    response
}

/// `view` as JSON with `status`, marked when it holds a data address.
fn answer(status: StatusCode, view: TransferView) -> Response {
    let shown = view.data_address.is_some();
    marked((status, Json(view)).into_response(), shown)
}

/// One page of transfers.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransferPage {
    /// The transfers, in consumer pid order.
    transfers: Vec<TransferView>,
    /// Pass as `after` to get the next page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

/// Request a transfer as consumer, under an agreement from one of our
/// negotiations. The request is sent in the background; follow the
/// transfer with `GET /v1/transfers/{consumerPid}` until it is `STARTED`
/// and has a `dataAddress` (pull), or until it has an `objectKey` (push).
/// A push transfer is completed by the provider once the data is in the
/// push bucket.
#[utoipa::path(
    post,
    path = "/v1/transfers",
    request_body = StartTransfer,
    responses(
        (status = 201, description = "Requested (state REQUESTED)", body = TransferView),
        (status = 400, description = "Invalid request, no finalized negotiation holds the agreement, or HttpData-PUSH without object storage and a push bucket", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Transfers"
)]
pub(super) async fn start_transfer(
    State(transfers): State<Transfers>,
    Extension(caller): Extension<ManagementCaller>,
    body: Result<Json<StartTransfer>, JsonRejection>,
) -> Response {
    let req = match body {
        Ok(Json(r)) => r,
        Err(e) => return problem(StatusCode::BAD_REQUEST, &e.body_text()),
    };
    match transfers.request(&req.agreement_id, &req.format) {
        Ok(transfer) => answer(StatusCode::CREATED, view(&transfers, transfer, &caller)),
        Err(f) => transfer_failed(&f),
    }
}

/// One transfer, with its data address once the provider started it.
#[utoipa::path(
    get,
    path = "/v1/transfers/{consumerPid}",
    params(("consumerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 200, description = "The transfer", body = TransferView),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Transfers"
)]
pub(super) async fn one_transfer(
    State(transfers): State<Transfers>,
    Extension(caller): Extension<ManagementCaller>,
    Path(cpid): Path<String>,
) -> Response {
    match transfers.get(&cpid) {
        Ok(transfer) => answer(StatusCode::OK, view(&transfers, transfer, &caller)),
        Err(f) => transfer_failed(&f),
    }
}

/// The transfers this connector runs as consumer, a page at a time.
#[utoipa::path(
    get,
    path = "/v1/transfers",
    params(PageQuery),
    responses(
        (status = 200, description = "One page", body = TransferPage),
        (status = 400, description = "Invalid query", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Transfers"
)]
pub(super) async fn list_transfers(
    State(transfers): State<Transfers>,
    Extension(caller): Extension<ManagementCaller>,
    query: Result<Query<PageQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return problem(StatusCode::BAD_REQUEST, &e.body_text()),
    };
    let limit = q.limit.unwrap_or(MAX_PAGE).clamp(1, MAX_PAGE);
    match transfers.list(q.after.as_deref(), limit) {
        Ok(found) => {
            let next = next_after(&found, limit, |transfer| &transfer.consumer_pid);
            let mut views = Vec::new();
            for transfer in found {
                views.push(view(&transfers, transfer, &caller));
            }
            let shown = views.iter().any(|t| t.data_address.is_some());
            marked(
                Json(TransferPage {
                    transfers: views,
                    next,
                })
                .into_response(),
                shown,
            )
        }
        Err(f) => transfer_failed(&f),
    }
}

/// Complete a `STARTED` transfer: we have the data and need no more. The
/// completion is sent in the background.
#[utoipa::path(
    post,
    path = "/v1/transfers/{consumerPid}/completion",
    params(("consumerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 202, description = "Completion on its way; the state changes once the provider acknowledges it", body = TransferView),
        (status = 400, description = "The transfer is not STARTED, or a message is still on its way", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Transfers"
)]
pub(super) async fn complete_transfer(
    State(transfers): State<Transfers>,
    Extension(caller): Extension<ManagementCaller>,
    Path(cpid): Path<String>,
) -> Response {
    act(
        &transfers,
        &caller,
        &cpid,
        ConsumerTransferDecision::Complete,
    )
}

/// End a transfer that has not ended yet. The termination is sent in the
/// background.
#[utoipa::path(
    post,
    path = "/v1/transfers/{consumerPid}/termination",
    params(("consumerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 202, description = "Termination on its way; the state changes once the provider acknowledges it", body = TransferView),
        (status = 400, description = "The transfer has ended, or a message is still on its way", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Transfers"
)]
pub(super) async fn terminate_transfer(
    State(transfers): State<Transfers>,
    Extension(caller): Extension<ManagementCaller>,
    Path(cpid): Path<String>,
) -> Response {
    act(
        &transfers,
        &caller,
        &cpid,
        ConsumerTransferDecision::Terminate,
    )
}

/// Suspend a `STARTED` transfer: the provider's data plane refuses the
/// token until the transfer is started again. The suspension is sent in
/// the background (added in 1.1).
#[utoipa::path(
    post,
    path = "/v1/transfers/{consumerPid}/suspension",
    params(("consumerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 202, description = "Suspension on its way; the state changes once the provider acknowledges it", body = TransferView),
        (status = 400, description = "The transfer is not STARTED, or a message is still on its way", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Transfers"
)]
pub(super) async fn suspend_transfer(
    State(transfers): State<Transfers>,
    Extension(caller): Extension<ManagementCaller>,
    Path(cpid): Path<String>,
) -> Response {
    act(
        &transfers,
        &caller,
        &cpid,
        ConsumerTransferDecision::Suspend,
    )
}

/// Start a `SUSPENDED` transfer again, whichever party suspended it (DSP
/// 2025-1 lets either party start it again). For a pull transfer, the
/// token in `dataAddress` stays the same and works again once the
/// transfer is `STARTED`; the provider sends no new address (ADR 0013).
/// For a push transfer, the start message carries a new token for our
/// receiving route, and the old one stops working (ADR 0027). The start
/// message is sent in the background (added in 1.1).
#[utoipa::path(
    post,
    path = "/v1/transfers/{consumerPid}/start",
    params(("consumerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 202, description = "Start message on its way; the state changes once the provider acknowledges it", body = TransferView),
        (status = 400, description = "The transfer is not SUSPENDED, or a message is still on its way", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown transfer", body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Transfers"
)]
pub(super) async fn start_transfer_again(
    State(transfers): State<Transfers>,
    Extension(caller): Extension<ManagementCaller>,
    Path(cpid): Path<String>,
) -> Response {
    act(&transfers, &caller, &cpid, ConsumerTransferDecision::Start)
}

/// Our own step on a transfer: saved with its message (outbox, ADR 0007),
/// which is sent in the background. Answers 202 with the transfer, or the
/// refusal (400 wrong state or a message on its way, 404 unknown).
fn act(
    transfers: &Transfers,
    caller: &ManagementCaller,
    consumer_pid: &str,
    decision: ConsumerTransferDecision,
) -> Response {
    match transfers.act(consumer_pid, decision) {
        Ok(transfer) => answer(StatusCode::ACCEPTED, view(transfers, transfer, caller)),
        Err(f) => transfer_failed(&f),
    }
}
