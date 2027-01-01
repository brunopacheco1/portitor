// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Credential constraints between two connectors (ADR 0019), in process,
//! with fake DCP ports: the provider offers a dataset only to holders of a
//! `DataProcessorCredential` whose `processing` claim is `eu`.
//!
//! The fake verifier stands for the caller's Credential Service: the
//! token `Bearer <did>|<token number>|<scope> <scope>...` names the
//! caller, a number that makes each access token new, and the scopes its
//! token grants, and a query returns only the credentials of types
//! that were both asked for and granted. So the tests also show that the
//! consumer grants, and the provider asks for, the scopes the offer
//! needs.
//!
//! Also: the access policy of a dataset in the catalog (TD-13), and a
//! `purpose` constraint as a term of the agreement (TD-12).
//!
//! The last tests give the provider the real DCP verifier, against a
//! consumer identity and an issuer served on a local port: a credential
//! revoked in the issuer's status list stops a new negotiation.
#![cfg(feature = "data-plane")]
#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portitor_connector::auth::dcp::DcpVerifier;
use portitor_connector::auth::sts::{SecureTokenService, TokenRequest};
use portitor_connector::auth::{
    AuthSettings, Caller, CallerVerifier, PendingCaller, Prover, VerifyError,
};
use portitor_connector::harvest::{CheckKind, FixedSource};
use portitor_connector::http_client::Sender;
use portitor_connector::ports::Retry;
use portitor_connector::{Config, Connector, Ports};
use portitor_dcp::credential::Profile;
use portitor_dcp::holder::{TokenFrame, presentation_to_sign};
use portitor_dcp::issuance::{NewCredential, StatusSlot, credential_to_sign, status_list_to_sign};
use portitor_dcp::{Claims, DidDocument, Relationship, Service, SigningKey, VerificationMethod};
use portitor_dsp::negotiation::NegotiationState;
use portitor_dsp::policy::{CredentialTypes, HeldCredential, MEMBERSHIP};
use portitor_dsp::transfer::TransferState;
use portitor_runtime::BoxFuture;
use portitor_runtime::database::DatabaseSetting;
use portitor_runtime::system::{new_uuid, now_secs};
use serde_json::{Value, json};

mod common;
use common::network::Network;
use common::{CONSUMER as CONSUMER_DID, PROVIDER as PROVIDER_DID};

const PROVIDER: &str = "https://provider.example";
const CONSUMER: &str = "https://consumer.example";
const DSP: &str = "/dsp/2025-1";
const PROCESSOR: &str = "DataProcessorCredential";
const PROCESSOR_SCOPE: &str = "org.eclipse.dspace.dcp.vc.type:DataProcessorCredential:read";
const MEMBERSHIP_SCOPE: &str = "org.eclipse.dspace.dcp.vc.type:MembershipCredential";

/// The credentials each participant holds, by DID: what its Credential
/// Service would present (all valid, from a trusted issuer).
type Wallets = Arc<Mutex<BTreeMap<String, Vec<HeldCredential>>>>;

/// The scopes the provider asked a caller's Credential Service for, in
/// order, in the query that also reads the policy's credentials (ADR
/// 0045).
type Queries = Arc<Mutex<Vec<Vec<String>>>>;

/// The caller and access token of every presentation query made, in
/// order: each must appear once (R-52; EDC `IdentityHub` accepts an access
/// token once).
type UsedTokens = Arc<Mutex<Vec<String>>>;

/// The parts of `Bearer <did>|<token number>|<granted scopes>`: the DID,
/// and the access token (`<token number>|<granted scopes>`).
fn read_token(authorization: Option<&str>) -> Result<(String, String), VerifyError> {
    let token = authorization
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or("no token")?;
    let (did, access_token) = token.split_once('|').ok_or("no scopes")?;
    Ok((did.to_owned(), access_token.to_owned()))
}

/// The scopes an access token `<token number>|<granted scopes>` grants.
fn granted_by(access_token: &str) -> &str {
    access_token
        .split_once('|')
        .map(|(_, granted)| granted)
        .unwrap_or_default()
}

/// The type a DCP "by type" scope asks for.
fn scope_type(scope: &str) -> &str {
    let discriminator = scope
        .strip_prefix("org.eclipse.dspace.dcp.vc.type:")
        .unwrap_or_default();
    discriminator.split(':').next().unwrap_or_default()
}

/// The credentials of `did` whose type is in both `asked` and `granted`.
fn present(wallets: &Wallets, did: &str, asked: &[String], granted: &str) -> Vec<HeldCredential> {
    let granted: Vec<&str> = granted.split(' ').map(scope_type).collect();
    let wallet = wallets
        .lock()
        .unwrap()
        .get(did)
        .cloned()
        .unwrap_or_default();
    let mut presented = Vec::new();
    for credential in wallet {
        let readable = asked.iter().any(|scope| {
            let kind = scope_type(scope);
            granted.contains(&kind) && credential.types.iter().any(|t| t == kind)
        });
        if readable {
            presented.push(credential);
        }
    }
    presented
}

/// Fake verifier: reads `Bearer <did>|<token number>|<granted scopes>`,
/// and presents the wallet's credentials as described in the module doc.
/// Every caller must hold a membership. While `unreachable` is set, the
/// query that reads a policy's credentials fails, as when the Credential
/// Service is down; while `refusing` is set, it is refused.
struct FakeCredentialService {
    wallets: Wallets,
    queries: Queries,
    used_tokens: UsedTokens,
    /// The access token of each caller's last checked token, by DID, from
    /// `check_token` to `complete`: a test sends one request of a caller
    /// at a time.
    checked_tokens: Mutex<BTreeMap<String, String>>,
    unreachable: Arc<AtomicBool>,
    refusing: Arc<AtomicBool>,
}

impl FakeCredentialService {
    /// One presentation query with `access_token`, for the membership
    /// and `scopes`: the caller `did`, with what its wallet presents.
    fn query(
        &self,
        did: &str,
        access_token: &str,
        scopes: &[String],
    ) -> Result<Caller, VerifyError> {
        // each STS counts its own tokens: the DID tells them apart
        let used = format!("{did}|{access_token}");
        self.used_tokens.lock().unwrap().push(used);
        let mut asked = vec![MEMBERSHIP_SCOPE.to_owned()];
        asked.extend(scopes.iter().cloned());
        let credentials = present(&self.wallets, did, &asked, granted_by(access_token));
        let is_member = credentials
            .iter()
            .any(|credential| credential.types.iter().any(|t| t == MEMBERSHIP));
        if !is_member {
            return Err(VerifyError::NotAMember {
                caller: did.to_owned(),
                reason: format!("no {MEMBERSHIP}"),
            });
        }
        Ok(Caller::with_credentials(did, credentials))
    }
}

impl CallerVerifier for FakeCredentialService {
    /// The routes without a policy: the token and one query for the
    /// membership.
    fn verify<'a>(
        &'a self,
        authorization: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Caller, VerifyError>> {
        Box::pin(async move {
            let (did, access_token) = read_token(authorization)?;
            self.query(&did, &access_token, &[])
        })
    }

    /// The policy routes: the token only, no query yet.
    fn check_token<'a>(
        &'a self,
        authorization: Option<&'a str>,
    ) -> BoxFuture<'a, Result<PendingCaller, VerifyError>> {
        Box::pin(async move {
            let (did, access_token) = read_token(authorization)?;
            self.checked_tokens
                .lock()
                .unwrap()
                .insert(did.clone(), access_token);
            Ok(PendingCaller::checked(Caller::new(&did)))
        })
    }

    /// The one query of a policy route: the membership and `scopes`.
    fn complete<'a>(
        &'a self,
        pending: PendingCaller,
        scopes: &'a [String],
    ) -> BoxFuture<'a, Result<Caller, VerifyError>> {
        Box::pin(async move {
            let did = pending.id().to_owned();
            let access_token = self
                .checked_tokens
                .lock()
                .unwrap()
                .get(&did)
                .cloned()
                .ok_or("no access token")?;
            let mut asked = vec![MEMBERSHIP_SCOPE.to_owned()];
            asked.extend(scopes.iter().cloned());
            self.queries.lock().unwrap().push(asked);
            if self.unreachable.load(Ordering::SeqCst) {
                return Err(VerifyError::Unavailable(
                    "presentation query: no answer within 10s".to_owned(),
                ));
            }
            if self.refusing.load(Ordering::SeqCst) {
                return Err(VerifyError::from("presentation query: HTTP 403 Forbidden"));
            }
            self.query(&did, &access_token, scopes)
        })
    }
}

