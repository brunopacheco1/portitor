// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Portitor connector. This crate holds adapters only (ADR 0004): the
//! protocol rules live in the domain crates (`portitor-dsp`,
//! `portitor-dcp`, `portitor-dps`). Where to look:
//!
//! - `lib.rs` (this file): [`build`], which puts the HTTP routes
//!   together and returns the [`Connector`]'s handles. The settings ([`Config`]) are in
//!   `config.rs`, the catalog routes in `catalog.rs`.
//! - [`handles`]: what the binary and the management API call, one handle
//!   per topic: negotiations, transfers as consumer and as provider, the
//!   harvest, other providers' catalogs, the outbox loop.
//! - [`ports`]: which adapter sits behind each port, chosen at start.
//! - [`negotiation`], [`consumer`]: contract negotiation as provider and
//!   as consumer (HTTP handlers and the sending of their messages).
//! - [`transfer`], [`consumer_transfer`]: the transfer process, the same
//!   way.
//! - `outbox`: sending saved DSP messages, retries and proof of delivery
//!   (ADR 0007).
//! - [`catalog_reader`]: reading a provider's catalog as consumer, for
//!   the management API.
//! - [`data_plane`], [`data_flows`]: how the built-in data plane (crate
//!   `portitor-dataplane`, ADR 0028) is started and its route served, and
//!   the Data Plane Signaling link to it (ADR 0013).
//! - [`receiving`]: the consumer's route that receives a push (ADR 0027),
//!   with the data plane crate's S3 client and audit line.
//! - [`flow_membership`]: the consumer's membership checked again on
//!   every use of a data flow (ADR 0027, section 7), the control plane's
//!   side of the data plane's `AccessGate` port.
//! - [`harvest`]: datasets come from a source (the datasets file) into a
//!   read copy, checked entry by entry; every run is a stored job
//!   (ADR 0020).
//! - [`bundle_harvest`], [`shacl`]: the authority's signed bundle (ADR
//!   0005; source and read copy in `portitor-bundle`), new versions pulled
//!   without a restart, and its rules: the SHACL check of each harvested
//!   dataset, and the SHACL guard on DSP messages.
//! - [`store`]: everything kept in the database (PostgreSQL or a `SQLite`
//!   file).
//! - [`management`]: the management API for your own systems.
//! - [`auth`]: who calls a DSP endpoint, and our tokens on the DSP
//!   requests we send (DCP, ADR 0016).
//! - [`http_client`], [`system`]: outbound HTTP, ids and time.
//!
//! Errors are often returned as `Box<Failure>` rather than `Failure`: a
//! `Failure` holds a whole DSP error message, and boxing keeps every
//! `Result` small (Clippy's `result_large_err` rule).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use portitor_dsp::catalog::CatalogService;
use portitor_dsp::{Binding, ProtocolVersion, VERSION, VersionResponse};
use portitor_runtime::internal_addresses::InternalAddresses;
use portitor_runtime::request_size::small_message;

pub mod auth;
mod catalog;
pub mod catalog_reader;
mod config;
pub mod consumer;
pub mod consumer_transfer;
pub mod data_flows;
pub mod data_plane;
pub mod flow_membership;
pub mod handles;
pub mod harvest;
pub mod health;
pub mod http_client;
mod inbound;
pub mod management;
pub mod negotiation;
mod outbox;
pub mod ports;
pub mod receiving;
// the signed schema and vocabulary bundle (ADR 0005): where it comes
// from and its read copy are in `portitor-bundle` (its settings are read
// by `portitor_bundle::source::BundleConfig`, not by `Config`); here, the
// harvester that pulls new versions
pub mod bundle_harvest;
// the bundle's rules: SHACL dataset check, message guard
pub mod shacl;
mod state_events;
pub mod store;
pub mod system;
#[cfg(feature = "tck")]
pub mod tck;
#[cfg(test)]
mod test_stores;
pub mod transfer;

pub use config::{
    Config, ConfigError, DEFAULT_BIND, DEFAULT_DATA_TOKEN_SECONDS, DEFAULT_DB_FILE,
    MAX_SETTING_SECONDS, REMOVED_SETTINGS, default_bundle_cache_dir,
};
pub use handles::{
    Connector, Harvest, Negotiations, OutboxLoop, ProvidedTransfers, ProviderCatalogs, Transfers,
};
pub use http_client::HttpSender;
pub use ports::Ports;

