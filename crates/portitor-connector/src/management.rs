// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The management API: what the operator's own systems use to read a
//! provider's catalog, to start and follow negotiations and transfers as
//! consumer, to read and end the transfers it runs as provider (ADR
//! 0027), and to read the dataset harvest jobs (read only, ADR 0020). It
//! is not part of DSP, so it is served on its own port
//! (`PORTITOR_MANAGEMENT_BIND`), never on the DSP port, and every call
//! needs the API key or an access token (`Authorization: Bearer <value>`).
//!
//! The two catalog calls are in the module `catalog`, the transfers as
//! consumer in `transfers`, the transfers as provider (1.1) in
//! `provided_transfers`; the negotiations and the harvest jobs are below.
//!
//! Its `OpenAPI` description is generated from the handlers (utoipa)
//! and served at `GET /v1/openapi.json`; `docs/api/management-openapi.json`
//! is a copy that a test keeps in step.
//!
//! Every call needs the API key or an access token whose scopes allow it
//! (ADR 0034): a valid token without the scope gets HTTP 403
//! (`FORBIDDEN`), and a token without `management-api:edrs:read` sees no
//! `dataAddress` in a transfer.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use portitor_dsp::negotiation::Termination;
use portitor_dsp::negotiation::consumer::{ConsumerNegotiation, MAX_PAGE};
use portitor_dsp::negotiation::provider::Failure;
use portitor_dsp::transfer::provider::Failure as TransferFailure;
use portitor_dsp::{Offer, Role};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, OpenApi, ToSchema};

use crate::harvest::{EntryError, HarvestJob};
use crate::system::xsd_date_time;
use crate::{Connector, Harvest, Negotiations};
use portitor_runtime::access::{CONNECTOR_API, Guard, authorize};
pub use portitor_runtime::access::{DataAddressShown, ManagementAccess, ManagementCaller};
pub use portitor_runtime::api_key::{ApiKey, MIN_KEY_LEN, Problem, problem};
use portitor_runtime::api_key::{BearerKey, FORBIDDEN, UNAUTHORIZED, internal_error};
use portitor_runtime::health;

mod catalog;
mod provided_transfers;
mod transfers;

/// The one value of `protocol` (or `profile`) the catalog calls take.
pub use catalog::DSP_HTTP_2025_1;
use catalog::ProtocolOrProfile;
pub use catalog::{CatalogRequest, DatasetRequest};
pub use transfers::{StartTransfer, TransferPage, TransferView};

/// Where the management port listens unless `PORTITOR_MANAGEMENT_BIND`
/// says otherwise: on this machine only.
pub const DEFAULT_MANAGEMENT_BIND: &str = "127.0.0.1:8081";

/// Where the management port listens, and the API key: the settings
/// shared by the three components, read with
/// `ManagementConfig::from_env(DEFAULT_MANAGEMENT_BIND)`.
pub use portitor_runtime::management::ManagementConfig;

/// 400 with the DSP error's reasons as the detail.
fn refused(reason: &[Value]) -> Response {
    let reasons: Vec<&str> = reason.iter().filter_map(Value::as_str).collect();
    problem(StatusCode::BAD_REQUEST, &reasons.join("; "))
}

fn failed(failure: &Failure) -> Response {
    match failure {
        Failure::BadRequest(e) => refused(&e.reason),
        Failure::NotFound(_) => problem(StatusCode::NOT_FOUND, "no such negotiation"),
        Failure::Store(e) => internal_error("negotiation store", e),
    }
}

/// A DSP state's name, for example `STARTED`.
fn state_name<S: Serialize>(state: S) -> String {
    serde_json::to_value(state)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn transfer_failed(failure: &TransferFailure) -> Response {
    match failure {
        TransferFailure::BadRequest(e) => refused(&e.reason),
        TransferFailure::NotFound(_) => problem(StatusCode::NOT_FOUND, "no such transfer"),
        TransferFailure::Store(e) => internal_error("transfer store", e),
        TransferFailure::DataPlane(e) => internal_error("data plane", e),
        TransferFailure::Busy(_) => busy(),
    }
}

/// HTTP 503 with `Retry-After: 1`: another call is changing the transfer
/// now (it holds the transfer's lease, TD-48); nothing was written.
fn busy() -> Response {
    let mut response = problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "the transfer is being changed; retry",
    );
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
    response
}

