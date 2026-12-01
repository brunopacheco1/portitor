// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The Portitor identity component (ADR 0015): it holds a participant's
//! key and credentials, and answers for it in the Decentralized Claims
//! Protocol v1.0.1.
//!
//! - its DID document (`did:web`), [`did_document`];
//! - a Secure Token Service (STS) that signs self-issued tokens for the
//!   participant's own connector, [`sts`];
//! - the credential service: the presentation API (scopes only),
//!   [`presentation`]; the Storage API and credential offers, [`storage`];
//! - asking an issuer for credentials (holder side of DCP issuance),
//!   [`issuance`];
//! - a management API (API key, as the connector's), [`management`];
//! - its readiness checks (ADR 0023), [`health`];
//! - the scheduled check of its credentials' status lists (TD-20),
//!   [`status_check`];
//! - the X.509 chain of its key, [`certificate`], and Gaia-X onboarding,
//!   [`gaiax`] (ADR 0021).
//!
//! The public routes are in [`router`]; the management API has its own
//! router and port.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use portitor_dcp::trust::IssuerTypes;
use portitor_dcp::{Jwk, SigningKey};
use portitor_runtime::api_key::ApiKey;
use portitor_runtime::did_document::{key_id, read_retired_keys};
use portitor_runtime::directory::Directory;
use portitor_runtime::request_size::small_message;
use portitor_runtime::signer::{FileSigner, KeySigner, PublicKeys, SignError};

mod caller;
pub mod certificate;
pub mod config;
pub mod did_document;
pub mod gaiax;
pub mod health;
pub mod issuance;
pub mod management;
pub mod presentation;
pub mod status_check;
pub mod storage;
pub mod store;
pub mod sts;

use certificate::CertificateChain;
use config::Config;
use gaiax::{GaiaxCompliance, Onboarding};
use issuance::IssuerClient;
use portitor_runtime::status_lists::StatusListSource;
use status_check::StatusCheck;
use store::IdentityStore;

/// Allowed clock difference with other parties, in seconds.
pub const LEEWAY: u64 = 60;

/// How long the tokens and presentations this component signs are valid,
/// in seconds.
pub const TOKEN_SECONDS: u64 = 300;

/// The identity component's state, shared by all requests.
pub struct Identity {
    /// Our own DID (`PORTITOR_PARTICIPANT_ID`).
    participant_id: String,
    /// The participant's key: it signs, and names the public keys of the
    /// DID document (ADR 0033).
    signer: Arc<dyn KeySigner>,
    did_path: String,
    /// The credential service's public URL, for the DID document.
    credential_service_url: String,
    service_path: String,
    trusted_issuers: Vec<String>,
    /// The types some trusted issuers are limited to
    /// (`PORTITOR_TRUSTED_ISSUER_TYPES`, R-48).
    issuer_types: IssuerTypes,
    type_aliases: Vec<String>,
    sts_client_id: String,
    sts_client_secret: ApiKey,
    store: Arc<dyn IdentityStore>,
    directory: Arc<dyn Directory>,
    /// DID documents the operator chose ([`Ports::operator_directory`]).
    operator_directory: Arc<dyn Directory>,
    issuers: Arc<dyn IssuerClient>,
    /// Where the participant's public documents are: its `did:web` URL
    /// without `did.json` ([`gaiax::public_base`]).
    public_base: String,
    /// The path of `public_base`, where the routes for those documents
    /// are: empty for a DID without a path.
    public_path: String,
    /// The X.509 chain of the key, if configured (ADR 0021).
    certificate: Option<Arc<CertificateChain>>,
    /// Gaia-X onboarding, if configured (ADR 0021).
    gaiax: Option<Onboarding>,
    /// The credential status check, unless off (TD-20).
    status_check: Option<StatusCheck>,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("participant_id", &self.participant_id)
            .field("signer", &self.signer)
            .finish_non_exhaustive()
    }
}

/// The ports the identity component uses, chosen at start.
pub struct Ports {
    /// Where credentials, requests and offers are kept.
    pub store: Arc<dyn IdentityStore>,
    /// Where other parties' DID documents and metadata are read: with
    /// the block on internal addresses (R-17).
    pub directory: Arc<dyn Directory>,
    /// Where DID documents the operator chose are read (the Gaia-X
    /// compliance service, `PORTITOR_GAIAX_COMPLIANCE_DID`): never with
    /// the block on internal addresses, as for any URL the operator
    /// chooses.
    pub operator_directory: Arc<dyn Directory>,
    /// Where the participant asks issuers for credentials.
    pub issuers: Arc<dyn IssuerClient>,
    /// The Gaia-X compliance service; needed when
    /// `PORTITOR_GAIAX_COMPLIANCE_URL` is set, unused otherwise.
    pub compliance: Option<Arc<dyn GaiaxCompliance>>,
    /// Where the status lists of held credentials are fetched (TD-20):
    /// the partner HTTP sender, as for DID documents.
    pub status_lists: Arc<dyn StatusListSource>,
}

