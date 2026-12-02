// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Portitor connector. This crate holds adapters only (ADR 0004): the
//! protocol rules live in the domain crates (`portitor-dsp`,
//! `portitor-dcp`, `portitor-dps`). Where to look:
//!
//! - `lib.rs` (this file): [`build`], which puts the HTTP routes
//!   together, and the [`Negotiator`]. The settings ([`Config`]) are in
//!   `config.rs`, the catalog routes in `catalog.rs`.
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
use portitor_dsp::negotiation::provider::Failure;
use portitor_dsp::transfer::consumer::{ConsumerTransfer, ConsumerTransferDecision};
use portitor_dsp::transfer::provider::Failure as TransferFailure;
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
/// steps left over ([`Negotiator::schedule_transfer_sweep`], TD-48). A
/// third of a lease (`portitor_dsp::transfer::provider::LEASE_SECONDS`,
/// 30 seconds), so such a step runs at most 40 seconds after its process
/// stopped. The sweep reads one partial index, almost always empty. Not a
/// setting: settings are frozen (`docs/STABILITY.md`).
pub const TRANSFER_SWEEP_EVERY: Duration = Duration::from_secs(10);

/// How often each process looks for work that nobody leases
/// ([`Negotiator::schedule_outbox`]; ADR 0029, TD-53 and TD-54): pending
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

/// Starts and follows contract negotiations and transfers as consumer (the
/// management API's handle), and resends messages saved before a restart. Must be used inside the Tokio runtime: the messages
/// are sent in the background.
#[derive(Clone)]
pub struct Negotiator {
    consumer: Arc<consumer::Consumer>,
    provider: Arc<negotiation::Provider>,
    transfers: Arc<transfer::TransferProvider>,
    transfer_consumer: Arc<consumer_transfer::TransferConsumer>,
    harvester: Arc<harvest::DatasetHarvester>,
    catalog_reader: Arc<catalog_reader::CatalogReader>,
    receiving: Router,
    /// The leases of this process (ADR 0029, decision 6).
    leases: portitor_runtime::leases::Leases,
}

impl std::fmt::Debug for Negotiator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Negotiator")
    }
}

impl Negotiator {
    /// Starts a negotiation for `offer` (its `target` names the dataset)
    /// with the provider whose DSP endpoint is `provider_address`, for
    /// example `https://provider.example/dsp/2025-1`. Returns the new
    /// negotiation in state `REQUESTED`; the request is sent in the
    /// background.
    ///
    /// # Errors
    ///
    /// The address is not an allowed URL, the offer has no target or no
    /// rules, or the store failed.
    pub fn start(
        &self,
        provider_address: &str,
        provider_id: &str,
        offer: portitor_dsp::Offer,
    ) -> Result<portitor_dsp::negotiation::consumer::ConsumerNegotiation, Box<Failure>> {
        self.consumer.start(provider_address, provider_id, offer)
    }

    /// The negotiation with this consumer pid.
    ///
    /// # Errors
    ///
    /// Unknown negotiation, or the store failed.
    pub fn get(
        &self,
        consumer_pid: &str,
    ) -> Result<portitor_dsp::negotiation::consumer::ConsumerNegotiation, Box<Failure>> {
        self.consumer.negotiation(consumer_pid)
    }