/// The HTTP client of the DSP messages we send to other participants
/// (the outbox, state queries): it never sends our trace context, and
/// its measures do not name the hosts (ADR 0023, section 4;
/// `tests/trace_context.rs`). Plain `http://` only with `allow_http`.
///
/// For the provider's messages to consumers ([`Ports::sender`]), whose
/// callback addresses the consumers chose, pass the settings' block on
/// internal addresses (R-17); for the consumer's messages to providers
/// ([`Ports::sender_to_providers`]), whose address our operator gave, pass
/// [`InternalAddresses::default`] (off).
///
/// # Errors
/// The HTTP client cannot be built.
pub fn dsp_sender(
    allow_http: bool,
    internal_addresses: &InternalAddresses,
) -> Result<HttpSender, String> {
    HttpSender::for_partner_urls(allow_http, internal_addresses)
}

/// The connector's ports on `store`, with the binary's two DSP senders
/// and its rule for internal addresses (R-17):
///
/// - [`Ports::sender`], to consumers at the callback addresses they
///   chose: with `internal_addresses`;
/// - [`Ports::sender_to_providers`], to providers at the address our
///   operator gave in the management API: without (the block is off);
/// - [`Ports::internal_addresses`], for the clients the connector builds
///   itself (the data plane's push to a consumer's endpoint). The data
///   plane's reads of our own data sources do not use it.
///
/// With the `tck` feature, the sender to consumers waits for the start
/// ([`tck::LateStart`]).
///
/// # Errors
/// An HTTP client cannot be built.
pub fn ports_for_partners(
    store: &std::sync::Arc<store::ConnectorStore>,
    allow_http: bool,
    internal_addresses: &InternalAddresses,
) -> Result<Ports, String> {
    let to_consumers = dsp_sender(allow_http, internal_addresses)?;
    #[cfg(feature = "tck")]
    let to_consumers = tck::LateStart(to_consumers);
    let mut ports = Ports::new(std::sync::Arc::new(to_consumers), store);
    let to_providers = dsp_sender(allow_http, &InternalAddresses::default())?;
    ports.sender_to_providers = std::sync::Arc::new(to_providers);
    ports.internal_addresses = internal_addresses.clone();
    Ok(ports)
}

/// Path prefix of the DSP 2025-1 endpoints.
pub const DSP_PATH: &str = "/dsp/2025-1";

/// Path prefix of the consumer's callback endpoints (below [`DSP_PATH`]).
/// Providers send their messages for our negotiations here.
pub const CALLBACK_PATH: &str = "/dsp/2025-1/callback";

/// How often the binary sweeps the transfers as provider for data plane
/// steps left over ([`ProvidedTransfers::schedule_sweep`], TD-48). A
/// third of a lease (`portitor_dsp::transfer::provider::LEASE_SECONDS`,
/// 30 seconds), so such a step runs at most 40 seconds after its process
/// stopped. The sweep reads one partial index, almost always empty. Not a
/// setting: settings are frozen (`docs/STABILITY.md`).
pub const TRANSFER_SWEEP_EVERY: Duration = Duration::from_secs(10);

/// How often each process looks for work that nobody leases
/// ([`OutboxLoop::schedule`]; ADR 0029, TD-53 and TD-54): pending
/// DSP messages, and pushes that should run. One second, as the wait of
/// Eclipse EDC's state machines between two rounds. A round reads the
/// pending messages and the leases; when nothing is left over it sends
/// nothing. Not a setting: settings are frozen (`docs/STABILITY.md`).
pub const OUTBOX_LOOP_EVERY: Duration = Duration::from_secs(1);

/// Why the connector cannot start: its stored read copy cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartError(pub String);

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cannot read the stored datasets: {}", self.0)
    }
}

impl std::error::Error for StartError {}

/// What the catalog routes ([`catalog`]) and the version route share.
pub(crate) struct AppState {
    pub(crate) catalog: CatalogService<harvest::StoredCatalog>,
    pub(crate) versions: VersionResponse,
    /// Reads the caller's credentials for the datasets' access policies
    /// (ADR 0019, amendment in 1.4).
    pub(crate) verifier: Arc<dyn auth::CallerVerifier>,
    /// The credential types policies may use.
    pub(crate) credential_types: portitor_dsp::policy::CredentialTypes,
}