/// The extra scopes of each token a [`FakeSts`] gave, in order.
type Grants = Arc<Mutex<Vec<Vec<String>>>>;

/// Fake prover: names `did` and the scopes the token grants, the
/// configured membership scope and those the request needs (recorded in
/// `grants`).
struct FakeSts {
    did: String,
    grants: Grants,
    /// How many tokens it gave: each token gets the next number, so each
    /// access token is new, as a real STS's.
    issued: AtomicU64,
}

impl Prover for FakeSts {
    fn authorization<'a>(
        &'a self,
        _: &'a str,
        scopes: &'a [String],
    ) -> BoxFuture<'a, Result<String, String>> {
        self.grants.lock().unwrap().push(scopes.to_vec());
        let mut granted = vec![MEMBERSHIP_SCOPE.to_owned()];
        granted.extend(scopes.iter().cloned());
        let number = self.issued.fetch_add(1, Ordering::SeqCst);
        let header = format!("Bearer {}|{number}|{}", self.did, granted.join(" "));
        Box::pin(async move { Ok(header) })
    }
}

fn credential(kind: &str, claims: &Value) -> HeldCredential {
    let mut subject = json!({"id": CONSUMER_DID});
    for (key, value) in claims.as_object().into_iter().flatten() {
        subject[key] = value.clone();
    }
    HeldCredential {
        types: vec!["VerifiableCredential".to_owned(), kind.to_owned()],
        subjects: vec![subject.as_object().unwrap().clone()],
    }
}

/// The credential types both connectors configure
/// (`PORTITOR_POLICY_CREDENTIALS=DataProcessorCredential`).
fn types() -> CredentialTypes {
    let mut types = CredentialTypes::default();
    types.add(PROCESSOR, PROCESSOR_SCOPE);
    types
}

fn config(participant: &str, public_url: &str) -> Config {
    Config {
        participant_id: participant.to_owned(),
        public_url: public_url.to_owned(),
        datasets_file: None,
        datasets_url: None,
        allowed_sources: None,
        harvest_interval_seconds: 0,
        allow_http: false,
        database: DatabaseSetting::SqliteFile("unused.db".into()),
        data_token_seconds: 3_600,
        credential_types: types(),
    }
}

/// What the fake DCP ports of the first tests share: the wallets, the
/// provider's queries, whether Credential Services answer, and the
/// scopes each token granted.
#[derive(Default, Clone)]
struct Fakes {
    wallets: Wallets,
    queries: Queries,
    unreachable: Arc<AtomicBool>,
    /// While set, asking a caller for more credentials is refused (a
    /// final answer, not one to try again).
    refusing: Arc<AtomicBool>,
    grants: Grants,
    /// The access token of each of the provider's presentation queries.
    used_tokens: UsedTokens,
}

fn ports(network: &Arc<Network>, did: &str, wallets: &Wallets, queries: &Queries) -> Ports {
    let fakes = Fakes {
        wallets: Arc::clone(wallets),
        queries: Arc::clone(queries),
        ..Fakes::default()
    };
    fake_ports(network, did, &fakes)
}

fn fake_ports(network: &Arc<Network>, did: &str, fakes: &Fakes) -> Ports {
    let mut ports = common::ports(Arc::clone(network) as Arc<dyn Sender>);
    ports.verifier = Arc::new(FakeCredentialService {
        wallets: Arc::clone(&fakes.wallets),
        queries: Arc::clone(&fakes.queries),
        used_tokens: Arc::clone(&fakes.used_tokens),
        checked_tokens: Mutex::default(),
        unreachable: Arc::clone(&fakes.unreachable),
        refusing: Arc::clone(&fakes.refusing),
    });
    ports.prover = Arc::new(FakeSts {
        did: did.to_owned(),
        grants: Arc::clone(&fakes.grants),
        issued: AtomicU64::new(0),
    });
    // a refused message is not tried again
    ports.retry = Retry {
        attempts: 1,
        first_delay: Duration::from_millis(1),
    };
    ports
}

/// The provider, offering dataset `reports` to EU data processors only,
/// and the consumer. Returns the consumer's handle.
fn connectors(network: &Arc<Network>, wallets: &Wallets, queries: &Queries) -> Connector {
    let fakes = Fakes {
        wallets: Arc::clone(wallets),
        queries: Arc::clone(queries),
        ..Fakes::default()
    };
    connectors_with(network, &fakes)
}

/// [`connectors`], with all the fakes given.
fn connectors_with(network: &Arc<Network>, fakes: &Fakes) -> Connector {
    let provider = config(PROVIDER_DID, PROVIDER);
    let mut provider_ports = fake_ports(network, PROVIDER_DID, fakes);
    let mut reports = reports();
    reports["portitor:source"] = json!("http://127.0.0.1:9/reports.csv");
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(vec![reports])));
    let (provider_app, _) = portitor_connector::build(&provider, provider_ports).unwrap();
    let consumer = config(CONSUMER_DID, CONSUMER);
    let consumer_ports = fake_ports(network, CONSUMER_DID, fakes);
    let (consumer_app, connector) = portitor_connector::build(&consumer, consumer_ports).unwrap();
    network.join(PROVIDER, provider_app);
    network.join(CONSUMER, consumer_app);
    connector
}