impl Ports {
    /// The identity's ports on `store`, as the binary sets them: other
    /// parties choose their DID documents and the addresses in them, so
    /// the directory (DID documents, issuers' metadata), the client of
    /// the issuers and the status lists (the same sender as the DID
    /// documents, TD-20) apply `internal_addresses` (R-17). `compliance`,
    /// the operator's choice, is passed as built, and the directory of
    /// DID documents the operator chose has no block.
    ///
    /// # Errors
    /// An HTTP client cannot be built.
    pub fn for_partners(
        store: Arc<dyn IdentityStore>,
        compliance: Option<Arc<dyn GaiaxCompliance>>,
        allow_http: bool,
        did_cache_seconds: u64,
        internal_addresses: &portitor_runtime::internal_addresses::InternalAddresses,
    ) -> Result<Self, String> {
        let directory = Arc::new(portitor_runtime::directory::WebDirectory::for_partner_urls(
            allow_http,
            did_cache_seconds,
            internal_addresses,
        )?);
        let issuers = issuance::HttpIssuerClient::for_partner_urls(allow_http, internal_addresses)?;
        // the Gaia-X compliance service's DID is the operator's choice:
        // read without the block
        let operator_directory = Arc::new(
            portitor_runtime::directory::WebDirectory::for_operator_urls(
                allow_http,
                did_cache_seconds,
            )?,
        );
        Ok(Self {
            store,
            directory: Arc::clone(&directory) as _,
            operator_directory,
            issuers: Arc::new(issuers),
            compliance,
            status_lists: directory,
        })
    }
}

impl Identity {
    /// Builds the component from its settings, its key (read from a PEM
    /// file) and the STS client secret. Reads the retired public keys
    /// (`PORTITOR_IDENTITY_RETIRED_KEY_FILES`), and the certificate chain
    /// and the Gaia-X participant file, if configured.
    ///
    /// # Errors
    /// A retired key file is refused
    /// ([`portitor_runtime::did_document::read_retired_keys`]), or
    /// [`Identity::with_signer`] fails.
    pub fn new(
        config: &Config,
        key: SigningKey,
        sts_client_secret: ApiKey,
        ports: Ports,
    ) -> Result<Self, String> {
        let signing = key.public_jwk();
        let retired_keys = read_retired_keys(
            "PORTITOR_IDENTITY_RETIRED_KEY_FILES",
            &config.retired_key_files,
            &signing,
        )?;
        let signer = FileSigner::new(&config.participant_id, key, retired_keys);
        // the chain (`x5u` in the DID document) is for the signing key
        // only: a certificate names one key, and only that key signs new
        // Gaia-X credentials (ADR 0021)
        let certificate = match &config.certificate_chain_file {
            Some(file) => {
                let chain = CertificateChain::load(file, &signing)
                    .map_err(|e| format!("{CHAIN_FILE_SETTING}: {e}"))?;
                Some(Arc::new(chain))
            }
            None => None,
        };
        Self::build(
            config,
            Arc::new(signer),
            certificate,
            sts_client_secret,
            ports,
        )
    }

    /// Builds the component with `signer`, a key store such as `OpenBao`
    /// (ADR 0033), or any other adapter of the signer port. A key store
    /// keeps several versions of the key, and the certificate chain, if
    /// configured, is for one of them: the identity starts whichever
    /// version it is for, and logs it when the chain is for none of the
    /// versions listed now (a Gaia-X run is refused while the version that
    /// signs has no chain, [`gaiax`]). A key store that does not answer
    /// is logged too; the identity starts, and its readiness check fails
    /// until the store answers.
    ///
    /// # Errors
    /// The key store refuses the key ([`SignError::Failed`]); or as
    /// [`Identity::new`], except for the chain's key.
    pub async fn with_signer(
        config: &Config,
        signer: Arc<dyn KeySigner>,
        sts_client_secret: ApiKey,
        ports: Ports,
    ) -> Result<Self, String> {
        let keys = match signer.keys().await {
            Ok(keys) => Some(keys),
            Err(SignError::Unavailable(reason)) => {
                tracing::warn!(%reason, "the key store does not answer at start");
                None
            }
            Err(error) => return Err(error.to_string()),
        };
        let certificate = match &config.certificate_chain_file {
            Some(file) => {
                let chain = CertificateChain::load_for_its_key(file)
                    .map_err(|e| format!("{CHAIN_FILE_SETTING}: {e}"))?;
                log_chain_version(&config.participant_id, chain.key(), keys.as_ref());
                Some(Arc::new(chain))
            }
            None => None,
        };
        Self::build(config, signer, certificate, sts_client_secret, ports)
    }