/// Builds the HTTP router (the HTTPS binding adapter), with the
/// negotiation endpoints on `ports`.
///
/// The data service `@id` is the DSP endpoint URL and the catalog `@id` is
/// that URL plus `/catalog`, so both stay the same across restarts.
///
/// # Errors
///
/// The stored datasets cannot be read (see [`build`]).
pub fn router(config: &Config, ports: Ports) -> Result<Router, StartError> {
    build(config, ports)
        .map(|(router, connector)| router.merge(connector.transfers.receiving_routes()))
}

/// What `/.well-known/dspace-version` answers: the one DSP version, at
/// `service_id`.
fn versions(service_id: String) -> VersionResponse {
    VersionResponse {
        protocol_versions: vec![ProtocolVersion {
            version: VERSION.to_owned(),
            path: DSP_PATH.to_owned(),
            binding: Binding::Https,
            service_id: Some(service_id),
            identifier_type: Some("did:web".to_owned()),
            // every DSP endpoint needs a DCP token (ADR 0016)
            auth: Some(portitor_dsp::Auth {
                protocol: "DCP".to_owned(),
                version: "1.0".to_owned(),
                profile: vec![
                    portitor_dcp::credential::Profile::Vc11.alias().to_owned(),
                    portitor_dcp::credential::Profile::Vc20.alias().to_owned(),
                ],
            }),
        }],
    }
}

/// Like [`router`], and also returns the connector's handles
/// ([`Connector`]: the six handles of `handles.rs`). Runs the first
/// dataset harvest before it returns, so the catalog is ready when the
/// router serves; a source or a dataset that fails does not stop it
/// (ADR 0020).
///
/// That first run is blocking work (it reads the source, checks every
/// entry, writes the database) done on the calling thread, also when called
/// from async code. That is acceptable once at start, before anything is
/// served; the scheduled runs use `spawn_blocking`.
///
/// # Errors
///
/// The stored datasets cannot be read.
pub fn build(config: &Config, ports: Ports) -> Result<(Router, Connector), StartError> {
    let endpoint_url = format!("{}{DSP_PATH}", config.public_url.trim_end_matches('/'));
    let service_id = endpoint_url.clone();
    let mut ports = ports;
    ports.credential_types = config.credential_types.clone();
    let harvester = Arc::new(start_harvest(config, &ports.harvest, &service_id)?);
    // read from the database on each request (ADR 0029, D4)
    let datasets = harvester.catalog();
    let callback_address = format!("{}{CALLBACK_PATH}", config.public_url.trim_end_matches('/'));
    let negotiation_consumer = Arc::new(consumer::Consumer::new(
        &ports,
        callback_address.clone(),
        config.participant_id.clone(),
        config.allow_http,
    ));
    let (transfer_consumer, receiving) =
        receiving::consumer_transfers(config, &ports, callback_address);
    #[cfg(feature = "tck")]
    {
        // the adapter itself (`.0`), not the `Shared` around it: see
        // `tck::StoredAgreements`
        let stored = tck::StoredAgreements(Arc::clone(&ports.transfers.agreements.0));
        ports.transfers.agreements = ports::Shared(Arc::new(tck::TckAgreements(stored)));
    }
    let verifier = Arc::clone(&ports.verifier);
    let catalog_reader = Arc::new(catalog_reader::CatalogReader::new(
        &ports,
        config.allow_http,
    ));
    let (data_plane, gate) = match data_plane::start(config, &mut ports, &datasets) {
        Some((plane, gate)) => (Some(plane), Some(gate)),
        None => (None, None),
    };
    let transfer_provider = transfer::TransferProvider::new_shared(
        &ports,
        datasets.clone(),
        config.allow_http,
        data_plane.clone(),
    );
    if let Some(gate) = gate {
        // the data plane ends a transfer whose consumer is no longer a
        // member as the provider's own termination (ADR 0027)
        let ender = transfer::EndsThroughProvider(Arc::downgrade(&transfer_provider));
        gate.ends_transfers_with(Arc::new(ender));
    }
    let leases = ports.leases.clone();
    let negotiation_provider = Arc::new(negotiation::Provider::new(
        ports,
        datasets.clone(),
        config.participant_id.clone(),
        config.allow_http,
    ));
    let catalog = CatalogService::new(
        datasets,
        format!("{endpoint_url}/catalog"),
        config.participant_id.clone(),
        service_id.clone(),
        endpoint_url,
    );
    let versions = versions(service_id);
    let connector = Connector {
        negotiations: handles::Negotiations::new(Arc::clone(&negotiation_consumer)),
        transfers: handles::Transfers::new(Arc::clone(&transfer_consumer), receiving),
        provided_transfers: handles::ProvidedTransfers::new(Arc::clone(&transfer_provider)),
        harvest: handles::Harvest::new(harvester, leases.clone()),
        provider_catalogs: handles::ProviderCatalogs::new(catalog_reader),
        outbox: handles::OutboxLoop::new(
            Arc::clone(&negotiation_provider),
            Arc::clone(&negotiation_consumer),
            Arc::clone(&transfer_provider),
            Arc::clone(&transfer_consumer),
            leases,
        ),
    };
    let state = Arc::new(AppState {
        catalog,
        versions,
        verifier: Arc::clone(&verifier),
        credential_types: config.credential_types.clone(),
    });
    // open: discovery (DSP 2025-1), health, and the data plane, which
    // checks its own tokens (ADR 0013)
    let open = Router::new()
        .route("/.well-known/dspace-version", get(version))
        .route("/health", get(|| async { "ok" }))
        .with_state(Arc::clone(&state))
        .merge(data_plane::routes(data_plane));
    let dsp = dsp_routes(
        state,
        negotiation_provider,
        transfer_provider,
        &negotiation_consumer,
        &transfer_consumer,
        verifier,
    );
    let router = open
        .merge(dsp)
        .merge(tck_routes(negotiation_consumer, transfer_consumer));
    Ok((router, connector))
}