/// Start a negotiation as consumer.
///
/// The other party is named as in the catalog calls and as Eclipse EDC
/// names it: `counterPartyAddress` and `counterPartyId` (before 0.13:
/// `providerAddress` and `providerId`, which are now refused as unknown
/// members). EDC's `ContractRequest` and `TransferRequest` carry only
/// `counterPartyAddress` (EDC v1.0.0-RC8, `ContractRequest.java`,
/// `TransferRequest.java`); `counterPartyId` is the name of EDC's
/// `CatalogRequest` and of its `ContractNegotiation` view, and Portitor
/// requires it here, because its token is made for that participant.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartNegotiation {
    /// The provider's DSP endpoint, for example
    /// `https://provider.example/dsp/2025-1` (the catalog's
    /// `DataService` `endpointURL`).
    #[schema(example = "https://provider.example/dsp/2025-1")]
    counter_party_address: String,
    /// The provider's participant id (the catalog's `participantId`): a
    /// `did:web` DID. Our DSP requests are tokens for it, and only it may
    /// answer.
    #[schema(example = "did:web:provider.example")]
    counter_party_id: String,
    /// The dataset id. Optional if the offer has a `target`; offers in a
    /// catalog have none, as the dataset holds them. An empty one is
    /// refused.
    #[schema(example = "urn:uuid:dataset-1")]
    dataset_id: Option<String>,
    /// The offer from the provider's catalog (a DSP 2025-1 `Offer`), copied
    /// unchanged from the dataset's `hasPolicy`.
    #[schema(value_type = Object, example = json!({
        "@id": "urn:uuid:offer-1", "@type": "Offer", "permission": [{"action": "use"}]
    }))]
    offer: Offer,
}

/// A negotiation this connector runs as consumer.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NegotiationView {
    /// Our process id.
    consumer_pid: String,
    /// The provider's process id, once it has answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_pid: Option<String>,
    /// The DSP state, for example `REQUESTED` or `FINALIZED`.
    #[schema(example = "FINALIZED")]
    state: String,
    /// The other party's DSP endpoint: the provider's, as this connector
    /// is the consumer of every negotiation it lists.
    counter_party_address: String,
    /// The other party's participant id: the provider's.
    counter_party_id: String,
    /// The latest offer (DSP 2025-1 `Offer`).
    #[schema(value_type = Object)]
    offer: Value,
    /// The agreement (DSP 2025-1 `Agreement`), once the provider sent it.
    /// Valid for use once `state` is `FINALIZED`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    agreement: Option<Value>,
    /// Why it ended, once a termination was sent or received (1.5). A
    /// negotiation that ended before 1.5 has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    termination: Option<TerminationView>,
    /// When it was started (UTC), from 1.5. For a negotiation started
    /// before 1.5: the time of the upgrade to 1.5. Absent in the answer
    /// that starts it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-14T10:00:00Z")]
    created_at: Option<String>,
    /// When it last changed (UTC), from 1.5, as `createdAt`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-14T10:00:02Z")]
    updated_at: Option<String>,
}

/// The termination that ended a negotiation or, from 1.6, a transfer (DSP
/// 2025-1, "Contract Negotiation Termination Message" and "Transfer
/// Termination Message"), sent or received.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminationView {
    /// Who sent it: `provider` or `consumer`. A negotiation or transfer
    /// whose first request the provider did not take is ended by the
    /// consumer without a message; its reason says so.
    #[schema(example = "provider")]
    by: String,
    /// The message's `code`, if it had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "99")]
    code: Option<String>,
    /// The message's `reason`, as texts: a reason that is not a JSON
    /// string is given as its JSON text. Empty if it had none.
    #[schema(example = json!(["License model does not fit."]))]
    reason: Vec<String>,
}

impl From<Termination> for TerminationView {
    fn from(termination: Termination) -> Self {
        let by = match termination.by {
            Role::Provider => "provider",
            Role::Consumer => "consumer",
        };
        Self {
            by: by.to_owned(),
            code: termination.code,
            reason: termination.reason,
        }
    }
}

impl From<ConsumerNegotiation> for NegotiationView {
    fn from(negotiation: ConsumerNegotiation) -> Self {
        let times = negotiation.times;
        Self {
            termination: negotiation.termination.map(TerminationView::from),
            created_at: times.map(|t| xsd_date_time(t.created)),
            updated_at: times.map(|t| xsd_date_time(t.updated)),
            state: state_name(negotiation.state),
            offer: serde_json::to_value(&negotiation.offer).unwrap_or_default(),
            agreement: negotiation
                .agreement
                .as_ref()
                .and_then(|a| serde_json::to_value(a).ok()),
            consumer_pid: negotiation.consumer_pid,
            provider_pid: negotiation.provider_pid,
            counter_party_address: negotiation.provider_address,
            counter_party_id: negotiation.provider_id,
        }
    }
}