/// Polls `read` until `done` says yes, for up to two seconds.
async fn until<T: std::fmt::Debug>(read: impl Fn() -> T, done: impl Fn(&T) -> bool) -> T {
    for _ in 0..200 {
        let value = read();
        if done(&value) {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("still {:?}", read());
}

/// The offer as the provider's catalog shows it, ready to request.
async fn catalog_offer(network: &Network) -> portitor_dsp::Offer {
    let url = format!("{PROVIDER}{DSP}/catalog/datasets/reports");
    let header = format!("Bearer {CONSUMER_DID}|by-hand|{MEMBERSHIP_SCOPE}");
    let dataset = network.get_authorized(&url, &header).await.unwrap();
    let mut offer: portitor_dsp::Offer =
        serde_json::from_value(dataset["hasPolicy"][0].clone()).unwrap();
    offer.target = Some("reports".to_owned());
    offer
}

/// Negotiates `offer` and waits until the negotiation ends.
async fn negotiate(
    consumer: &Connector,
    offer: portitor_dsp::Offer,
) -> portitor_dsp::negotiation::consumer::ConsumerNegotiation {
    let n = consumer
        .negotiations
        .start(&format!("{PROVIDER}{DSP}"), PROVIDER_DID, offer)
        .unwrap();
    until(
        || consumer.negotiations.get(&n.consumer_pid).unwrap(),
        |n| n.state.is_terminal(),
    )
    .await
}

/// R-52, ADR 0045: a negotiation and a transfer under a credential
/// constraint ask the consumer's Credential Service once per request, so
/// no access token is used twice, as EDC `IdentityHub` requires by default
/// (`edc.iam.accesstoken.jti.validation`).
#[tokio::test]
async fn no_access_token_is_used_for_two_queries() {
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    let membership = credential(MEMBERSHIP, &json!({}));
    fakes.wallets.lock().unwrap().insert(
        CONSUMER_DID.to_owned(),
        vec![
            membership.clone(),
            credential(PROCESSOR, &json!({"processing": "eu"})),
        ],
    );
    fakes
        .wallets
        .lock()
        .unwrap()
        .insert(PROVIDER_DID.to_owned(), vec![membership]);
    let consumer = connectors_with(&network, &fakes);
    let offer = catalog_offer(&network).await;
    let before = fakes.used_tokens.lock().unwrap().len();

    let agreed = negotiate(&consumer, offer).await;
    assert_eq!(agreed.state, NegotiationState::Finalized);
    let agreement_id = agreed.agreement.unwrap().id;
    let t = consumer
        .transfers
        .request(&agreement_id, "HttpData-PULL")
        .unwrap();
    let t = until(
        || consumer.transfers.get(&t.consumer_pid).unwrap(),
        |t| t.state != TransferState::Requested,
    )
    .await;
    assert_eq!(t.state, TransferState::Started);

    let used = fakes.used_tokens.lock().unwrap()[before..].to_vec();
    assert!(used.len() >= 3, "{used:?}");
    let mut once = used.clone();
    once.sort();
    once.dedup();
    assert_eq!(
        once.len(),
        used.len(),
        "an access token used twice: {used:?}"
    );
}

#[tokio::test]
async fn only_holders_of_the_claim_get_an_agreement_and_a_transfer() {
    let network = Arc::new(Network::default());
    let wallets = Wallets::default();
    let queries = Queries::default();
    let membership = credential(MEMBERSHIP, &json!({}));
    wallets.lock().unwrap().insert(
        CONSUMER_DID.to_owned(),
        vec![
            membership.clone(),
            credential(PROCESSOR, &json!({"processing": "us"})),
        ],
    );
    wallets
        .lock()
        .unwrap()
        .insert(PROVIDER_DID.to_owned(), vec![membership.clone()]);
    let consumer = connectors(&network, &wallets, &queries);
    let offer = catalog_offer(&network).await;

    // (b) a holder without the claim value: the provider terminates
    let refused = negotiate(&consumer, offer.clone()).await;
    assert_eq!(refused.state, NegotiationState::Terminated);
    assert!(refused.agreement.is_none());
    // the provider asked for the offer's credential type, and the
    // consumer's token had granted it
    let asked = queries.lock().unwrap().last().cloned().unwrap();
    assert_eq!(asked, [MEMBERSHIP_SCOPE, PROCESSOR_SCOPE]);

    // (a) a holder with the claim: an agreement, then a transfer
    wallets.lock().unwrap().insert(
        CONSUMER_DID.to_owned(),
        vec![
            membership.clone(),
            credential(PROCESSOR, &json!({"processing": "eu"})),
        ],
    );
    let agreed = negotiate(&consumer, offer).await;
    assert_eq!(agreed.state, NegotiationState::Finalized);
    let agreement_id = agreed.agreement.unwrap().id;
    let t = consumer
        .transfers
        .request(&agreement_id, "HttpData-PULL")
        .unwrap();
    let t = until(
        || consumer.transfers.get(&t.consumer_pid).unwrap(),
        |t| t.state != TransferState::Requested,
    )
    .await;
    assert_eq!(t.state, TransferState::Started);
    assert!(t.data_address.is_some());

    // (c) the credential is revoked after the agreement: its Credential
    // Service no longer presents it, and a new transfer does not start
    wallets
        .lock()
        .unwrap()
        .insert(CONSUMER_DID.to_owned(), vec![membership]);
    let before = queries.lock().unwrap().len();
    let (log, guard) = Log::start();
    let t = consumer
        .transfers
        .request(&agreement_id, "HttpData-PULL")
        .unwrap();
    let t = until(
        || consumer.transfers.get(&t.consumer_pid).unwrap(),
        |t| t.state != TransferState::Requested,
    )
    .await;
    drop(guard);
    assert_eq!(t.state, TransferState::Terminated);
    assert!(t.data_address.is_none());
    // the provider logs why it refused the request (TD-76)
    let message = "transfer request is refused: the caller's credentials no longer meet \
                   the agreement's policy; answered 400";
    let refusal = log
        .lines()
        .into_iter()
        .find(|line| line["fields"]["message"] == message)
        .unwrap();
    assert_eq!(refusal["level"], "INFO");
    assert_eq!(refusal["fields"]["agreement_id"], agreement_id.as_str());
    assert_eq!(refusal["fields"]["consumer"], CONSUMER_DID);
    assert!(
        !refusal["fields"]["reason"].as_str().unwrap().is_empty(),
        "{refusal}"
    );
    // the agreement was checked with fresh credentials
    let asked = queries.lock().unwrap()[before..].to_vec();
    assert!(asked.contains(&vec![
        MEMBERSHIP_SCOPE.to_owned(),
        PROCESSOR_SCOPE.to_owned()
    ]));
}

/// The JSON log lines written while it runs, on this thread.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// Collects until the guard is dropped.
    fn start() -> (Self, tracing::subscriber::DefaultGuard) {
        // other tests run at the same time on threads without a subscriber
        portitor_runtime::telemetry::testing::keep_a_second_subscriber();
        let log = Self::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_writer(move || writer.clone())
            .finish();
        (log, tracing::subscriber::set_default(subscriber))
    }

    fn lines(&self) -> Vec<Value> {
        let text = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// Dataset `reports`, offered to EU data processors only.
fn reports() -> Value {
    json!({
        "@id": "reports",
        "@type": "Dataset",
        "hasPolicy": [{"@id": "reports:eu", "@type": "Offer", "permission": [{
            "action": "use",
            "constraint": [{"leftOperand": "DataProcessorCredential.processing",
                "operator": "eq", "rightOperand": "eu"}]
        }]}],
        "distribution": [{"@type": "Distribution", "format": "HttpData-PULL"}]
    })
}

/// Until 0.6 such an offer stopped the connector; since 0.7 the harvest
/// rejects the dataset, says why in its job, and the connector starts.
#[tokio::test]
async fn an_offer_on_a_type_that_is_not_configured_is_rejected() {
    let network = Arc::new(Network::default());
    let mut provider = config(PROVIDER_DID, PROVIDER);
    provider.credential_types = CredentialTypes::default();
    let wallets = Wallets::default();
    let queries = Queries::default();
    let mut provider_ports = ports(&network, PROVIDER_DID, &wallets, &queries);
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(vec![reports()])));
    let (_, provider) = portitor_connector::build(&provider, provider_ports).unwrap();
    assert_eq!(provider.harvest.catalog_size().unwrap(), 0);
    let jobs = provider.harvest.jobs(None, 10).unwrap();
    let (job, errors) = provider.harvest.job(jobs[0].id).unwrap().unwrap();
    assert_eq!(job.record.counts.rejected, 1);
    assert_eq!(errors[0].kind, CheckKind::Odrl);
    assert!(errors[0].message.contains("not configured"), "{errors:?}");
}

#[tokio::test]
async fn an_unreachable_credential_service_ends_the_negotiation() {
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    let membership = credential(MEMBERSHIP, &json!({}));
    fakes.wallets.lock().unwrap().insert(
        CONSUMER_DID.to_owned(),
        vec![
            membership.clone(),
            credential(PROCESSOR, &json!({"processing": "eu"})),
        ],
    );
    fakes
        .wallets
        .lock()
        .unwrap()
        .insert(PROVIDER_DID.to_owned(), vec![membership]);
    let consumer = connectors_with(&network, &fakes);
    let offer = catalog_offer(&network).await;

    // the consumer holds the claim, but its Credential Service does not
    // answer when the provider asks for it: the provider answers 503
    // (`dsp_transfer.rs` checks that), and this consumer tries once only
    fakes.unreachable.store(true, Ordering::SeqCst);
    let refused = negotiate(&consumer, offer.clone()).await;
    assert_eq!(refused.state, NegotiationState::Terminated);
    assert!(refused.agreement.is_none());
    assert!(!fakes.queries.lock().unwrap().is_empty(), "it was asked");

    // once it answers again, the same consumer gets its agreement
    fakes.unreachable.store(false, Ordering::SeqCst);
    let agreed = negotiate(&consumer, offer).await;
    assert_eq!(agreed.state, NegotiationState::Finalized);
}

/// TD-13 (ADR 0019, amendment in 1.4): the provider has two datasets,
/// `open` for every member and `reports` with an access policy for EU
/// data processors. The catalog and the dataset request show `reports`
/// only to a caller that meets the access policy; the provider asks the
/// caller's Credential Service once per catalog request.
#[tokio::test]
async fn the_catalog_shows_a_dataset_only_to_callers_its_access_policy_holds_for() {
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    let membership = credential(MEMBERSHIP, &json!({}));
    let mut open = reports();
    open["@id"] = json!("open");
    open["hasPolicy"] = json!([{"@id": "open:use", "@type": "Offer",
        "permission": [{"action": "use"}]}]);
    let mut restricted = reports();
    restricted["portitor:accessPolicy"] = json!({"permission": [{"action": "use",
        "constraint": [{"leftOperand": "DataProcessorCredential.processing",
            "operator": "eq", "rightOperand": "eu"}]}]});
    let mut provider_ports = fake_ports(&network, PROVIDER_DID, &fakes);
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(vec![open, restricted])));
    let (provider_app, provider) =
        portitor_connector::build(&config(PROVIDER_DID, PROVIDER), provider_ports).unwrap();
    assert_eq!(provider.harvest.catalog_size().unwrap(), 2);
    network.join(PROVIDER, provider_app);

    let request = json!({
        "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
        "@type": "CatalogRequestMessage"
    });
    // the caller's token grants the scope, as the management API's
    // `additionalScopes` asks the consumer's STS to
    let header = format!("Bearer {CONSUMER_DID}|by-hand|{MEMBERSHIP_SCOPE} {PROCESSOR_SCOPE}");
    for (processing, sees_reports) in [("eu", true), ("us", false)] {
        fakes.wallets.lock().unwrap().insert(
            CONSUMER_DID.to_owned(),
            vec![
                membership.clone(),
                credential(PROCESSOR, &json!({"processing": processing})),
            ],
        );
        let before = fakes.queries.lock().unwrap().len();
        let catalog = network
            .post_authorized(
                &format!("{PROVIDER}{DSP}/catalog/request"),
                &request,
                &header,
            )
            .await
            .unwrap();
        let ids: Vec<&str> = catalog["dataset"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["@id"].as_str().unwrap())
            .collect();
        let expected = if sees_reports {
            vec!["open", "reports"]
        } else {
            vec!["open"]
        };
        assert_eq!(ids, expected, "processing {processing}");
        // the access policy is never shown
        assert!(!catalog.to_string().contains("accessPolicy"), "{catalog}");
        // one query for the catalog, with the access policy's scope
        let asked = fakes.queries.lock().unwrap()[before..].to_vec();
        assert_eq!(
            asked,
            vec![vec![
                MEMBERSHIP_SCOPE.to_owned(),
                PROCESSOR_SCOPE.to_owned()
            ]]
        );

        let dataset_url = |id: &str| format!("{PROVIDER}{DSP}/catalog/datasets/{id}");
        let reports = network
            .get_authorized(&dataset_url("reports"), &header)
            .await;
        let unknown = network
            .get_authorized(&dataset_url("unknown"), &header)
            .await;
        if sees_reports {
            assert_eq!(reports.unwrap()["@id"], "reports");
        } else {
            // the same answer as an unknown dataset
            assert_eq!(reports.unwrap_err(), unknown.unwrap_err());
        }
        assert!(
            network
                .get_authorized(&dataset_url("open"), &header)
                .await
                .is_ok()
        );
    }
}