    /// Builds the component with its signer and its certificate chain
    /// (already checked).
    ///
    /// # Errors
    /// The participant DID or the credential service URL is invalid;
    /// Gaia-X is on without a compliance adapter, or its participant file
    /// is invalid.
    fn build(
        config: &Config,
        signer: Arc<dyn KeySigner>,
        certificate: Option<Arc<CertificateChain>>,
        sts_client_secret: ApiKey,
        ports: Ports,
    ) -> Result<Self, String> {
        let did_path = did_document::path(&config.participant_id)?;
        let public_base = gaiax::public_base(&config.participant_id)?;
        let public_path = gaiax::public_path(&config.participant_id)?;
        let gaiax = match (&config.gaiax, ports.compliance) {
            (None, _) => None,
            (Some(_), None) => return Err("Gaia-X is on, but no compliance service".to_owned()),
            (Some(settings), Some(compliance)) => Some(
                Onboarding::new(
                    compliance,
                    &settings.compliance_did,
                    &settings.participant_file,
                    // the same store, seen as the lease port
                    Arc::clone(&ports.store) as Arc<dyn portitor_runtime::leases::LeaseStore>,
                )
                .map_err(|e| format!("PORTITOR_GAIAX_PARTICIPANT_FILE: {e}"))?,
            ),
        };
        let status_check = StatusCheck::new(
            config.credential_status_check_seconds,
            ports.status_lists,
            // the same store, seen as the lease port
            Arc::clone(&ports.store) as Arc<dyn portitor_runtime::leases::LeaseStore>,
        );
        let service_path = config::base_path(&config.credential_service_url)
            .ok_or("PORTITOR_CREDENTIAL_SERVICE_URL is not an http(s) URL")?;
        Ok(Self {
            participant_id: config.participant_id.clone(),
            signer,
            did_path,
            credential_service_url: config.credential_service_url.clone(),
            service_path,
            trusted_issuers: config.trusted_issuers.clone(),
            issuer_types: config.issuer_types.clone(),
            type_aliases: config.scope_type_aliases.clone(),
            sts_client_id: config.sts_client_id.clone(),
            sts_client_secret,
            store: ports.store,
            directory: ports.directory,
            operator_directory: ports.operator_directory,
            issuers: ports.issuers,
            public_base,
            public_path,
            certificate,
            gaiax,
            status_check,
        })
    }

    /// The certificate chain of the key, if configured.
    #[must_use]
    pub fn certificate_chain(&self) -> Option<Arc<CertificateChain>> {
        self.certificate.clone()
    }

    /// The store of credentials, requests, offers and Gaia-X runs.
    #[must_use]
    pub fn store(&self) -> Arc<dyn IdentityStore> {
        Arc::clone(&self.store)
    }

    /// Whether Gaia-X onboarding is on.
    #[must_use]
    pub fn gaiax_on(&self) -> bool {
        self.gaiax.is_some()
    }

    /// The participant's DID.
    #[must_use]
    pub fn participant_id(&self) -> &str {
        &self.participant_id
    }

    /// The participant's key: it signs, and names the keys of the DID
    /// document.
    #[must_use]
    pub fn signer(&self) -> &Arc<dyn KeySigner> {
        &self.signer
    }

    /// The public key of this participant that signed `token`, named by
    /// the token's `kid`: any key of `own_keys` (the signer's keys, as the
    /// DID document lists them: the one that signs now, or one that signed
    /// before). So an access token that the component signed before a key
    /// change stays usable until it expires (TD-05).
    ///
    /// # Errors
    /// `token` is not a JWS, or its `kid` names none of these keys.
    fn own_key_for(&self, own_keys: &PublicKeys, token: &str) -> Result<Jwk, String> {
        let jws = portitor_dcp::Jws::parse(token).map_err(|e| e.to_string())?;
        let Some(kid) = jws.kid() else {
            return Err("no kid".to_owned());
        };
        for key in &own_keys.listed {
            if key_id(&self.participant_id, key) == kid {
                return Ok(key.clone());
            }
        }
        Err("signed by a key this participant does not list".to_owned())
    }

    /// Signs `unsigned` with the participant's key.
    ///
    /// # Errors
    /// The key store is not available, or signing fails.
    async fn sign(&self, unsigned: &portitor_dcp::Unsigned) -> Result<String, SignError> {
        self.signer.sign(unsigned).await
    }