/// One page of negotiations.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NegotiationPage {
    /// The negotiations, in consumer pid order.
    negotiations: Vec<NegotiationView>,
    /// Pass as `after` to get the next page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

/// Paging for the lists.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageQuery {
    /// Return items whose consumer pid sorts after this one.
    after: Option<String>,
    /// How many to return, 1 to 100 (default 100).
    limit: Option<usize>,
}

/// Start a negotiation as consumer. The request to the provider is sent in
/// the background; follow the negotiation with `GET /v1/negotiations/{consumerPid}`.
#[utoipa::path(
    post,
    path = "/v1/negotiations",
    request_body = StartNegotiation,
    responses(
        (status = 201, description = "Started (state REQUESTED)", body = NegotiationView),
        (status = 400, description = "Invalid request", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Negotiations"
)]
async fn start(
    State(negotiations): State<Negotiations>,
    body: Result<Json<StartNegotiation>, JsonRejection>,
) -> Response {
    let mut req = match body {
        Ok(Json(r)) => r,
        Err(e) => return problem(StatusCode::BAD_REQUEST, &e.body_text()),
    };
    if req
        .dataset_id
        .as_deref()
        .is_some_and(|id| id.trim().is_empty())
    {
        return problem(StatusCode::BAD_REQUEST, "datasetId must not be empty");
    }
    match (req.offer.target.as_deref(), req.dataset_id.take()) {
        (Some(target), Some(dataset_id)) if target != dataset_id => {
            return problem(
                StatusCode::BAD_REQUEST,
                "datasetId and the offer's target differ",
            );
        }
        (None, d) => req.offer.target = d,
        _ => {}
    }
    if let Err(e) = portitor_dcp::did_web_url(&req.counter_party_id) {
        let detail = format!("counterPartyId must be a did:web DID: {e}");
        return problem(StatusCode::BAD_REQUEST, &detail);
    }
    match negotiations.start(&req.counter_party_address, &req.counter_party_id, req.offer) {
        Ok(started) => (StatusCode::CREATED, Json(NegotiationView::from(started))).into_response(),
        Err(f) => failed(&f),
    }
}

/// One negotiation, with its agreement once the provider sent it.
#[utoipa::path(
    get,
    path = "/v1/negotiations/{consumerPid}",
    params(("consumerPid" = String, Path, description = "Our process id")),
    responses(
        (status = 200, description = "The negotiation", body = NegotiationView),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown negotiation", body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Negotiations"
)]
async fn one(State(negotiations): State<Negotiations>, Path(cpid): Path<String>) -> Response {
    match negotiations.get(&cpid) {
        Ok(found) => Json(NegotiationView::from(found)).into_response(),
        Err(f) => failed(&f),
    }
}

/// The negotiations this connector runs as consumer, a page at a time.
#[utoipa::path(
    get,
    path = "/v1/negotiations",
    params(PageQuery),
    responses(
        (status = 200, description = "One page", body = NegotiationPage),
        (status = 400, description = "Invalid query", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Negotiations"
)]
async fn list(
    State(negotiations): State<Negotiations>,
    query: Result<Query<PageQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return problem(StatusCode::BAD_REQUEST, &e.body_text()),
    };
    let limit = q.limit.unwrap_or(MAX_PAGE).clamp(1, MAX_PAGE);
    match negotiations.list(q.after.as_deref(), limit) {
        Ok(found) => {
            let next = next_after(&found, limit, |negotiation| &negotiation.consumer_pid);
            Json(NegotiationPage {
                negotiations: found.into_iter().map(NegotiationView::from).collect(),
                next,
            })
            .into_response()
        }
        Err(f) => failed(&f),
    }
}

/// What a harvest run did, counted.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HarvestCountsView {
    /// Entries in the snapshot (or stored datasets checked again).
    seen: u64,
    /// Datasets that entered the catalog (new, or back after a withdrawal).
    added: u64,
    /// Datasets whose content or state changed.
    updated: u64,
    /// Datasets that passed with the same content.
    unchanged: u64,
    /// Datasets no longer in the source: out of the catalog, kept for
    /// transfers under agreements already made.
    withdrawn: u64,
    /// Entries that failed a check; the previous version, if any, stays.
    rejected: u64,
}