/// A catalog or dataset request whose one presentation query fails (ADR
/// 0045): when it failed for good, the membership is not proven either,
/// so the caller is refused (401, a `CatalogError`), as on any route;
/// when the caller's credential service did not answer, the answer is
/// 503 with a `CatalogError` (DSP 2025-1, "Catalog HTTPS Binding",
/// "Catalog Error"), so the caller tries again rather than see a catalog
/// with datasets missing.
#[tokio::test]
async fn a_failed_query_refuses_the_caller_or_answers_503() {
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    let membership = credential(MEMBERSHIP, &json!({"level": "full"}));
    fakes
        .wallets
        .lock()
        .unwrap()
        .insert(CONSUMER_DID.to_owned(), vec![membership]);
    let mut members = reports();
    members["@id"] = json!("members");
    members["hasPolicy"] = json!([{"@id": "members:use", "@type": "Offer",
        "permission": [{"action": "use"}]}]);
    members["portitor:accessPolicy"] = json!({"permission": [{"action": "use",
        "constraint": [{"leftOperand": "MembershipCredential.level",
            "operator": "eq", "rightOperand": "full"}]}]});
    let mut provider_ports = fake_ports(&network, PROVIDER_DID, &fakes);
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(vec![members])));
    let (provider_app, provider) =
        portitor_connector::build(&config(PROVIDER_DID, PROVIDER), provider_ports).unwrap();
    assert_eq!(provider.harvest.catalog_size().unwrap(), 1);
    network.join(PROVIDER, provider_app);
    let request = json!({
        "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
        "@type": "CatalogRequestMessage"
    });
    let header = format!("Bearer {CONSUMER_DID}|by-hand|{MEMBERSHIP_SCOPE}");
    let catalog_url = format!("{PROVIDER}{DSP}/catalog/request");
    let dataset_url = format!("{PROVIDER}{DSP}/catalog/datasets/members");

    // answered: the dataset is shown
    let catalog = network
        .post_authorized(&catalog_url, &request, &header)
        .await
        .unwrap();
    assert_eq!(catalog["dataset"][0]["@id"], "members", "{catalog}");

    // refused for good: the caller is refused
    fakes.refusing.store(true, Ordering::SeqCst);
    let before = fakes.queries.lock().unwrap().len();
    for answer in [
        network
            .post_authorized(&catalog_url, &request, &header)
            .await,
        network.get_authorized(&dataset_url, &header).await,
    ] {
        let error = answer.unwrap_err();
        assert!(error.starts_with("401"), "{error}");
        assert!(error.contains("CatalogError"), "{error}");
    }
    assert_eq!(
        fakes.queries.lock().unwrap().len(),
        before + 2,
        "asked once each"
    );
    fakes.refusing.store(false, Ordering::SeqCst);

    // no answer: 503, a CatalogError, no reason
    fakes.unreachable.store(true, Ordering::SeqCst);
    for answer in [
        network
            .post_authorized(&catalog_url, &request, &header)
            .await,
        network.get_authorized(&dataset_url, &header).await,
    ] {
        let error = answer.unwrap_err();
        assert!(error.starts_with("503"), "{error}");
        assert!(error.contains("CatalogError"), "{error}");
        assert!(!error.contains("10s"), "{error}");
    }
}