    /// Whether `did` is a trusted issuer (`PORTITOR_TRUSTED_ISSUERS`).
    fn trusts(&self, did: &str) -> bool {
        self.trusted_issuers.iter().any(|trusted| trusted == did)
    }

    /// Why the trusted issuer `did` may not deliver or offer a credential
    /// with the types `credential_types`, or `None` if it may: it is
    /// limited to other types by `PORTITOR_TRUSTED_ISSUER_TYPES` (R-48;
    /// the rule is Eclipse EDC's, see [`IssuerTypes::allows`]).
    fn type_refusal(&self, did: &str, credential_types: &[String]) -> Option<String> {
        if self.issuer_types.allows(did, credential_types) {
            return None;
        }
        let limit = self.issuer_types.limit_of(did).unwrap_or_default();
        let asked = if credential_types.is_empty() {
            "a credential without a type".to_owned()
        } else {
            credential_types.join(", ")
        };
        Some(format!(
            "the issuer is trusted only for {} (PORTITOR_TRUSTED_ISSUER_TYPES), not for {asked}",
            limit.join(", ")
        ))
    }

    /// The scope aliases that mean "credentials of this type".
    fn type_aliases(&self) -> Vec<&str> {
        self.type_aliases.iter().map(String::as_str).collect()
    }
}

/// The setting of the certificate chain file.
const CHAIN_FILE_SETTING: &str = "PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE";

/// Logs which listed key version the certificate chain is for: `chain_key`
/// among `keys` (`None`: the key store did not answer).
fn log_chain_version(did: &str, chain_key: &Jwk, keys: Option<&PublicKeys>) {
    let kid = key_id(did, chain_key);
    let Some(keys) = keys else {
        tracing::info!(kid = %kid, "certificate chain loaded; the key versions are not known yet");
        return;
    };
    if keys.signing == *chain_key {
        tracing::info!(kid = %kid, "certificate chain loaded, for the key version that signs");
    } else if keys.listed.contains(chain_key) {
        tracing::warn!(
            kid = %kid,
            "the certificate chain is for a listed key version that does not sign now; \
             Gaia-X runs are refused until it signs, or until the chain of the version that \
             signs is in {CHAIN_FILE_SETTING}"
        );
    } else {
        tracing::error!(
            kid = %kid,
            "the certificate chain is for none of the listed key versions; Gaia-X runs are \
             refused until {CHAIN_FILE_SETTING} holds the chain of the version that signs"
        );
    }
}

/// The route of the Secure Token Service. Its caller is the
/// participant's own connector, so it is the one route whose caller's W3C
/// trace context is taken (ADR 0023, section 4).
pub const STS_ROUTE: &str = "/sts/token";

/// The public HTTP routes: the DID document, the STS, the credential
/// service (under the path of `PORTITOR_CREDENTIAL_SERVICE_URL`), the
/// certificate chain and the public Gaia-X credentials (under the DID's
/// path, see [`gaiax::public_path`]). With `PORTITOR_STS_BIND` the binary
/// serves [`routes_without_sts`] and [`sts_router`] apart instead.
///
/// The STS takes a form of a few short fields, so it has the fixed size
/// limit of small messages ([`small_message`], R-18). The credential
/// service's messages can carry credentials and presentation
/// definitions, so they take the port's limit
/// (`PORTITOR_MAX_REQUEST_BYTES`), which the binary sets.
pub fn router(identity: Arc<Identity>) -> Router {
    routes_without_sts(Arc::clone(&identity)).merge(sts_router(identity))
}

/// The Secure Token Service alone ([`STS_ROUTE`]): what
/// the listener of `PORTITOR_STS_BIND` serves (R-42).
pub fn sts_router(identity: Arc<Identity>) -> Router {
    Router::new()
        .route(STS_ROUTE, small_message(post(sts::token)))
        .with_state(identity)
}

/// The public routes of [`router`] without the STS.
pub fn routes_without_sts(identity: Arc<Identity>) -> Router {
    let service = identity.service_path.clone();
    // below the DID's path, where the x5u and credential ids point
    let public = identity.public_path.clone();
    Router::new()
        .route(&identity.did_path, get(did_document::serve))
        .route(
            &format!("{service}/presentations/query"),
            post(presentation::query),
        )
        .route(
            &format!("{service}/credentials"),
            post(storage::credentials),
        )
        .route(&format!("{service}/offers"), post(storage::offers))
        .route(
            &format!("{public}{}", certificate::CHAIN_PATH),
            get(certificate::serve),
        )
        .route(
            &format!("{public}{}/{{name}}", gaiax::CREDENTIALS_PATH),
            get(gaiax::serve_credential),
        )
        .route("/health", get(|| async { "ok" }))
        .with_state(identity)
}