/// A harvest run: of the datasets, or of the authority's bundle.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HarvestJobView {
    /// The job id; a newer job has a higher id.
    #[schema(example = 42)]
    id: u64,
    /// What it harvested: `datasets`, or `bundle` (a check for a new
    /// version of the authority's schema and vocabulary bundle; its
    /// counts are all 0, and its summary says which version is in use).
    #[schema(example = "datasets")]
    kind: String,
    /// When it started (UTC).
    #[schema(example = "2026-11-14T10:00:00Z")]
    started_at: String,
    /// When it ended (UTC).
    finished_at: String,
    /// What started it: `start`, `interval`, or `bundle` (a new bundle
    /// version came in, so the stored datasets were checked again).
    #[schema(example = "interval")]
    trigger: String,
    /// The source's name, for example `file:/etc/portitor/datasets.json`,
    /// or the bundles' URL.
    source: String,
    /// SHA-256 of the snapshot (for a bundle, of the new version's
    /// `manifest.json`), hex; absent when the source failed, nothing new
    /// was fetched, or the stored datasets were checked again.
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot_sha256: Option<String>,
    /// `succeeded` (nothing rejected; for a bundle, a new version is in
    /// use), `partial` (some entries rejected), `unchanged` (same snapshot
    /// as the last run; for a bundle, no newer version) or `failed` (the
    /// source could not be read, or a new bundle version was refused; since
    /// 1.8 also: the bundle is stale, or its version in use is not trusted,
    /// or this could not be checked; the catalog and the rules were left as they were).
    #[schema(example = "succeeded")]
    outcome: String,
    /// What the run did.
    counts: HarvestCountsView,
    /// One line for people.
    #[schema(example = "3 seen, 1 added, 0 updated, 2 unchanged, 0 withdrawn, 0 rejected")]
    summary: String,
}

impl From<HarvestJob> for HarvestJobView {
    fn from(job: HarvestJob) -> Self {
        let record = job.record;
        let counts = record.counts;
        Self {
            id: job.id,
            kind: record.kind.name().to_owned(),
            started_at: xsd_date_time(record.started_at),
            finished_at: xsd_date_time(record.finished_at),
            trigger: record.trigger.name().to_owned(),
            source: record.source,
            snapshot_sha256: record.snapshot_sha256,
            outcome: record.outcome.name().to_owned(),
            counts: HarvestCountsView {
                seen: counts.seen,
                added: counts.added,
                updated: counts.updated,
                unchanged: counts.unchanged,
                withdrawn: counts.withdrawn,
                rejected: counts.rejected,
            },
            summary: record.summary,
        }
    }
}

/// Why one entry was rejected.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HarvestErrorView {
    /// The entry's position in the source, from 0; absent for a stored
    /// dataset checked again (`bundle` job).
    #[serde(skip_serializing_if = "Option::is_none")]
    position: Option<u64>,
    /// The dataset's `@id`, if it could be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    dataset_id: Option<String>,
    /// The check that failed: `json`, `dsp`, `odrl` or `shacl`.
    #[schema(example = "odrl")]
    check: String,
    /// What is wrong.
    message: String,
    /// The report of the check, for example a SHACL validation report. A
    /// SHACL report keeps its first 50 results; `resultsNotStored` says
    /// how many more there were.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    report: Option<Value>,
}

impl From<EntryError> for HarvestErrorView {
    fn from(error: EntryError) -> Self {
        Self {
            position: error.position,
            dataset_id: error.dataset_id,
            check: error.kind.name().to_owned(),
            message: error.message,
            report: error.report,
        }
    }
}

/// A harvest job with its entry errors.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HarvestJobDetail {
    /// The job.
    #[serde(flatten)]
    job: HarvestJobView,
    /// The entries it rejected, in the order it found them: at most the
    /// first 1000 (`counts.rejected` has the total, and the summary says
    /// when some were not stored).
    errors: Vec<HarvestErrorView>,
}

/// One page of harvest jobs.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HarvestJobPage {
    /// The jobs, newest first.
    jobs: Vec<HarvestJobView>,
    /// Pass as `after` to get the next (older) page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<u64>,
}