/// TD-13 (ADR 0019, amendment in 1.4): a contract request is checked
/// against the access policy of its dataset, as Eclipse EDC's
/// `validateInitialOffer` does. A caller that meets the offer (here it
/// has no constraint) but not the access policy gets the answer of an
/// unknown offer; one that meets both gets the agreement. The provider
/// asks for the offer's and the access policy's scopes in one query.
#[tokio::test]
async fn a_contract_request_is_checked_against_the_access_policy() {
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    let membership = credential(MEMBERSHIP, &json!({}));
    let mut open = reports();
    open["@id"] = json!("open");
    open["hasPolicy"] = json!([{"@id": "open:use", "@type": "Offer",
        "permission": [{"action": "use"}]}]);
    let mut restricted = reports();
    restricted["hasPolicy"] = json!([{"@id": "reports:use", "@type": "Offer",
        "permission": [{"action": "use"}]}]);
    restricted["portitor:accessPolicy"] = json!({"permission": [{"action": "use",
        "constraint": [{"leftOperand": "DataProcessorCredential.processing",
            "operator": "eq", "rightOperand": "eu"}]}]});
    let mut provider_ports = fake_ports(&network, PROVIDER_DID, &fakes);
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(vec![open, restricted])));
    let (provider_app, provider) =
        portitor_connector::build(&config(PROVIDER_DID, PROVIDER), provider_ports).unwrap();
    assert_eq!(provider.harvest.catalog_size().unwrap(), 2);
    network.join(PROVIDER, provider_app);
    // the consumer only records what the provider sends it
    let received: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    network.join(CONSUMER, recording_provider(&received));

    let request = |consumer_pid: &str, offer_id: &str, target: &str| {
        json!({
            "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
            "@type": "ContractRequestMessage",
            "consumerPid": consumer_pid,
            "callbackAddress": format!("{CONSUMER}/cb"),
            "offer": {"@id": offer_id, "@type": "Offer", "target": target,
                "permission": [{"action": "use"}]}
        })
    };
    let url = format!("{PROVIDER}{DSP}/negotiations/request");
    let header = format!("Bearer {CONSUMER_DID}|by-hand|{MEMBERSHIP_SCOPE} {PROCESSOR_SCOPE}");
    let agreement_sent = |consumer_pid: &str| {
        let path = format!("cb/negotiations/{consumer_pid}/agreement");
        received
            .lock()
            .unwrap()
            .iter()
            .any(|(sent, _)| sent.ends_with(&path))
    };

    for (processing, meets_access_policy) in [("us", false), ("eu", true)] {
        fakes.wallets.lock().unwrap().insert(
            CONSUMER_DID.to_owned(),
            vec![
                membership.clone(),
                credential(PROCESSOR, &json!({"processing": processing})),
            ],
        );
        let consumer_pid = format!("c-{processing}");
        let before = fakes.queries.lock().unwrap().len();
        let answer = network
            .post_authorized(
                &url,
                &request(&consumer_pid, "reports:use", "reports"),
                &header,
            )
            .await;
        // one query, with the access policy's scope
        let asked = fakes.queries.lock().unwrap()[before..].to_vec();
        assert_eq!(
            asked,
            vec![vec![
                MEMBERSHIP_SCOPE.to_owned(),
                PROCESSOR_SCOPE.to_owned()
            ]]
        );
        if meets_access_policy {
            assert_eq!(answer.unwrap()["state"], "REQUESTED");
            until(|| agreement_sent(&consumer_pid), |sent| *sent).await;
        } else {
            // the same answer as an unknown offer
            let unknown = network
                .post_authorized(&url, &request(&consumer_pid, "unknown", "reports"), &header)
                .await;
            assert_eq!(answer.unwrap_err(), unknown.unwrap_err());
        }
    }

    // a dataset without an access policy: unchanged, membership is enough
    let membership_only = format!("Bearer {CONSUMER_DID}|by-hand|{MEMBERSHIP_SCOPE}");
    let answer = network
        .post_authorized(
            &url,
            &request("c-open", "open:use", "open"),
            &membership_only,
        )
        .await;
    assert_eq!(answer.unwrap()["state"], "REQUESTED");
    until(|| agreement_sent("c-open"), |sent| *sent).await;
}

/// A bad access policy (here a purpose, which is a term of an agreement)
/// rejects the dataset at harvest, as a bad offer is (check `odrl`).
#[tokio::test]
async fn a_bad_access_policy_rejects_the_dataset() {
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    let mut restricted = reports();
    restricted["portitor:accessPolicy"] = json!({"permission": [{"action": "use",
        "constraint": [{"leftOperand": "purpose", "operator": "eq",
            "rightOperand": "https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch"}]}]});
    let mut provider_ports = fake_ports(&network, PROVIDER_DID, &fakes);
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(vec![restricted])));
    let (_, provider) =
        portitor_connector::build(&config(PROVIDER_DID, PROVIDER), provider_ports).unwrap();
    assert_eq!(provider.harvest.catalog_size().unwrap(), 0);
    let jobs = provider.harvest.jobs(None, 10).unwrap();
    let (_, errors) = provider.harvest.job(jobs[0].id).unwrap().unwrap();
    assert_eq!(errors[0].kind, CheckKind::Odrl);
    assert!(
        errors[0].message.contains("portitor:accessPolicy"),
        "{errors:?}"
    );
}

/// ADR 0009, amendment in 1.4 (TD-12): a `purpose` constraint is a term
/// of the agreement. A request with the offer's purpose gets an
/// agreement; one with another purpose has other terms, and the provider
/// terminates it.
#[tokio::test]
async fn a_request_with_another_purpose_is_refused() {
    const RESEARCH: &str = "https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch";
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    let membership = credential(MEMBERSHIP, &json!({}));
    for did in [CONSUMER_DID, PROVIDER_DID] {
        fakes
            .wallets
            .lock()
            .unwrap()
            .insert(did.to_owned(), vec![membership.clone()]);
    }
    let study = json!({
        "@id": "study", "@type": "Dataset",
        "hasPolicy": [{"@id": "study:research", "@type": "Offer", "permission": [{
            "action": "use",
            "constraint": [{"leftOperand": "purpose", "operator": "eq", "rightOperand": RESEARCH}]
        }]}],
        "distribution": [{"@type": "Distribution", "format": "HttpData-PULL"}],
        "portitor:source": "http://127.0.0.1:9/study.csv"
    });
    let mut provider_ports = fake_ports(&network, PROVIDER_DID, &fakes);
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(vec![study])));
    let (provider_app, provider) =
        portitor_connector::build(&config(PROVIDER_DID, PROVIDER), provider_ports).unwrap();
    assert_eq!(provider.harvest.catalog_size().unwrap(), 1);
    let (consumer_app, consumer) = portitor_connector::build(
        &config(CONSUMER_DID, CONSUMER),
        fake_ports(&network, CONSUMER_DID, &fakes),
    )
    .unwrap();
    network.join(PROVIDER, provider_app);
    network.join(CONSUMER, consumer_app);

    let url = format!("{PROVIDER}{DSP}/catalog/datasets/study");
    let header = format!("Bearer {CONSUMER_DID}|by-hand|{MEMBERSHIP_SCOPE}");
    let dataset = network.get_authorized(&url, &header).await.unwrap();
    let mut offer: portitor_dsp::Offer =
        serde_json::from_value(dataset["hasPolicy"][0].clone()).unwrap();
    offer.target = Some("study".to_owned());

    // another purpose: other terms than the catalog's
    let mut marketing = offer.clone();
    marketing.permission[0].constraint = vec![
        serde_json::from_value(json!({"leftOperand": "purpose", "operator": "eq",
            "rightOperand": "https://example.com/purposes/marketing"}))
        .unwrap(),
    ];
    let refused = negotiate(&consumer, marketing).await;
    assert_eq!(refused.state, NegotiationState::Terminated);
    assert!(refused.agreement.is_none());

    // the offer's purpose: an agreement that carries it
    let agreed = negotiate(&consumer, offer).await;
    assert_eq!(agreed.state, NegotiationState::Finalized);
    let agreement = serde_json::to_value(agreed.agreement.unwrap()).unwrap();
    assert_eq!(
        agreement["permission"][0]["constraint"][0]["rightOperand"],
        RESEARCH
    );
}

/// A provider that only records the messages it gets, and answers a
/// contract request with `REQUESTED` and the provider pid `p-<n>`.
fn recording_provider(received: &Arc<Mutex<Vec<(String, Value)>>>) -> axum::Router {
    let received = Arc::clone(received);
    axum::Router::new().route(
        "/{*path}",
        axum::routing::post(
            move |axum::extract::Path(path): axum::extract::Path<String>,
                  axum::Json(body): axum::Json<Value>| {
                let received = Arc::clone(&received);
                async move {
                    let mut received = received.lock().unwrap();
                    received.push((path.clone(), body.clone()));
                    if path.ends_with("negotiations/request") {
                        axum::Json(json!({
                            "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
                            "@type": "ContractNegotiation",
                            "providerPid": format!("p-{}", received.len()),
                            "consumerPid": body["consumerPid"],
                            "state": "REQUESTED"
                        }))
                    } else {
                        axum::Json(Value::Null)
                    }
                }
            },
        ),
    )
}

