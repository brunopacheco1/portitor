// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The Portitor issuer component (ADR 0018): run once per dataspace by
//! its authority, it issues and revokes credentials with the Decentralized
//! Claims Protocol v1.0.1, section 6 (Credential Issuance Protocol).
//!
//! - its DID document (`did:web`) with an `IssuerService` entry,
//!   [`did_document`];
//! - issuer metadata, credential requests and their status (public port),
//!   [`requests`]; the decision and the signing, [`issue`];
//! - delivery of issued credentials to the holder's Storage API, through
//!   an outbox with retries, [`delivery`];
//! - one signed Bitstring Status List credential per profile, for
//!   revocation, [`status_lists`];
//! - a management API on its own port (API key): participants, offers,
//!   issued credentials, revocation, [`management`];
//! - its readiness checks (ADR 0023), [`health`];
//! - the schema and vocabulary bundle (ADR 0005): `portitor-issuer bundle
//!   build` signs one offline, [`bundle_build`]; the bundle key in the DID
//!   document and serving built bundles, [`bundles`].
//!
//! The public routes are in [`router`].

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use portitor_dcp::message::IssuerMetadata;
use portitor_dcp::{Jwk, SigningKey};
use portitor_runtime::did_document::read_retired_keys;
use portitor_runtime::directory::Directory;
use portitor_runtime::http::Sender;
use portitor_runtime::request_size::small_message;
use portitor_runtime::signer::openbao::bundle_key::OpenBaoBundleKey;
use portitor_runtime::signer::{FileSigner, KeySigner, PublicKeys, SignError};
use portitor_runtime::system::new_uuid;

pub mod bundle_build;
pub mod bundle_command;
mod bundle_folder;
pub mod bundle_pointer;
pub mod bundle_renew;
pub mod bundle_sign;
pub mod bundles;
pub mod config;
pub mod definitions;
pub mod delivery;
pub mod did_document;
pub mod health;
pub mod issue;
pub mod management;
pub mod requests;
pub mod status_lists;
pub mod store;

use config::Config;
use definitions::Definition;
use store::IssuerStore;

/// Allowed clock difference with other parties, in seconds. Less than a
/// minute: the DCP TCK v1.2.1 sends tokens issued, or valid from, 60
/// seconds in the future and expects them refused (issuer tests 6.4.7,
/// 6.8.7, 6.8.8).
pub const LEEWAY: u64 = 30;

/// How long the tokens this component signs are valid, in seconds.
pub const TOKEN_SECONDS: u64 = 300;

/// The issuer's state, shared by all requests and the outbox.
pub struct Issuer {
    /// The issuer's DID (`PORTITOR_PARTICIPANT_ID`).
    did: String,
    /// Signs credentials, status lists and tokens (ADR 0033): the PEM
    /// key with the retired public keys listed in the DID document
    /// (`PORTITOR_ISSUER_RETIRED_KEY_FILES`), or a key store. Its keys
    /// are read for each use: a key store may start signing with a new
    /// key version at any time.
    signer: Arc<dyn KeySigner>,
    /// The bundle key, listed in the DID document as `<did>#bundle-key`
    /// (ADR 0005), if set at start: its public key, or the transit key
    /// in `OpenBao` to read it from.
    bundle_key: Option<bundles::BundleKey>,
    /// The public key of the pointer to the newest bundle, listed in the
    /// DID document as `<did>#bundle-pointer-key` (ADR 0043), if set.
    bundle_pointer_key: Option<Jwk>,
    did_path: String,
    /// `PORTITOR_ISSUER_SERVICE_URL` as set, for the DID document.
    document_service_url: String,
    /// The issuer service's public base URL, without a trailing `/`.
    service_url: String,
    /// Its path on this server, `""` or for example `/issuer`.
    service_path: String,
    definitions: Vec<Definition>,
    /// `PORTITOR_ISSUER_MAX_ACTIVE_PER_HOLDER`.
    max_active_per_holder: u64,
    metadata: IssuerMetadata,
    store: Arc<dyn IssuerStore>,
    directory: Arc<dyn Directory>,
    sender: Arc<dyn Sender>,
    /// This process's id, made at start: it names the holder of a lease
    /// on a delivery (TD-57). Random: two containers, or a container
    /// started again, are other processes.
    process_id: String,
    /// Wakes the outbox when a delivery is added.
    outbox: tokio::sync::Notify,
    /// The folder of built bundles served at `/bundles/...`
    /// (`PORTITOR_ISSUER_BUNDLE_DIR`), if any.
    bundle_dir: Option<PathBuf>,
    /// The parsed manifests of the served bundle versions.
    bundle_manifests: bundles::ManifestCache,
}