/// Paging for the harvest jobs.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct JobPageQuery {
    /// Return jobs older than the job with this id.
    after: Option<u64>,
    /// How many to return, 1 to 100 (default 100).
    limit: Option<usize>,
}

/// The dataset harvest runs, newest first, a page at a time. The last
/// 100 runs are kept.
#[utoipa::path(
    get,
    path = "/v1/harvest-jobs",
    params(JobPageQuery),
    responses(
        (status = 200, description = "One page", body = HarvestJobPage),
        (status = 400, description = "Invalid query", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Harvest"
)]
async fn list_harvest_jobs(
    State(harvest): State<Harvest>,
    query: Result<Query<JobPageQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return problem(StatusCode::BAD_REQUEST, &e.body_text()),
    };
    let limit = q.limit.unwrap_or(MAX_PAGE).clamp(1, MAX_PAGE);
    match harvest.jobs(q.after, limit) {
        Ok(found) => {
            let next = if found.len() == limit {
                found.last().map(|job| job.id)
            } else {
                None
            };
            Json(HarvestJobPage {
                jobs: found.into_iter().map(HarvestJobView::from).collect(),
                next,
            })
            .into_response()
        }
        Err(e) => internal_error("harvest store", &e),
    }
}

/// One dataset harvest run, with the entries it rejected and why. A job
/// stores at most the first 1000 entry errors, so the answer has no pages.
#[utoipa::path(
    get,
    path = "/v1/harvest-jobs/{id}",
    params(("id" = u64, Path, description = "The job id")),
    responses(
        (status = 200, description = "The job", body = HarvestJobDetail),
        (status = 400, description = "The id is not a number", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = 403, description = FORBIDDEN, body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown job (or deleted: only the last 100 are kept)", body = Problem, content_type = "application/problem+json"),
    ),
    security(("api_key" = [])),
    tag = "Harvest"
)]
async fn one_harvest_job(
    State(harvest): State<Harvest>,
    id: Result<Path<u64>, axum::extract::rejection::PathRejection>,
) -> Response {
    let Path(id) = match id {
        Ok(id) => id,
        Err(e) => return problem(StatusCode::BAD_REQUEST, &e.body_text()),
    };
    match harvest.job(id) {
        Ok(Some((job, errors))) => Json(HarvestJobDetail {
            job: HarvestJobView::from(job),
            errors: errors.into_iter().map(HarvestErrorView::from).collect(),
        })
        .into_response(),
        Ok(None) => problem(StatusCode::NOT_FOUND, "no such harvest job"),
        Err(e) => internal_error("harvest store", &e),
    }
}

/// The `after` value for the next page: the last key of a full page.
fn next_after<T>(found: &[T], limit: usize, key: impl Fn(&T) -> &String) -> Option<String> {
    (found.len() == limit)
        .then(|| found.last().map(|l| key(l).clone()))
        .flatten()
}

/// The `OpenAPI` description of the management API.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Portitor management API",
        description = "Reads a provider's catalog, starts and follows contract negotiations and transfers in which this connector is the consumer, reads and ends the transfers it runs as provider, and shows the dataset harvest jobs (read only). Served on its own port (PORTITOR_MANAGEMENT_BIND), never on the DSP port. Every call except this description, the health checks (/api/check/...) and GET /health needs the API key or, from 1.7, an OAuth 2.0 access token of the participant's identity provider (see the api_key security scheme). Without PORTITOR_MANAGEMENT_API_KEY_FILE and PORTITOR_OAUTH2_ISSUER, the port serves the health checks only. A token's scope claim decides what it may call: management-api:read for reads (GET, and asking a provider for its catalog or a dataset), management-api:write (or :admin) for the rest, and management-api:edrs:read to see a transfer's dataAddress; a valid token without the scope gets HTTP 403. The API key keeps every right. Every route answers 503 with a problem document when the request took longer than 60 seconds; at most 4 catalog or dataset answers are read from providers at a time, and a further request waits within those 60 seconds. The data plane token (the authorization property of a transfer's dataAddress) is opaque too: send it as it is, do not parse it; a 1.x release may issue another form.",
        license(name = "Apache-2.0", identifier = "Apache-2.0"),
    ),
    paths(
        catalog::request_catalog,
        catalog::request_dataset,
        start,
        one,
        list,
        transfers::start_transfer,
        transfers::one_transfer,
        transfers::list_transfers,
        transfers::complete_transfer,
        transfers::terminate_transfer,
        transfers::suspend_transfer,
        transfers::start_transfer_again,
        provided_transfers::list,
        provided_transfers::one,
        provided_transfers::terminate,
        provided_transfers::suspend,
        provided_transfers::start_again,
        provided_transfers::complete,
        list_harvest_jobs,
        one_harvest_job
    ),
    components(schemas(
        CatalogRequest,
        DatasetRequest,
        StartNegotiation,
        NegotiationView,
        TerminationView,
        NegotiationPage,
        StartTransfer,
        TransferView,
        TransferPage,
        provided_transfers::ProvidedTransferView,
        provided_transfers::ProvidedTransferPage,
        HarvestCountsView,
        HarvestJobView,
        HarvestErrorView,
        HarvestJobDetail,
        HarvestJobPage,
        Problem
    )),
    modifiers(&BearerKey, &ProtocolOrProfile),
    tags(
        (name = "Catalog", description = "A provider's catalog and datasets, read as consumer (DSP 2025-1). The request bodies are those of Eclipse EDC's management API v4."),
        (name = "Negotiations", description = "Contract negotiations as consumer (DSP 2025-1)"),
        (name = "Transfers", description = "Transfer processes as consumer (DSP 2025-1): pull, and push into the object storage (ADR 0027)"),
        (name = "Provided transfers", description = "Transfer processes as provider (DSP 2025-1): read them; end, suspend, start again or complete one. Access changes at once (ADR 0027, TD-11)"),
        (name = "Harvest", description = "Dataset harvest runs: datasets come from the source into the catalog (ADR 0020). Read only.")
    )
)]
pub struct ManagementApi;