/// An offer of dataset `reports` with the constraint `<left> eq eu`.
fn processing_offer(id: &str, left: &str) -> portitor_dsp::Offer {
    serde_json::from_value(json!({
        "@id": id, "@type": "Offer", "target": "reports",
        "permission": [{"action": "use", "constraint": [{
            "leftOperand": left, "operator": "eq", "rightOperand": "eu"}]}]
    }))
    .unwrap()
}

#[tokio::test]
async fn an_offer_from_the_provider_with_credential_constraints_is_accepted() {
    // DSP 2025-1: the consumer requests, the provider answers with an
    // offer (OFFERED), the consumer accepts (ACCEPTED). The consumer does
    // not evaluate a credential constraint about itself, as Eclipse EDC:
    // the provider checks it when it receives the acceptance, and the
    // acceptance's token grants the scope it needs (TD-11). An offer on a
    // credential type the consumer does not know is not understood.
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    let membership = credential(MEMBERSHIP, &json!({}));
    fakes
        .wallets
        .lock()
        .unwrap()
        .insert(PROVIDER_DID.to_owned(), vec![membership]);
    let received: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    network.join(PROVIDER, recording_provider(&received));
    let (consumer_app, consumer) = portitor_connector::build(
        &config(CONSUMER_DID, CONSUMER),
        fake_ports(&network, CONSUMER_DID, &fakes),
    )
    .unwrap();
    network.join(CONSUMER, consumer_app);

    let open: portitor_dsp::Offer = serde_json::from_value(json!({
        "@id": "open:use", "@type": "Offer", "target": "open",
        "permission": [{"action": "use"}]
    }))
    .unwrap();
    let constrained = processing_offer("reports:eu", "DataProcessorCredential.processing");
    let unknown = processing_offer("reports:other", "UnknownCredential.processing");
    let provider_header = format!("Bearer {PROVIDER_DID}|by-hand|{MEMBERSHIP_SCOPE}");
    let cases = [
        (open, true, Vec::new()),
        (constrained, true, vec![PROCESSOR_SCOPE.to_owned()]),
        (unknown, false, Vec::new()),
    ];
    for (offer, accepted, scopes) in cases {
        let n = consumer
            .negotiations
            .start(&format!("{PROVIDER}{DSP}"), PROVIDER_DID, offer.clone())
            .unwrap();
        let cpid = n.consumer_pid.clone();
        let ppid = until(
            || consumer.negotiations.get(&cpid).unwrap().provider_pid,
            Option::is_some,
        )
        .await
        .unwrap();
        // the request granted the scopes the offer needs
        let request_grant = fakes.grants.lock().unwrap().last().cloned().unwrap();
        assert_eq!(request_grant, scopes);

        // the provider offers the same terms
        let message = json!({
            "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
            "@type": "ContractOfferMessage", "providerPid": ppid, "consumerPid": cpid,
            "offer": offer
        });
        let url = format!("{CONSUMER}{DSP}/callback/negotiations/{cpid}/offers");
        network
            .post_authorized(&url, &message, &provider_header)
            .await
            .unwrap();
        let path = if accepted {
            format!("negotiations/{ppid}/events")
        } else {
            format!("negotiations/{ppid}/termination")
        };
        let sent = until(
            || {
                received
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(p, _)| p.ends_with(&path))
                    .cloned()
            },
            Option::is_some,
        )
        .await
        .unwrap();
        if accepted {
            assert_eq!(sent.1["eventType"], "ACCEPTED");
            // the acceptance's token grants the scopes the offer needs
            let grant = fakes.grants.lock().unwrap().last().cloned().unwrap();
            assert_eq!(grant, scopes);
        } else {
            assert_eq!(
                consumer.negotiations.get(&cpid).unwrap().state,
                NegotiationState::Terminated
            );
            let events = format!("negotiations/{ppid}/events");
            assert!(
                !received
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(p, _)| p.ends_with(&events)),
                "no ACCEPTED"
            );
        }
    }
}

// ---------------------------------------------------------------------
// With the real DCP verifier on the provider.

/// A participant of the local dataspace: its `did:web` DID on the local
/// port, and its key.
struct Party {
    did: String,
    kid: String,
    key: SigningKey,
}

impl Party {
    fn new(base: &str, name: &str) -> Self {
        let host = base.trim_start_matches("http://").replace(':', "%3A");
        let did = format!("did:web:{host}:{name}");
        Self {
            kid: format!("{did}#key-1"),
            did,
            key: SigningKey::generate().unwrap(),
        }
    }

    /// Signs `unsigned` with its key.
    fn sign(&self, unsigned: &portitor_dcp::Unsigned) -> String {
        self.key.sign_unsigned(&self.kid, unsigned).unwrap()
    }

    /// Its DID document, with the Credential Service at `<base>/cs`.
    fn document(&self, base: &str) -> Value {
        let all = vec![Relationship::Reference(self.kid.clone())];
        let document = DidDocument {
            id: self.did.clone(),
            verification_method: vec![VerificationMethod {
                id: self.kid.clone(),
                kind: "JsonWebKey2020".into(),
                controller: self.did.clone(),
                public_key_jwk: self.key.public_jwk(),
            }],
            capability_invocation: all.clone(),
            authentication: all.clone(),
            assertion_method: all,
            service: vec![Service {
                id: format!("{}#cs", self.did),
                kind: "CredentialService".into(),
                service_endpoint: Value::from(format!("{base}/cs")),
            }],
            ..DidDocument::default()
        };
        serde_json::to_value(document).unwrap()
    }
}

/// What the local server serves: DID documents by name, the consumer's
/// credentials (JWTs) and the issuer's status list credential.
#[derive(Default)]
struct Served {
    documents: BTreeMap<String, Value>,
    wallet: Vec<String>,
    /// Credentials presented only when the access token in the query's
    /// token grants their scope: (scope, JWT).
    scoped_wallet: Vec<(String, String)>,
    status_list: String,
}

/// The consumer's identity and the issuer, on a local port.
struct LocalDataspace {
    base: String,
    served: Arc<Mutex<Served>>,
    consumer: Arc<Party>,
    issuer: Party,
}