impl std::fmt::Debug for Issuer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Issuer")
            .field("did", &self.did)
            .field("signer", &self.signer)
            .finish_non_exhaustive()
    }
}

/// The ports the issuer uses, chosen at start.
pub struct Ports {
    /// Where participants, requests, credentials and the outbox are kept.
    pub store: Arc<dyn IssuerStore>,
    /// Where holders' DID documents are read.
    pub directory: Arc<dyn Directory>,
    /// Sends deliveries and offers to holders' credential services.
    pub sender: Arc<dyn Sender>,
}

impl Ports {
    /// The issuer's ports on `store`, as the binary sets them: holders
    /// choose their DID documents and credential services, so the
    /// directory and the sender of deliveries and offers apply
    /// `internal_addresses` (R-17).
    ///
    /// # Errors
    /// An HTTP client cannot be built.
    pub fn for_partners(
        store: Arc<dyn IssuerStore>,
        allow_http: bool,
        did_cache_seconds: u64,
        internal_addresses: &portitor_runtime::internal_addresses::InternalAddresses,
    ) -> Result<Self, String> {
        let directory = portitor_runtime::directory::WebDirectory::for_partner_urls(
            allow_http,
            did_cache_seconds,
            internal_addresses,
        )?;
        let sender =
            portitor_runtime::http::HttpSender::for_partner_urls(allow_http, internal_addresses)?;
        Ok(Self {
            store,
            directory: Arc::new(directory),
            sender: Arc::new(sender),
        })
    }
}

impl Issuer {
    /// Builds the component from its settings, its PEM key and its
    /// credential definitions, reads the retired public keys, and signs
    /// the status lists that the store does not have yet, has signed by
    /// another key, or has built from fewer revocations than it holds
    /// (with `key`: a retired key never signs).
    ///
    /// # Errors
    /// The DID or the issuer service URL is invalid, a retired key file is
    /// refused ([`portitor_runtime::did_document::read_retired_keys`]), or
    /// the store or signing fails.
    pub fn new(
        config: &Config,
        key: SigningKey,
        definitions: Vec<Definition>,
        ports: Ports,
    ) -> Result<Self, String> {
        let retired_keys = read_retired_keys(
            "PORTITOR_ISSUER_RETIRED_KEY_FILES",
            &config.retired_key_files,
            &key.public_jwk(),
        )?;
        let signer = Arc::new(FileSigner::new(&config.participant_id, key, retired_keys));
        // `Arc::clone(&signer) as _`: the same signer, seen through the
        // port; `signer` itself still signs without waiting, below
        let issuer = Self::build(config, Arc::clone(&signer) as _, definitions, ports)?;
        status_lists::sign_at_start(&issuer, &signer)?;
        Ok(issuer)
    }

    /// Builds the component with `signer`, any adapter of the signer port
    /// (a PEM file, or a key store, ADR 0033), and brings the status
    /// lists up to date as [`Issuer::new`] does. A key store that does not
    /// answer yet does not stop the start (ADR 0033, "Failures"): it is
    /// logged, the readiness check `status-lists` fails, and the periodic
    /// refresh signs the lists once the store answers.
    ///
    /// # Errors
    /// `signer` signs for another DID than `PORTITOR_PARTICIPANT_ID`; or
    /// as [`Issuer::new`], or signing fails for another reason than a key
    /// store that does not answer.
    pub async fn with_signer(
        config: &Config,
        signer: Arc<dyn KeySigner>,
        definitions: Vec<Definition>,
        ports: Ports,
    ) -> Result<Self, String> {
        if signer.did() != config.participant_id {
            return Err(format!(
                "the signer signs for {}, not for PORTITOR_PARTICIPANT_ID",
                signer.did()
            ));
        }
        let issuer = Self::build(config, signer, definitions, ports)?;
        match status_lists::bring_all_up_to_date(&issuer).await {
            Ok(()) => {}
            Err(status_lists::ListError::Sign(SignError::Unavailable(reason))) => {
                tracing::warn!(
                    %reason,
                    "status lists not signed at start; the key store does not answer yet, tried again every minute"
                );
            }
            Err(error) => return Err(format!("status lists: {error}")),
        }
        Ok(issuer)
    }