    /// Up to `limit` negotiations (at most 100) after the consumer pid
    /// `after`, in consumer pid order.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn list(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<portitor_dsp::negotiation::consumer::ConsumerNegotiation>, Box<Failure>> {
        self.consumer.list(after, limit)
    }

    /// Requests a transfer as consumer under `agreement_id`, an agreement
    /// of one of our finalized negotiations, in `format` (for example
    /// `HttpData-PULL`), from the provider that granted it. Returns the new
    /// transfer in state `REQUESTED`; the request is sent in the
    /// background.
    ///
    /// # Errors
    ///
    /// We hold no such agreement, the format is empty, or the store failed.
    pub fn request_transfer(
        &self,
        agreement_id: &str,
        format: &str,
    ) -> Result<ConsumerTransfer, Box<TransferFailure>> {
        self.transfer_consumer.request(agreement_id, format)
    }

    /// The routes that receive push transfers (`/push/{consumerPid}`,
    /// ADR 0027), when the connector has object storage and a push
    /// bucket. They are not in [`build`]'s router: the binary serves them
    /// outside the public port's body size and time limits. [`router`]
    /// has them.
    pub fn receiving_routes(&self) -> Router {
        self.receiving.clone()
    }

    /// The object the data of push transfer `consumer_pid` went into, once
    /// some arrived (ADR 0027).
    #[must_use]
    pub fn object_key(&self, consumer_pid: &str) -> Option<String> {
        self.transfer_consumer.object_key(consumer_pid)
    }

    /// The transfer, as consumer, with this consumer pid.
    ///
    /// # Errors
    ///
    /// Unknown transfer, or the store failed.
    pub fn transfer(&self, consumer_pid: &str) -> Result<ConsumerTransfer, Box<TransferFailure>> {
        self.transfer_consumer.transfer(consumer_pid)
    }

    /// Up to `limit` transfers as consumer (at most 100) after the
    /// consumer pid `after`, in consumer pid order.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn transfers(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ConsumerTransfer>, Box<TransferFailure>> {
        self.transfer_consumer.list(after, limit)
    }

    /// Takes our own step on a transfer as consumer: suspend, start again,
    /// complete or terminate. The message is sent in the background.
    ///
    /// # Errors
    ///
    /// Unknown transfer, a step its state does not allow, a message still
    /// on its way, or the store failed.
    pub fn act_on_transfer(
        &self,
        consumer_pid: &str,
        decision: ConsumerTransferDecision,
    ) -> Result<ConsumerTransfer, Box<TransferFailure>> {
        self.transfer_consumer.act(consumer_pid, decision)
    }

    /// The transfer `provider_pid` that this connector runs as provider
    /// (ADR 0027, section 7.1).
    ///
    /// # Errors
    ///
    /// Unknown transfer, or the store failed.
    pub fn provided_transfer(
        &self,
        provider_pid: &str,
    ) -> Result<portitor_dsp::transfer::provider::Transfer, Box<TransferFailure>> {
        self.transfers.transfer(provider_pid)
    }

    /// Up to `limit` transfers this connector runs as provider, after
    /// `after`, in provider pid order.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn provided_transfers(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<portitor_dsp::transfer::provider::Transfer>, Box<TransferFailure>> {
        self.transfers.list(after, limit)
    }

    /// Ends transfer `provider_pid` as provider: its data flow is
    /// terminated at once, which cuts the downloads that run, and the DSP
    /// termination is sent in the background (ADR 0027, section 7.1).
    ///
    /// # Errors
    ///
    /// Unknown or ended transfer, data plane or store failure.
    pub fn terminate_provided_transfer(
        &self,
        provider_pid: &str,
    ) -> Result<portitor_dsp::transfer::provider::Transfer, Box<TransferFailure>> {
        self.transfers
            .terminate_own(provider_pid, "terminated by the provider")
    }

    /// Suspends, starts again or completes transfer `provider_pid` as
    /// provider (TD-11): its data flow changes at once, and the DSP
    /// message is sent in the background.
    ///
    /// # Errors
    ///
    /// Unknown transfer, a step its state does not allow, a message still
    /// on its way, another call changing it, data plane or store failure.
    pub fn act_on_provided_transfer(
        &self,
        provider_pid: &str,
        step: portitor_dsp::transfer::provider::OwnStep,
    ) -> Result<portitor_dsp::transfer::provider::Transfer, Box<TransferFailure>> {
        self.transfers.act_own(provider_pid, step)
    }

    /// Runs a dataset harvest every `every`, in the background, the first
    /// one `every` after now (the start run is done by [`build`]). A zero
    /// `every` means no schedule (`None`). Processes that share the
    /// database run one harvest per interval between them (TD-56). Must
    /// be called inside the Tokio runtime.
    #[must_use]
    pub fn schedule_harvest(&self, every: Duration) -> Option<tokio::task::JoinHandle<()>> {
        self.harvester.schedule(every, &self.leases)
    }

    /// Starts the sweep of the transfers as provider, every `every` in the
    /// background: it runs the data plane steps that a process (this one
    /// or another one sharing the database) left recorded once their
    /// lease has ended, and sends the messages that waited for them
    /// (TD-48). The binary uses [`TRANSFER_SWEEP_EVERY`]. Must be called
    /// inside the Tokio runtime; aborting the handle stops it.
    #[must_use]
    pub fn schedule_transfer_sweep(&self, every: Duration) -> tokio::task::JoinHandle<()> {
        self.transfers.schedule_sweep(every)
    }

    /// The dataset harvester, told by the bundle harvester about its runs
    /// and new rules.
    #[must_use]
    pub fn bundle_listener(&self) -> Arc<dyn bundle_harvest::BundleListener> {
        Arc::clone(&self.harvester) as _
    }

    /// Whether the start harvest ran ([`build`] runs it): readiness, ADR
    /// 0023.
    #[must_use]
    pub fn harvest_started(&self) -> bool {
        self.harvester.started()
    }

    /// How many datasets are in the catalog now.
    ///
    /// # Errors
    ///
    /// The stored datasets cannot be read.
    pub fn catalog_size(&self) -> Result<usize, harvest::StoreError> {
        self.harvester.catalog().active_count()
    }

    /// Reads the catalog of the provider `provider_id` (a `did:web` DID)
    /// at its DSP endpoint `provider_address`, with a token of ours that
    /// also grants `additional_scopes` (see [`catalog_reader`]). One try;
    /// the caller waits for the provider's answer.
    ///
    /// # Errors
    ///
    /// The address or the id is refused, no token could be had, or the
    /// provider gave no usable answer.
    pub async fn read_catalog(
        &self,
        provider_address: &str,
        provider_id: &str,
        additional_scopes: &[String],
    ) -> Result<catalog_reader::ProviderAnswer, catalog_reader::ReadFailure> {
        let reader = &self.catalog_reader;
        reader
            .catalog(provider_address, provider_id, additional_scopes)
            .await
    }

    /// Reads the dataset `dataset_id` from the provider `provider_id` at
    /// its DSP endpoint `provider_address`, as [`Negotiator::read_catalog`]
    /// reads the catalog: with a token of ours that also grants
    /// `additional_scopes`.
    ///
    /// # Errors
    ///
    /// As [`Negotiator::read_catalog`].
    pub async fn read_dataset(
        &self,
        provider_address: &str,
        provider_id: &str,
        dataset_id: &str,
        additional_scopes: &[String],
    ) -> Result<catalog_reader::ProviderAnswer, catalog_reader::ReadFailure> {
        let reader = &self.catalog_reader;
        reader
            .dataset(provider_address, provider_id, dataset_id, additional_scopes)
            .await
    }

    /// Up to `limit` harvest jobs older than job `before` (all when
    /// `None`), newest first.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn harvest_jobs(
        &self,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<harvest::HarvestJob>, harvest::StoreError> {
        self.harvester.store().jobs(before, limit)
    }

    /// One harvest job with its entry errors.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn harvest_job(
        &self,
        id: u64,
    ) -> Result<Option<harvest::JobWithErrors>, harvest::StoreError> {
        self.harvester.store().job(id)
    }

    /// One round of the loop of [`Negotiator::schedule_outbox`], now:
    /// sends in the background every message that was saved but not
    /// acknowledged and that no process leases (negotiations and
    /// transfers, as provider and as consumer), and starts the pushes
    /// that should run and that no process sends. The binary calls it
    /// once at start, before the loop. Returns how many messages it took
    /// up.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn resume(&self) -> Result<usize, Box<Failure>> {
        self.outboxes().take_up()
    }

    /// Runs [`Negotiator::resume`] every `every` (the binary:
    /// [`OUTBOX_LOOP_EVERY`]) in the background, the first round `every`
    /// after now, until the process stops (ADR 0029, TD-53 and TD-54).
    /// So the messages and pushes of a process that stopped are taken
    /// over once their leases have ended, without waiting for a restart.
    /// A round that fails is logged; the next one tries again. Must be
    /// called inside the Tokio runtime; aborting the handle stops it.
    #[must_use]
    pub fn schedule_outbox(&self, every: Duration) -> tokio::task::JoinHandle<()> {
        let outboxes = self.outboxes();
        // one round; `spawn_every` runs it on the timer, supervised
        let round = move || {
            let outboxes = outboxes.clone();
            async move {
                match outboxes.take_up() {
                    Ok(0) => {}
                    Ok(count) => tracing::info!(count, "pending messages taken up"),
                    Err(failure) => {
                        tracing::error!(?failure, "cannot read pending messages");
                    }
                }
                outboxes.leases.forget_old();
            }
        };
        portitor_runtime::panics::spawn_every("outbox_loop", every, round)
    }

    /// The four senders of DSP messages, for the loop.
    fn outboxes(&self) -> Outboxes {
        Outboxes {
            provider: Arc::clone(&self.provider),
            consumer: Arc::clone(&self.consumer),
            transfers: Arc::clone(&self.transfers),
            transfer_consumer: Arc::clone(&self.transfer_consumer),
            leases: self.leases.clone(),
        }
    }
}