impl LocalDataspace {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let consumer = Arc::new(Party::new(&base, "consumer"));
        let issuer = Party::new(&base, "issuer");
        let served: Arc<Mutex<Served>> = Arc::default();
        {
            let mut s = served.lock().unwrap();
            s.documents
                .insert("consumer".into(), consumer.document(&base));
            s.documents.insert("issuer".into(), issuer.document(&base));
        }
        let documents = Arc::clone(&served);
        let lists = Arc::clone(&served);
        let wallet = Arc::clone(&served);
        let presenter = Arc::clone(&consumer);
        let app = axum::Router::new()
            .route(
                "/{name}/did.json",
                axum::routing::get(
                    move |axum::extract::Path(name): axum::extract::Path<String>| {
                        let found = documents.lock().unwrap().documents.get(&name).cloned();
                        async move { axum::Json(found.unwrap_or(Value::Null)) }
                    },
                ),
            )
            .route(
                "/status/1",
                axum::routing::get(move || {
                    let list = lists.lock().unwrap().status_list.clone();
                    async move { list }
                }),
            )
            .route(
                "/cs/presentations/query",
                // the consumer's Credential Service: one presentation of
                // everything in the wallet, for the provider
                // everything in the wallet, for the provider, and what the
                // scoped wallet holds for the scopes the token grants: the
                // provider's token is the consumer's access token here
                // (`ProviderSts`), which names them (`ConsumerSts`)
                axum::routing::post(move |headers: axum::http::HeaderMap| {
                    let granted = headers
                        .get("authorization")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    let served = wallet.lock().unwrap();
                    let mut jwts = served.wallet.clone();
                    for (scope, jwt) in &served.scoped_wallet {
                        if granted.split(' ').any(|word| word == scope) {
                            jwts.push(jwt.clone());
                        }
                    }
                    drop(served);
                    let presenter = Arc::clone(&presenter);
                    async move {
                        let now = now_secs();
                        let jti = new_uuid();
                        let frame = TokenFrame {
                            audience: PROVIDER_DID,
                            jti: &jti,
                            issued_at: now,
                            expires_at: now + 300,
                        };
                        let credentials: Vec<&str> = jwts.iter().map(String::as_str).collect();
                        let unsigned = presentation_to_sign(
                            &presenter.did,
                            frame,
                            Profile::Vc11,
                            &credentials,
                        )
                        .unwrap();
                        let presentation = presenter.sign(&unsigned);
                        axum::Json(json!({
                            "@context": ["https://w3id.org/dspace-dcp/v1.0/dcp.jsonld"],
                            "type": "PresentationResponseMessage",
                            "presentation": [presentation]
                        }))
                    }
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let dataspace = Self {
            base,
            served,
            consumer,
            issuer,
        };
        dataspace.revoke(&[]);
        dataspace
    }

    /// The issuer's status list, with the `revoked` positions set.
    fn revoke(&self, revoked: &[u64]) {
        let bits = portitor_dcp::issuance::status_list_with(revoked).unwrap();
        let url = format!("{}/status/1", self.base);
        let unsigned = status_list_to_sign(&self.issuer.did, &url, &bits, now_secs()).unwrap();
        let list = self.issuer.sign(&unsigned);
        self.served.lock().unwrap().status_list = list;
    }

    /// A membership credential for the consumer at status position
    /// `index`.
    fn membership(&self, index: u64) -> String {
        self.credential(MEMBERSHIP, &json!({"memberOf": "dataspace"}), index)
    }

    /// A credential of type `kind` with `claims` for the consumer, at
    /// status position `index`.
    fn credential(&self, kind: &str, claims: &Value, index: u64) -> String {
        let url = format!("{}/status/1", self.base);
        let now = now_secs();
        let id = new_uuid();
        let credential = NewCredential {
            id: &id,
            credential_type: kind,
            profile: Profile::Vc11,
            holder: &self.consumer.did,
            claims,
            status: StatusSlot {
                list_url: &url,
                index,
            },
            valid_from: now - 60,
            valid_until: now + 3_600,
        };
        self.issuer
            .sign(&credential_to_sign(&self.issuer.did, &credential).unwrap())
    }

    /// The consumer's Credential Service presents `credentials`.
    fn hold(&self, credentials: Vec<String>) {
        self.served.lock().unwrap().wallet = credentials;
    }

    /// The consumer's Credential Service presents `credential` too, when
    /// the token grants `scope`.
    fn hold_for_scope(&self, scope: &str, credential: String) {
        let mut served = self.served.lock().unwrap();
        served.scoped_wallet.push((scope.to_owned(), credential));
    }
}

/// The consumer's STS: a self-issued ID token for the audience, with an
/// access token that names the scopes it grants beyond the configured
/// ones, `access-token <scope> ...` (the local Credential Service reads
/// them and checks nothing else).
struct ConsumerSts(Arc<Party>);

impl Prover for ConsumerSts {
    fn authorization<'a>(
        &'a self,
        audience: &'a str,
        scopes: &'a [String],
    ) -> BoxFuture<'a, Result<String, String>> {
        let mut access_token = "access-token".to_owned();
        for scope in scopes {
            access_token.push(' ');
            access_token.push_str(scope);
        }
        let now = now_secs();
        let claims = Claims {
            iss: self.0.did.clone(),
            sub: self.0.did.clone(),
            aud: audience.to_owned(),
            jti: new_uuid(),
            exp: now + 300,
            iat: now,
            nbf: None,
            token: Some(access_token),
        };
        let token = self.0.key.sign(&self.0.kid, &claims).unwrap();
        Box::pin(async move { Ok(format!("Bearer {token}")) })
    }
}

/// The provider's own STS, for its presentation queries: its token is
/// the consumer's access token as it came, so the local Credential
/// Service sees the scopes it grants (a real token carries it in its
/// `token` claim).
struct ProviderSts;

impl SecureTokenService for ProviderSts {
    fn token<'a>(&'a self, request: TokenRequest<'a>) -> BoxFuture<'a, Result<String, String>> {
        let token = request.access_token.unwrap_or("provider-token").to_owned();
        Box::pin(async move { Ok(token) })
    }
}

/// A provider with the real DCP verifier, trusting the local issuer and
/// offering dataset `open` to every member, and a consumer whose
/// identity is the local one. Returns the consumer's handle.
fn verified_connectors(network: &Arc<Network>, dataspace: &LocalDataspace) -> Connector {
    let open = json!({
        "@id": "open",
        "@type": "Dataset",
        "hasPolicy": [{"@id": "open:use", "@type": "Offer", "permission": [{"action": "use"}]}],
        "distribution": [{"@type": "Distribution", "format": "HttpData-PULL"}],
        "portitor:source": "http://127.0.0.1:9/open.csv"
    });
    verified_connectors_offering(network, dataspace, vec![open])
}

/// [`verified_connectors`], with the provider offering `datasets`.
fn verified_connectors_offering(
    network: &Arc<Network>,
    dataspace: &LocalDataspace,
    datasets: Vec<Value>,
) -> Connector {
    let settings = AuthSettings {
        participant_id: PROVIDER_DID.to_owned(),
        sts_url: String::new(),
        sts_allow_http: false,
        sts_client_id: String::new(),
        sts_client_secret: String::new(),
        trusted_issuers: vec![dataspace.issuer.did.clone()],
        issuer_types: portitor_dcp::trust::IssuerTypes::default(),
        gaiax_compliance_issuers: Vec::new(),
        scopes: vec![MEMBERSHIP_SCOPE.to_owned()],
        allow_http: true,
        status_list_cache_seconds: 0,
        did_cache_seconds: 300,
    };
    let mut provider_ports = common::ports(Arc::clone(network) as Arc<dyn Sender>);
    let used_token_ids = Arc::new(portitor_connector::store::ConnectorStore::in_memory().unwrap());
    provider_ports.verifier = Arc::new(
        DcpVerifier::for_operator_urls(&settings, Arc::new(ProviderSts), used_token_ids).unwrap(),
    );
    provider_ports.prover = Arc::new(common::NameSelf {
        did: PROVIDER_DID.to_owned(),
        audiences: common::Audiences::default(),
    });
    provider_ports.retry = Retry {
        attempts: 1,
        first_delay: Duration::from_millis(1),
    };
    let provider = config(PROVIDER_DID, PROVIDER);
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(datasets)));
    let (provider_app, _) = portitor_connector::build(&provider, provider_ports).unwrap();

    let mut consumer_ports = common::ports(Arc::clone(network) as Arc<dyn Sender>);
    consumer_ports.verifier = Arc::new(common::NamedCaller);
    consumer_ports.prover = Arc::new(ConsumerSts(Arc::clone(&dataspace.consumer)));
    consumer_ports.retry = Retry {
        attempts: 1,
        first_delay: Duration::from_millis(1),
    };
    let consumer = config(&dataspace.consumer.did, CONSUMER);
    let (consumer_app, connector) = portitor_connector::build(&consumer, consumer_ports).unwrap();
    network.join(PROVIDER, provider_app);
    network.join(CONSUMER, consumer_app);
    connector
}