/// The `OpenAPI` description as pretty JSON, with the crate's version.
#[must_use]
pub fn openapi_json() -> String {
    let mut doc = health::with_health_api(ManagementApi::openapi());
    env!("CARGO_PKG_VERSION").clone_into(&mut doc.info.version);
    doc.to_pretty_json().unwrap_or_default()
}

/// The management API router. Every route except `GET /v1/openapi.json`
/// and `GET /health` needs the API key or an access token with the
/// right scope (`access`, ADR 0034).
pub fn router(connector: Connector, access: impl Into<ManagementAccess>) -> Router {
    let guard = std::sync::Arc::new(Guard::new(CONNECTOR_API, access.into()));
    let protected = Router::new()
        .route("/v1/catalog/request", post(catalog::request_catalog))
        .route(
            "/v1/catalog/dataset/request",
            post(catalog::request_dataset),
        )
        .route("/v1/negotiations", get(list).post(start))
        .route("/v1/negotiations/{consumerPid}", get(one))
        .route(
            "/v1/transfers",
            get(transfers::list_transfers).post(transfers::start_transfer),
        )
        .route("/v1/transfers/{consumerPid}", get(transfers::one_transfer))
        .route(
            "/v1/transfers/{consumerPid}/completion",
            post(transfers::complete_transfer),
        )
        .route(
            "/v1/transfers/{consumerPid}/termination",
            post(transfers::terminate_transfer),
        )
        .route(
            "/v1/transfers/{consumerPid}/suspension",
            post(transfers::suspend_transfer),
        )
        .route(
            "/v1/transfers/{consumerPid}/start",
            post(transfers::start_transfer_again),
        )
        .route("/v1/provided-transfers", get(provided_transfers::list))
        .route(
            "/v1/provided-transfers/{providerPid}",
            get(provided_transfers::one),
        )
        .route(
            "/v1/provided-transfers/{providerPid}/termination",
            post(provided_transfers::terminate),
        )
        .route(
            "/v1/provided-transfers/{providerPid}/suspension",
            post(provided_transfers::suspend),
        )
        .route(
            "/v1/provided-transfers/{providerPid}/start",
            post(provided_transfers::start_again),
        )
        .route(
            "/v1/provided-transfers/{providerPid}/completion",
            post(provided_transfers::complete),
        )
        .route("/v1/harvest-jobs", get(list_harvest_jobs))
        .route("/v1/harvest-jobs/{id}", get(one_harvest_job))
        .route_layer(middleware::from_fn_with_state(guard, authorize))
        .with_state(connector);
    let spec = openapi_json();
    Router::new()
        .route(
            "/v1/openapi.json",
            get(move || async move { ([(header::CONTENT_TYPE, "application/json")], spec) }),
        )
        .route("/health", get(|| async { "ok" }))
        .merge(protected)
}