/// The four senders of DSP messages (negotiations and transfers, as
/// provider and as consumer), as the loop of
/// [`Negotiator::schedule_outbox`] holds them.
#[derive(Clone)]
struct Outboxes {
    provider: Arc<negotiation::Provider>,
    consumer: Arc<consumer::Consumer>,
    transfers: Arc<transfer::TransferProvider>,
    transfer_consumer: Arc<consumer_transfer::TransferConsumer>,
    leases: portitor_runtime::leases::Leases,
}

impl Outboxes {
    /// One round of the loop ([`Negotiator::resume`]).
    fn take_up(&self) -> Result<usize, Box<Failure>> {
        // reported like a negotiation store failure: all are the same
        // database
        let as_store_failure = |f: Box<TransferFailure>| {
            Box::new(Failure::Store(
                portitor_dsp::negotiation::provider::StoreError(format!("{f:?}")),
            ))
        };
        let transfers = self.transfers.resume().map_err(as_store_failure)?;
        let consumer_transfers = self.transfer_consumer.resume().map_err(as_store_failure)?;
        Ok(self.provider.resume()? + self.consumer.resume()? + transfers + consumer_transfers)
    }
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
    build(config, ports).map(|(router, negotiator)| router.merge(negotiator.receiving_routes()))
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

/// Like [`router`], and also returns the handle that starts negotiations
/// and transfers as consumer. Runs the first dataset harvest before it
/// returns, so the catalog is ready when the router serves; a source or a
/// dataset that fails does not stop it (ADR 0020).
///
/// That first run is blocking work (it reads the source, checks every
/// entry, writes the database) done on the calling thread, also when called
/// from async code. That is acceptable once at start, before anything is
/// served; the scheduled runs use `spawn_blocking`.
///
/// # Errors
///
/// The stored datasets cannot be read.
pub fn build(config: &Config, ports: Ports) -> Result<(Router, Negotiator), StartError> {
    let endpoint_url = format!("{}{DSP_PATH}", config.public_url.trim_end_matches('/'));
    let service_id = endpoint_url.clone();
    let mut ports = ports;
    ports.credential_types = config.credential_types.clone();
    let harvester = Arc::new(start_harvest(config, &ports.harvest, &service_id)?);
    // read from the database on each request (ADR 0029, D4)
    let datasets = harvester.catalog();
    let callback_address = format!("{}{CALLBACK_PATH}", config.public_url.trim_end_matches('/'));
    let consumer = Arc::new(consumer::Consumer::new(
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
    let transfers = transfer::TransferProvider::new_shared(
        &ports,
        datasets.clone(),
        config.allow_http,
        data_plane.clone(),
    );
    if let Some(gate) = gate {
        // the data plane ends a transfer whose consumer is no longer a
        // member as the provider's own termination (ADR 0027)
        let ender = transfer::EndsThroughProvider(Arc::downgrade(&transfers));
        gate.ends_transfers_with(Arc::new(ender));
    }
    let leases = ports.leases.clone();
    let provider = Arc::new(negotiation::Provider::new(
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
    let negotiator = Negotiator {
        consumer: Arc::clone(&consumer),
        provider: Arc::clone(&provider),
        transfers: Arc::clone(&transfers),
        transfer_consumer: Arc::clone(&transfer_consumer),
        harvester,
        catalog_reader,
        receiving,
        leases,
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
    // every DSP endpoint: the caller must be authenticated (ADR 0016).
    // The routes of messages that are small by specification (catalog
    // request, negotiation event, verification and termination, transfer
    // suspension, completion and termination) have a fixed size limit
    // (`small_message`, R-18); the others take the port's limit, which
    // the binary sets (`PORTITOR_MAX_REQUEST_BYTES`)
    let dsp = Router::new()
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
        .merge(callback_routes(&consumer))
        .merge(transfer_callback_routes(&transfer_consumer))
        .route_layer(axum::middleware::from_fn_with_state(
            verifier,
            auth::require_caller,
        ));
    let router = open
        .merge(dsp)
        .merge(tck_routes(consumer, transfer_consumer));
    Ok((router, negotiator))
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