/// Every DSP endpoint of the connector, as provider and as consumer:
/// the caller must be authenticated (ADR 0016).
fn dsp_routes(
    state: Arc<AppState>,
    provider: Arc<negotiation::Provider>,
    transfers: Arc<transfer::TransferProvider>,
    consumer: &Arc<consumer::Consumer>,
    transfer_consumer: &Arc<consumer_transfer::TransferConsumer>,
    verifier: Arc<dyn auth::CallerVerifier>,
) -> Router {
    // The routes of messages that are small by specification (catalog
    // request, negotiation event, verification and termination, transfer
    // suspension, completion and termination) have a fixed size limit
    // (`small_message`, R-18); the others take the port's limit, which
    // the binary sets (`PORTITOR_MAX_REQUEST_BYTES`)
    Router::new()
        .route(
            &format!("{DSP_PATH}/catalog/request"),
            small_message(post(catalog::catalog_request)),
        )
        .route(
            &format!("{DSP_PATH}/catalog/datasets/{{id}}"),
            get(catalog::dataset),
        )
        .with_state(state)
        .merge(negotiation_routes(provider))
        .merge(transfer_routes(transfers))
        .merge(callback_routes(consumer))
        .merge(transfer_callback_routes(transfer_consumer))
        .route_layer(axum::middleware::from_fn_with_state(
            verifier,
            auth::require_caller,
        ))
}

/// The endpoints that start the DSP TCK's consumer tests (`tck` build
/// only). They are not DSP endpoints, so they need no DCP token.
#[cfg(feature = "tck")]
fn tck_routes(
    consumer: Arc<consumer::Consumer>,
    transfer_consumer: Arc<consumer_transfer::TransferConsumer>,
) -> Router {
    Router::new()
        .route("/tck/negotiations", post(tck::initiate))
        .with_state(consumer)
        .merge(
            Router::new()
                .route("/tck/transfers", post(tck::initiate_transfer))
                .with_state(transfer_consumer),
        )
}

#[cfg(not(feature = "tck"))]
fn tck_routes(_: Arc<consumer::Consumer>, _: Arc<consumer_transfer::TransferConsumer>) -> Router {
    Router::new()
}