/// Negotiates dataset `open` and waits until the negotiation ends, for
/// up to five seconds (each DSP call is checked over local HTTP).
async fn negotiate_open(consumer: &Connector) -> NegotiationState {
    let offer: portitor_dsp::Offer = serde_json::from_value(json!({
        "@id": "open:use", "@type": "Offer", "target": "open",
        "permission": [{"action": "use"}]
    }))
    .unwrap();
    let n = consumer
        .negotiations
        .start(&format!("{PROVIDER}{DSP}"), PROVIDER_DID, offer)
        .unwrap();
    for _ in 0..500 {
        let state = consumer.negotiations.get(&n.consumer_pid).unwrap().state;
        if state.is_terminal() {
            return state;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("negotiation {} did not end", n.consumer_pid);
}

#[tokio::test]
async fn a_revoked_membership_stops_a_new_negotiation() {
    let dataspace = LocalDataspace::start().await;
    let network = Arc::new(Network::default());
    let consumer = verified_connectors(&network, &dataspace);

    // a member: agreed
    let first = dataspace.membership(5);
    dataspace.hold(vec![first.clone()]);
    assert_eq!(negotiate_open(&consumer).await, NegotiationState::Finalized);

    // the issuer revokes the credential (bit 5 of its status list): the
    // next negotiation is refused at its first message
    dataspace.revoke(&[5]);
    assert_eq!(
        negotiate_open(&consumer).await,
        NegotiationState::Terminated
    );

    // the issuer reissues (bit 6); the consumer still holds the revoked
    // one too, so its presentation is invalid (DCP v1.0.1, 5.4.3, step
    // 8): still refused
    let second = dataspace.membership(6);
    dataspace.hold(vec![first, second.clone()]);
    assert_eq!(
        negotiate_open(&consumer).await,
        NegotiationState::Terminated
    );

    // the operator deletes the revoked credential from the consumer's
    // identity (`DELETE /v1/credentials/{id}`): agreed again
    dataspace.hold(vec![second]);
    assert_eq!(negotiate_open(&consumer).await, NegotiationState::Finalized);
}

// ---------------------------------------------------------------------
// Access policies (TD-13): what the caller's token grants.

/// Dataset `reports`, offered to every member (no constraint), with an
/// access policy for EU data processors.
fn reports_with_an_access_policy() -> Value {
    let mut restricted = reports();
    restricted["hasPolicy"] = json!([{"@id": "reports:use", "@type": "Offer",
        "permission": [{"action": "use"}]}]);
    restricted["portitor:accessPolicy"] = json!({"permission": [{"action": "use",
        "constraint": [{"leftOperand": "DataProcessorCredential.processing",
            "operator": "eq", "rightOperand": "eu"}]}]});
    restricted["portitor:source"] = json!("http://127.0.0.1:9/reports.csv");
    restricted
}

/// The `@id`s of the datasets of a catalog answer.
fn dataset_ids(catalog: &[u8]) -> Vec<String> {
    let catalog: Value = serde_json::from_slice(catalog).unwrap();
    let mut ids = Vec::new();
    for dataset in catalog["dataset"].as_array().cloned().unwrap_or_default() {
        ids.push(dataset["@id"].as_str().unwrap().to_owned());
    }
    ids
}

/// The caller holds a credential that meets the access policy, but its
/// token does not grant the scope to read it: its Credential Service
/// does not present it, and the dataset stays hidden.
#[tokio::test]
async fn a_token_without_the_access_policy_scope_does_not_see_the_dataset() {
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    fakes.wallets.lock().unwrap().insert(
        CONSUMER_DID.to_owned(),
        vec![
            credential(MEMBERSHIP, &json!({})),
            credential(PROCESSOR, &json!({"processing": "eu"})),
        ],
    );
    let mut provider_ports = fake_ports(&network, PROVIDER_DID, &fakes);
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(vec![
        reports_with_an_access_policy(),
    ])));
    let (provider_app, _) =
        portitor_connector::build(&config(PROVIDER_DID, PROVIDER), provider_ports).unwrap();
    network.join(PROVIDER, provider_app);

    let request = json!({
        "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
        "@type": "CatalogRequestMessage"
    });
    let membership_only = format!("Bearer {CONSUMER_DID}|by-hand|{MEMBERSHIP_SCOPE}");
    let catalog = network
        .post_authorized(
            &format!("{PROVIDER}{DSP}/catalog/request"),
            &request,
            &membership_only,
        )
        .await
        .unwrap();
    assert_eq!(
        dataset_ids(catalog.to_string().as_bytes()),
        Vec::<String>::new()
    );
    // the provider asked for the scope; the token did not grant it
    let asked = fakes.queries.lock().unwrap().clone();
    assert_eq!(
        asked,
        vec![vec![
            MEMBERSHIP_SCOPE.to_owned(),
            PROCESSOR_SCOPE.to_owned()
        ]]
    );
    let dataset = network
        .get_authorized(
            &format!("{PROVIDER}{DSP}/catalog/datasets/reports"),
            &membership_only,
        )
        .await;
    assert!(dataset.is_err(), "{dataset:?}");
}

/// The documented limit (DEPLOYING, access policies; ADR 0019): Portitor
/// as consumer grants, in a negotiation's token, only the scopes of the
/// offer's constraints. A consumer that sees the dataset (its catalog
/// request granted the access policy's scope in `additionalScopes`)
/// still cannot negotiate an offer that does not name that credential
/// type: the provider answers as for an unknown offer.
#[tokio::test]
async fn a_portitor_consumer_cannot_meet_an_access_policy_its_offer_does_not_name() {
    let network = Arc::new(Network::default());
    let fakes = Fakes::default();
    fakes.wallets.lock().unwrap().insert(
        CONSUMER_DID.to_owned(),
        vec![
            credential(MEMBERSHIP, &json!({})),
            credential(PROCESSOR, &json!({"processing": "eu"})),
        ],
    );
    let mut provider_ports = fake_ports(&network, PROVIDER_DID, &fakes);
    provider_ports.harvest.source = Some(Arc::new(FixedSource::new(vec![
        reports_with_an_access_policy(),
    ])));
    let (provider_app, _) =
        portitor_connector::build(&config(PROVIDER_DID, PROVIDER), provider_ports).unwrap();
    network.join(PROVIDER, provider_app);
    let consumer_ports = fake_ports(&network, CONSUMER_DID, &fakes);
    let (consumer_app, consumer) =
        portitor_connector::build(&config(CONSUMER_DID, CONSUMER), consumer_ports).unwrap();
    network.join(CONSUMER, consumer_app);

    let answer = consumer
        .provider_catalogs
        .catalog(
            &format!("{PROVIDER}{DSP}"),
            PROVIDER_DID,
            &[PROCESSOR_SCOPE.to_owned()],
        )
        .await
        .unwrap();
    assert_eq!(dataset_ids(&answer.body), vec!["reports".to_owned()]);
    let catalog: Value = serde_json::from_slice(&answer.body).unwrap();
    let mut offer: portitor_dsp::Offer =
        serde_json::from_value(catalog["dataset"][0]["hasPolicy"][0].clone()).unwrap();
    offer.target = Some("reports".to_owned());

    let ended = negotiate(&consumer, offer).await;
    assert_eq!(ended.state, NegotiationState::Terminated);
    assert!(ended.agreement.is_none());
    // the request's token granted no extra scope
    let grants = fakes.grants.lock().unwrap().clone();
    assert_eq!(grants.last(), Some(&Vec::new()), "{grants:?}");
}

/// The management catalog request's `additionalScopes`, on the real DCP
/// path: the consumer's STS grants them in its token, the provider's DCP
/// verifier asks the consumer's Credential Service for the access
/// policy's scope, and the service presents the credential only when
/// the token grants it.
#[tokio::test]
async fn a_catalog_request_with_additional_scopes_shows_the_dataset_on_the_dcp_path() {
    let dataspace = LocalDataspace::start().await;
    let network = Arc::new(Network::default());
    let consumer =
        verified_connectors_offering(&network, &dataspace, vec![reports_with_an_access_policy()]);
    dataspace.hold(vec![dataspace.membership(5)]);
    let processor = dataspace.credential(PROCESSOR, &json!({"processing": "eu"}), 6);
    dataspace.hold_for_scope(PROCESSOR_SCOPE, processor);
    let provider_address = format!("{PROVIDER}{DSP}");

    let without = consumer
        .provider_catalogs
        .catalog(&provider_address, PROVIDER_DID, &[])
        .await
        .unwrap();
    assert_eq!(dataset_ids(&without.body), Vec::<String>::new());

    let with = consumer
        .provider_catalogs
        .catalog(
            &provider_address,
            PROVIDER_DID,
            &[PROCESSOR_SCOPE.to_owned()],
        )
        .await
        .unwrap();
    assert_eq!(dataset_ids(&with.body), vec!["reports".to_owned()]);
}