    /// Builds the component; signs nothing.
    ///
    /// # Errors
    /// The DID or the issuer service URL is invalid.
    fn build(
        config: &Config,
        signer: Arc<dyn KeySigner>,
        definitions: Vec<Definition>,
        ports: Ports,
    ) -> Result<Self, String> {
        let did = config.participant_id.clone();
        let did_path = did_document::path(&did)?;
        let service_path = config::base_path(&config.issuer_service_url)
            .ok_or("PORTITOR_ISSUER_SERVICE_URL is not an http(s) URL")?;
        let metadata = definitions::metadata(&did, &definitions);
        Ok(Self {
            did,
            signer,
            bundle_key: None,
            bundle_pointer_key: None,
            did_path,
            document_service_url: config.issuer_service_url.clone(),
            service_url: config.issuer_service_url.trim_end_matches('/').to_owned(),
            service_path,
            definitions,
            max_active_per_holder: config.max_active_per_holder,
            metadata,
            store: ports.store,
            directory: ports.directory,
            sender: ports.sender,
            process_id: new_uuid(),
            outbox: tokio::sync::Notify::new(),
            bundle_dir: config.bundle_dir.clone(),
            bundle_manifests: bundles::ManifestCache::default(),
        })
    }

    /// The issuer's DID.
    #[must_use]
    pub fn did(&self) -> &str {
        &self.did
    }

    /// The id, in its DID document, of the key that signs now.
    ///
    /// # Errors
    /// The key store does not answer.
    pub async fn signing_kid(&self) -> Result<String, SignError> {
        portitor_runtime::signer::signing_kid(self.signer.as_ref()).await
    }

    /// The public keys its DID document lists, and the one that signs
    /// now (the bundle key is not one of them).
    ///
    /// # Errors
    /// The key store does not answer.
    pub async fn keys(&self) -> Result<PublicKeys, SignError> {
        self.signer.keys().await
    }

    /// Lists the public bundle key in the DID document, as its own
    /// verification method `<did>#bundle-key` under `assertionMethod`
    /// (ADR 0005). Called at start when `PORTITOR_ISSUER_BUNDLE_KEY_FILE`
    /// is set.
    pub fn add_bundle_key(&mut self, public_key: &Jwk) {
        self.bundle_key = Some(bundles::BundleKey::Listed(public_key.clone()));
    }

    /// Lists the bundle key of the transit key `key` in `OpenBao`, read
    /// each time the DID document is built (ADR 0033, "The bundle key").
    /// Called at start when `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY` is set.
    pub fn add_openbao_bundle_key(&mut self, key: Arc<OpenBaoBundleKey>) {
        self.bundle_key = Some(bundles::BundleKey::OpenBao(key));
    }

    /// Lists the pointer key in the DID document, as its own verification
    /// method `<did>#bundle-pointer-key` with no relationship (ADR 0043,
    /// decision 2). Called at start when
    /// `PORTITOR_ISSUER_BUNDLE_POINTER_KEY_FILE` is set.
    pub fn add_bundle_pointer_key(&mut self, public_key: Jwk) {
        self.bundle_pointer_key = Some(public_key);
    }

    /// Signs `unsigned` with the key that signs now; a key store may
    /// take a while. Never called inside a store transaction.
    ///
    /// # Errors
    /// Signing fails, or the key store does not answer.
    async fn sign(&self, unsigned: &portitor_dcp::Unsigned) -> Result<String, SignError> {
        self.signer.sign(unsigned).await
    }
}

/// The public HTTP routes: the DID document, under the path of
/// `PORTITOR_ISSUER_SERVICE_URL` the DCP issuer service and the status
/// lists, and, with `PORTITOR_ISSUER_BUNDLE_DIR`, the built bundles at
/// `/bundles/{version}/{path}`, `/bundles/latest.json` and
/// `/bundles/latest.jws`.
///
/// A credential request (DCP v1.0.1, section 6.4) names only the holder's
/// request id and credential ids, so its route has the fixed size limit
/// of small messages ([`small_message`], R-18). The other public routes
/// take no body.
pub fn router(issuer: Arc<Issuer>) -> Router {
    let service = issuer.service_path.clone();
    let mut router = Router::new();
    // with PORTITOR_ISSUER_BUNDLE_DIR only (ADR 0005)
    if issuer.bundle_dir.is_some() {
        router = router
            .route(bundles::ROUTE, get(bundles::serve))
            .route(bundles::LATEST_ROUTE, get(bundles::serve_latest))
            .route(bundle_pointer::ROUTE, get(bundle_pointer::serve));
    }
    router
        .route(&issuer.did_path, get(did_document::serve))
        .route(&format!("{service}/metadata"), get(requests::metadata))
        .route(
            &format!("{service}/credentials"),
            small_message(post(requests::create)),
        )
        .route(
            &format!("{service}/requests/{{issuer_pid}}"),
            get(requests::status),
        )
        .route(
            &format!("{service}/status-lists/{{name}}"),
            get(status_lists::serve),
        )
        .route("/health", get(|| async { "ok" }))
        .with_state(issuer)
}