fn callback_routes(consumer: &Arc<consumer::Consumer>) -> Router {
    let n = format!("{CALLBACK_PATH}/negotiations");
    let router = Router::new()
        .route(&format!("{n}/{{pid}}"), get(consumer::get))
        .route(&format!("{n}/{{pid}}/offers"), post(consumer::offer))
        .route(&format!("{n}/{{pid}}/agreement"), post(consumer::agreement))
        .route(
            &format!("{n}/{{pid}}/events"),
            small_message(post(consumer::event)),
        )
        .route(
            &format!("{n}/{{pid}}/termination"),
            small_message(post(consumer::terminate)),
        );
    router.with_state(Arc::clone(consumer))
}

fn transfer_callback_routes(consumer: &Arc<consumer_transfer::TransferConsumer>) -> Router {
    let t = format!("{CALLBACK_PATH}/transfers");
    let router = Router::new()
        .route(&format!("{t}/{{pid}}"), get(consumer_transfer::get))
        .route(
            &format!("{t}/{{pid}}/start"),
            post(consumer_transfer::start),
        )
        .route(
            &format!("{t}/{{pid}}/suspension"),
            small_message(post(consumer_transfer::suspension)),
        )
        .route(
            &format!("{t}/{{pid}}/completion"),
            small_message(post(consumer_transfer::completion)),
        )
        .route(
            &format!("{t}/{{pid}}/termination"),
            small_message(post(consumer_transfer::termination)),
        );
    router.with_state(Arc::clone(consumer))
}

fn negotiation_routes(provider: Arc<negotiation::Provider>) -> Router {
    let n = format!("{DSP_PATH}/negotiations");
    Router::new()
        .route(&format!("{n}/request"), post(negotiation::request_new))
        .route(&format!("{n}/{{pid}}"), get(negotiation::get))
        .route(
            &format!("{n}/{{pid}}/request"),
            post(negotiation::request_counter),
        )
        .route(
            &format!("{n}/{{pid}}/events"),
            small_message(post(negotiation::event)),
        )
        .route(
            &format!("{n}/{{pid}}/agreement/verification"),
            small_message(post(negotiation::verify)),
        )
        .route(
            &format!("{n}/{{pid}}/termination"),
            small_message(post(negotiation::terminate)),
        )
        .with_state(provider)
}

/// The harvester, after its start: the source and the checks from
/// `config` and `ports`, the copy loaded, and the first run done.
fn start_harvest(
    config: &Config,
    ports: &harvest::HarvestPorts,
    service_id: &str,
) -> Result<harvest::DatasetHarvester, StartError> {
    let source: Arc<dyn harvest::DatasetSource> = match (&ports.source, &config.datasets_file) {
        (Some(source), _) => Arc::clone(source),
        (None, Some(file)) => Arc::new(harvest::FileSource::new(file)),
        (None, None) => {
            tracing::info!("no datasets file (PORTITOR_DATASETS_FILE): the catalog is empty");
            Arc::new(harvest::EmptySource)
        }
    };
    let dsp: Arc<dyn harvest::DatasetCheck> =
        Arc::new(harvest::DspCheck::new(service_id, &config.credential_types));
    let check: Arc<dyn harvest::DatasetCheck> = match &ports.extra_check {
        Some(extra) => Arc::new(harvest::BothChecks::new(dsp, Arc::clone(extra))),
        None => dsp,
    };
    // `.0`: the `Arc` inside the `Shared` wrapper
    let harvester = harvest::DatasetHarvester::new(source, check, Arc::clone(&ports.store.0));
    harvester.start().map_err(|e| StartError(e.0))?;
    Ok(harvester)
}

fn transfer_routes(provider: Arc<transfer::TransferProvider>) -> Router {
    let t = format!("{DSP_PATH}/transfers");
    Router::new()
        .route(&format!("{t}/request"), post(transfer::request))
        .route(&format!("{t}/{{pid}}"), get(transfer::get))
        .route(&format!("{t}/{{pid}}/start"), post(transfer::start))
        .route(
            &format!("{t}/{{pid}}/suspension"),
            small_message(post(transfer::suspension)),
        )
        .route(
            &format!("{t}/{{pid}}/completion"),
            small_message(post(transfer::completion)),
        )
        .route(
            &format!("{t}/{{pid}}/termination"),
            small_message(post(transfer::termination)),
        )
        .with_state(provider)
}

async fn version(State(app): State<Arc<AppState>>) -> Json<VersionResponse> {
    Json(app.versions.clone())
}
