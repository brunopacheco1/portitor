// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Adapters for the provider side of the transfer process: the HTTPS
//! binding (DSP 2025-1, "Transfer Process HTTPS Binding"), the data plane
//! until one is configured, and the sending of the provider's messages
//! (ADR 0013). A push transfer's data is sent once the transfer is
//! `STARTED` (`begin_push`, ADR 0027).
//!
//! From 1.1 (ADR 0027, section 7) also: the provider's own view and
//! termination of its transfers, for the management API; the consumer's
//! memberships, kept with each new transfer for the data plane; and the
//! termination of a transfer whose consumer is no longer a member
//! ([`EndsThroughProvider`]).
//!
//! From 1.2: a transfer that another call is changing (it holds the
//! transfer's lease in the database, TD-48) is answered 503 with
//! `Retry-After` ([`failed`]); our own calls in the background try again
//! ([`outbox::retry_while_busy`]); and a sweep runs the data plane steps
//! left over by a process that stopped ([`TransferProvider::schedule_sweep`]).
//!
//! From 1.3 (ADR 0029, TD-54): one push per transfer runs among all the
//! processes that share the database. A process takes the transfer's push
//! lease ([`PUSH_LEASE`]) before it sends, renews it while the push runs,
//! and ends it once the end of the push is recorded. The loop of every
//! process ([`TransferProvider::resume`]) starts the pushes of `STARTED`
//! push transfers that nobody leases: those that a process that stopped
//! left, once their lease has ended. A push whose lease is lost (its
//! process stalled, or the database did not answer, until the lease
//! ended) stops, so that it does not run beside the one that took over;
//! in one process, a push also never starts while another push of the
//! same transfer still runs.

use std::sync::{Arc, Weak};
use std::time::Duration;

use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use portitor_dsp::policy::{CallerCredentials, credential_scopes};
use portitor_dsp::transfer::provider::{
    DataFlows, Failure, Handled, Outgoing, OwnStep, Pending, Transfer, TransferService,
};
use portitor_dsp::transfer::{
    DataAddress, TransferCompletionMessage, TransferError, TransferProcess, TransferRequestMessage,
    TransferStartMessage, TransferState, TransferSuspensionMessage, TransferTerminationMessage,
    Transition,
};
use portitor_runtime::leases::HeldLease;
use portitor_runtime::panics::spawn_every;
use portitor_runtime::telemetry::metrics;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::auth::{AnyVerifier, Caller, PendingCaller, complete_or_refuse, credentials_of};
use crate::flow_membership::EndsTransfers;
use crate::flow_membership::MembershipStore as _;
use crate::harvest::StoredCatalog;
use crate::http_client::outbound_url_allowed;
use crate::outbox::{self, GaveUp, Link, Message, Outbox, retry_while_busy};
use crate::ports::{AnyFlowStore, AnyTransferAdapters};
use crate::system::SystemEnvironment;
use portitor_dataplane::{HttpDataPlane, PushJob};

/// The data plane until one is configured (0.4 PR 4): it supports no
/// format, so every transfer request is refused with a clear reason.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDataFlows;

impl DataFlows for NoDataFlows {
    fn supports(&self, _: &str, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    fn start(&self, _: &Transfer) -> Result<Option<DataAddress>, String> {
        Err(NO_DATA_PLANE.to_owned())
    }
    fn suspend(&self, _: &str) -> Result<(), String> {
        Err(NO_DATA_PLANE.to_owned())
    }
    fn restart(&self, _: &Transfer) -> Result<Option<DataAddress>, String> {
        Err(NO_DATA_PLANE.to_owned())
    }
    fn resume(&self, _: &str, _: Option<&DataAddress>) -> Result<(), String> {
        Err(NO_DATA_PLANE.to_owned())
    }
    fn complete(&self, _: &str) -> Result<(), String> {
        Err(NO_DATA_PLANE.to_owned())
    }
    fn terminate(&self, _: &str) -> Result<(), String> {
        // nothing was started, so there is nothing to end
        Ok(())
    }
}

const NO_DATA_PLANE: &str = "this connector has no data plane";

/// The kind of the lease on a running push in the database; its id is
/// the transfer's provider pid (TD-54, `portitor_runtime::leases`).
pub(crate) const PUSH_LEASE: &str = "push";

type Service = TransferService<AnyTransferAdapters>;

/// The provider side of the transfer process, as used by the HTTP
/// handlers.
pub(crate) struct TransferProvider {
    service: Service,
    link: Link,
    /// Asks a caller for more credentials when an agreement needs them.
    verifier: AnyVerifier,
    /// Where the consumer's memberships are kept for the data plane (ADR
    /// 0027); `None` without the built-in data plane.
    flow_store: Option<AnyFlowStore>,
    allow_http: bool,
    /// The built-in data plane, which sends the data of push transfers.
    plane: Option<Arc<HttpDataPlane>>,
    /// This provider itself, for the pushes it starts in the background
    /// from a method that only has `&self` (`Weak`: a pointer that does
    /// not keep the provider alive by itself).
    me: Weak<TransferProvider>,
}

impl TransferProvider {
    /// The provider, shared. `plane`: the built-in data plane, if any.
    pub(crate) fn new_shared(
        ports: &crate::Ports,
        catalog: StoredCatalog,
        allow_http: bool,
        plane: Option<Arc<HttpDataPlane>>,
    ) -> Arc<Self> {
        let transfer = ports.transfers.clone();
        // `new_cyclic` hands over the `Weak` pointer to the `Arc` it makes
        Arc::new_cyclic(|me| Self {
            service: TransferService::new(
                transfer.store,
                transfer.agreements,
                transfer.flows,
                transfer.decider,
                catalog,
                SystemEnvironment,
            ),
            link: Link::to_consumers(ports),
            verifier: Arc::clone(&ports.verifier),
            flow_store: ports.flow_store.clone(),
            allow_http,
            plane,
            me: me.clone(),
        })
    }

    /// Starts sending the data of transfer `provider_pid` in the
    /// background if it is a push transfer that is `STARTED` and not being
    /// sent already; does nothing otherwise.
    fn begin_push(&self, provider_pid: &str) {
        self.begin_push_once_started(provider_pid, None);
    }

    /// [`Self::begin_push`], but with `consumer` (its state URL and its
    /// id) the push first waits until the consumer has applied our start
    /// ([`until_consumer_started`]), or until the flow is cut. A push that
    /// cannot begin ends the transfer: otherwise it would stay `STARTED`
    /// with nothing sending its data.
    ///
    /// Nothing happens when another process, or another task of this one,
    /// holds the transfer's push lease: that one sends (module doc).
    fn begin_push_once_started(&self, provider_pid: &str, consumer: Option<(String, String)>) {
        let (Some(plane), Some(me)) = (&self.plane, self.me.upgrade()) else {
            return;
        };
        // held by another, or the store failed: the loop tries again
        let Some(lease) = self.link.leases.claim(PUSH_LEASE, provider_pid).taken() else {
            return;
        };
        match plane.push_job(provider_pid) {
            Ok(Some(mut job)) => {
                let plane = Arc::clone(plane);
                tokio::spawn(async move {
                    if let Some((status_url, audience)) = consumer {
                        // a cut while waiting: the push sees it and stops
                        tokio::select! {
                            () = until_consumer_started(&me.link, &status_url, &audience) => {}
                            () = job.cut.cut() => {}
                        }
                    }
                    run_push(me, plane, job, lease).await;
                });
            }
            // not a push transfer that is STARTED, or its push still
            // runs in this process: nothing to send
            Ok(None) => lease.release(),
            Err(error) => {
                tracing::warn!(flow = %provider_pid, %error, "push: cannot start; the transfer is terminated");
                let pid = provider_pid.to_owned();
                tokio::spawn(async move {
                    me.push_finished(&pid, Some("the push could not start"), lease)
                        .await;
                });
            }
        }
    }

    /// The push of `provider_pid` ended: complete or terminate the
    /// transfer, and send that message.
    ///
    /// Another call may be changing the transfer (it holds its lease,
    /// TD-48): the push's end is tried again for a little more than one
    /// lease ([`retry_while_busy`]). The sweep cannot do it later, as the
    /// end of a push is recorded nowhere else; and by the last try a lease
    /// of a process that stopped has ended, so that try takes its step
    /// over. Should it still fail, the error below is logged, the transfer
    /// stays `STARTED`, and the push `lease` is left to end on its own:
    /// the loop then sends the push again ([`TransferProvider::resume`]).
    /// Once the end is recorded, the lease ends.
    async fn push_finished(
        self: Arc<Self>,
        provider_pid: &str,
        failure: Option<&str>,
        lease: HeldLease,
    ) {
        // the failure in a `Box`, to keep the answer small while it waits
        let ended = retry_while_busy::<_, Box<Failure>>(
            |failure| failure.is_busy(),
            || {
                self.service
                    .push_finished(provider_pid, failure)
                    .map_err(Box::new)
            },
        )
        .await;
        match ended {
            Ok(Some(out)) => {
                lease.release();
                outbox::deliver(self, out).await;
            }
            Ok(None) => lease.release(),
            Err(failure) => {
                tracing::error!(flow = %provider_pid, ?failure, "push: the end of the transfer could not be saved");
                drop(lease);
            }
        }
    }

    /// The transfer `provider_pid`, for the management API.
    ///
    /// # Errors
    ///
    /// Unknown transfer, or store failure.
    pub(crate) fn transfer(&self, provider_pid: &str) -> Result<Transfer, Box<Failure>> {
        self.service.transfer(provider_pid).map_err(Box::new)
    }

    /// One page of transfers, for the management API.
    ///
    /// # Errors
    ///
    /// Store failure.
    pub(crate) fn list(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Transfer>, Box<Failure>> {
        self.service.list(after, limit).map_err(Box::new)
    }

    /// The provider ends transfer `provider_pid` for `reason`: the data
    /// flow is terminated at once, which cuts its running downloads, and
    /// the termination is sent in the background (ADR 0014, "The
    /// provider's own steps"). Returns the transfer as saved.
    ///
    /// # Errors
    ///
    /// Unknown or ended transfer, data plane or store failure.
    pub(crate) fn terminate_own(
        self: &Arc<Self>,
        provider_pid: &str,
        reason: &str,
    ) -> Result<Transfer, Box<Failure>> {
        let (transfer, out) = self
            .service
            .terminate_own(provider_pid, reason)
            .map_err(Box::new)?;
        if let Some(out) = out {
            tokio::spawn(outbox::deliver(Arc::clone(self), out));
        }
        Ok(transfer)
    }

    /// The provider's operator suspends, starts again or completes
    /// transfer `provider_pid` (TD-11): the data flow changes at once (a
    /// suspension cuts the running downloads and pushes), and the DSP
    /// message is sent in the background. A push transfer started again
    /// sends its data again once the consumer has our start message
    /// (`delivered` below). Returns the transfer as saved.
    ///
    /// # Errors
    ///
    /// Unknown transfer, a step its state does not allow, a message still
    /// on its way, another call changing it, data plane or store failure.
    pub(crate) fn act_own(
        self: &Arc<Self>,
        provider_pid: &str,
        step: OwnStep,
    ) -> Result<Transfer, Box<Failure>> {
        let (transfer, out) = self.service.act_own(provider_pid, step).map_err(Box::new)?;
        if let Some(out) = out {
            tokio::spawn(outbox::deliver(Arc::clone(self), out));
        }
        Ok(transfer)
    }

    /// Keeps the `MembershipCredential`s of `caller`, just verified, with
    /// the data flow of transfer `provider_pid`, so the data plane can
    /// check them again (ADR 0027, section 7.2). Called before the start
    /// message is sent, so before the consumer has a token. A failure is
    /// logged: the flow then has nothing kept and is refused (fail
    /// closed).
    fn keep_memberships(&self, provider_pid: &str, caller: &Caller) {
        let Some(store) = &self.flow_store else {
            return;
        };
        if let Err(error) = store.keep_memberships(provider_pid, &caller.memberships) {
            tracing::error!(transfer = %provider_pid, error = %error.0, "the consumer's memberships could not be kept; its requests for data will be refused");
        }
    }

    /// The scopes of a transfer request on `agreement_id` from
    /// `caller_id`: those of the agreement's credential constraints (ADR
    /// 0019). `caller_id` is proven by its token, but not yet a member:
    /// the check that follows decides (ADR 0045).
    fn agreement_scopes(&self, caller_id: &str, agreement_id: &str) -> Vec<String> {
        let types = &self.link.credential_types;
        // not only a read: an agreement whose finalization event is on
        // its way to this caller is recorded as FINALIZED here (ADR 0007,
        // amended in 0.13), before the request itself is checked. It
        // only settles the caller's own agreement, and the request is
        // handled only after the membership check.
        let held = self
            .service
            .agreement_settling_finalization(agreement_id, caller_id);
        match held {
            Ok(Some(agreement)) => credential_scopes(&agreement, types),
            // the request is refused anyway
            Ok(None) | Err(_) => Vec::new(),
        }
    }

    /// The caller, checked in one presentation query with the configured
    /// scopes and `scopes` (ADR 0045), and its credentials for the
    /// policy; or the answer to send, as on every other transfer route
    /// (503, or 404 for a refused caller).
    async fn check(
        &self,
        pending: PendingCaller,
        scopes: &[String],
    ) -> Result<(Caller, CallerCredentials), Response> {
        let path = format!("{}/transfers", crate::DSP_PATH);
        let caller = complete_or_refuse(&*self.verifier, pending, scopes, &path).await?;
        let credentials = credentials_of(&self.link.credential_types, &caller);
        Ok((caller, credentials))
    }

    /// Checks the message's shape with the guard, then reads it.
    fn read<T: DeserializeOwned>(
        &self,
        body: Body,
        message_type: &str,
        provider_pid: &str,
    ) -> Result<T, Box<TransferError>> {
        crate::inbound::read_message(
            &*self.link.guard,
            body,
            message_type,
            "consumerPid",
            |cpid, reason| TransferError::new(provider_pid, cpid, "400", reason),
        )
    }

    /// Sends every message saved as pending that no process leases, and
    /// starts the pushes that should run and that no process sends: one
    /// round of the loop ([`crate::OutboxLoop::schedule`]). Returns
    /// how many messages it took up. A transfer whose data plane step
    /// cannot be taken up now is logged (ERROR) and left out; the others
    /// go on.
    ///
    /// # Errors
    ///
    /// The store cannot be read.
    pub(crate) fn resume(self: &Arc<Self>) -> Result<usize, Box<Failure>> {
        let pending = self.service.pending().map_err(Box::new)?;
        log_steps_taken_up(&pending);
        self.resume_pushes();
        Ok(outbox::resume(self, pending.messages))
    }

    /// Starts the sweep: every `every`, in the background, the data plane
    /// steps left over whose lease has ended run, and their messages are
    /// sent (`portitor-dsp`, `transfer::provider::flow_steps`; TD-48). So
    /// a step left by a process that stopped, or whose recording failed,
    /// runs soon even when no call comes for its transfer; it does not
    /// wait for a restart. The first sweep is `every` after now: the
    /// start ([`TransferProvider::resume`]) does the first one. Must be
    /// called inside the Tokio runtime.
    pub(crate) fn schedule_sweep(self: &Arc<Self>, every: Duration) -> tokio::task::JoinHandle<()> {
        let provider = Arc::clone(self);
        // one sweep; `spawn_every` runs it on the timer, supervised
        let sweep = move || {
            let provider = Arc::clone(&provider);
            async move { provider.sweep().await }
        };
        spawn_every("transfer_step_sweep", every, sweep)
    }

    /// One sweep ([`TransferProvider::schedule_sweep`]).
    async fn sweep(self: &Arc<Self>) {
        let provider = Arc::clone(self);
        // the database and the built-in data plane: blocking work, so on a
        // thread for it
        let swept = tokio::task::spawn_blocking(move || {
            provider.service.run_steps_left_over().map_err(Box::new)
        });
        let found = match swept.await {
            Ok(Ok(found)) => found,
            Ok(Err(failure)) => {
                tracing::error!(?failure, "transfer sweep: the transfers cannot be read");
                return;
            }
            // a panic: logged and counted; the next tick sweeps again
            Err(error) => {
                tracing::error!(%error, "transfer sweep stopped unexpectedly");
                metrics::task_panicked("transfer_step_sweep");
                return;
            }
        };
        log_steps_taken_up(&found);
        for out in found.messages {
            tokio::spawn(outbox::deliver(Arc::clone(self), out));
        }
    }

    /// Sends again, from the start, the pushes that nobody sends:
    /// transfers that are `STARTED`, with nothing of ours on its way, and
    /// whose push lease nobody holds (a restart cut it, or the process
    /// that sent it stopped and its lease ended). A push whose start
    /// message is still on its way begins once it is delivered.
    fn resume_pushes(&self) {
        let Some(plane) = &self.plane else {
            return;
        };
        let started = match plane.started_pushes() {
            Ok(started) => started,
            Err(error) => {
                tracing::error!(%error, "push: the started pushes cannot be read");
                return;
            }
        };
        let sent_now = self.link.leases.held(PUSH_LEASE);
        for pid in started {
            if sent_now.contains(&pid) {
                continue;
            }
            let ready = self
                .service
                .transfer(&pid)
                .ok()
                .is_some_and(|t| t.state == TransferState::Started && t.pending.is_none());
            if ready {
                self.begin_push(&pid);
            }
        }
    }

    /// Turns the service's answer into the HTTP response and starts
    /// sending whatever the provider sends next.
    fn finish(self: &Arc<Self>, handled: Handled, ok: StatusCode) -> Response {
        match handled {
            Ok((ack, next)) => {
                if let Some(out) = next {
                    tokio::spawn(outbox::deliver(Arc::clone(self), out));
                }
                (ok, Json(ack)).into_response()
            }
            Err(failure) => failed(failure),
        }
    }
}

/// Logs what the start or a sweep did with the data plane steps left
/// over: one INFO line per step run, one ERROR line per transfer whose
/// step could not run or be recorded (it stays recorded).
fn log_steps_taken_up(found: &Pending) {
    for provider_pid in &found.steps_run {
        tracing::info!(
            transfer = %provider_pid,
            "data plane step left over ran; its lease had ended"
        );
    }
    for (provider_pid, failure) in &found.not_taken_up {
        tracing::error!(
            transfer = %provider_pid,
            ?failure,
            "transfer not taken up: its data plane step stays recorded and runs again at its \
             next change, the next sweep or the next restart"
        );
    }
}

impl Outbox for TransferProvider {
    type Out = Outgoing;
    type Failure = Failure;

    fn is_busy(failure: &Failure) -> bool {
        failure.is_busy()
    }

    fn link(&self) -> &Link {
        &self.link
    }

    fn kind(&self) -> metrics::Outbox {
        metrics::Outbox::Transfer(metrics::Role::Provider)
    }

    fn message(out: &Outgoing) -> Message<'_> {
        Message::new(
            &out.provider_pid,
            &out.url,
            &out.body,
            &out.status_url,
            &out.counter_party,
        )
        .terminating(out.transition == Transition::Terminate)
    }

    fn reached(out: &Outgoing, state: Value) -> bool {
        sent_message_reached(state, out.to, &out.body)
    }

    fn delivered(&self, out: &Outgoing, _: Option<&Value>) -> Result<Option<Outgoing>, Failure> {
        let next = self.service.delivered(out)?;
        if out.transition == Transition::Start {
            // the consumer has our start: a push transfer's data goes as
            // soon as the consumer has applied it
            let consumer = (out.status_url.clone(), out.counter_party.clone());
            self.begin_push_once_started(&out.provider_pid, Some(consumer));
        }
        Ok(next)
    }

    fn abort(&self, out: &Outgoing, why: GaveUp) -> Result<Option<Outgoing>, Failure> {
        self.service.abort(out, &why.reason("consumer"))
    }
}

/// Whether `state`, a counter-party's answer to a transfer state query,
/// is `to`.
pub(crate) fn reached_state(state: Value, to: TransferState) -> bool {
    serde_json::from_value::<TransferProcess>(state).is_ok_and(|transfer| transfer.state == to)
}

/// Whether `state`, a counter-party's answer to a transfer state query,
/// is `to`, for the transfer our message `sent` belongs to
/// ([`outbox::same_process`]): the check of [`Outbox::reached`].
pub(crate) fn sent_message_reached(state: Value, to: TransferState, sent: &Value) -> bool {
    serde_json::from_value::<TransferProcess>(state).is_ok_and(|transfer| {
        transfer.state == to
            && outbox::same_process(sent, &transfer.provider_pid, &transfer.consumer_pid)
    })
}

pub(crate) fn bad_request(e: TransferError) -> Response {
    (StatusCode::BAD_REQUEST, Json(e)).into_response()
}

pub(crate) fn failed(failure: Failure) -> Response {
    let internal = |what: &str, error: &str| {
        tracing::error!(%error, "{what} failed");
        let e = TransferError::new("", "", "500", "internal error");
        (StatusCode::INTERNAL_SERVER_ERROR, Json(e)).into_response()
    };
    match failure {
        Failure::BadRequest(e) => bad_request(e),
        Failure::NotFound(e) => (StatusCode::NOT_FOUND, Json(e)).into_response(),
        Failure::Store(e) => internal("transfer store", &e.to_string()),
        Failure::DataPlane(e) => internal("data plane", &e),
        Failure::Busy(e) => busy(e),
    }
}

/// HTTP 503 with the DSP error, and `Retry-After: 1`: another call is
/// changing the transfer (it holds its lease, TD-48); nothing was
/// written. DSP 2025-1 says only that a refused message "MUST return an
/// appropriate HTTP 4xx"; Eclipse EDC answers a leased process with 503,
/// because its consumers end the transfer on any 4xx and retry on a 5xx
/// (ADR 0007, note added in 1.2).
pub(crate) fn busy(e: TransferError) -> Response {
    let mut response = (StatusCode::SERVICE_UNAVAILABLE, Json(e)).into_response();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response
}

type Provider = State<Arc<TransferProvider>>;
pub(crate) use crate::inbound::Body;

/// `GET /transfers/{providerPid}`.
pub(crate) async fn get(
    State(provider): Provider,
    Extension(caller): Extension<Caller>,
    Path(pid): Path<String>,
) -> Response {
    match provider.service.get(&pid, &caller.id) {
        Ok(ack) => Json(ack).into_response(),
        Err(f) => failed(f),
    }
}

/// `POST /transfers/request`.
pub(crate) async fn request(
    State(provider): Provider,
    Extension(pending): Extension<PendingCaller>,
    body: Body,
) -> Response {
    let msg: TransferRequestMessage = match provider.read(body, "TransferRequestMessage", "") {
        Ok(m) => m,
        Err(refused) => return bad_request(*refused),
    };
    if !outbound_url_allowed(&msg.callback_address, provider.allow_http) {
        let reason = "callbackAddress must be an https URL";
        return bad_request(TransferError::new("", &msg.consumer_pid, "400", reason));
    }
    if !push_endpoint_allowed(msg.data_address.as_ref(), provider.allow_http) {
        let reason = "the dataAddress endpoint must be an https URL";
        return bad_request(TransferError::new("", &msg.consumer_pid, "400", reason));
    }
    // the agreement is evaluated again with fresh credentials (ADR 0019),
    // asked for once with the membership (ADR 0045)
    let scopes = provider.agreement_scopes(pending.id(), &msg.agreement_id);
    let (caller, credentials) = match provider.check(pending, &scopes).await {
        Ok(checked) => checked,
        Err(answer) => return answer,
    };
    let handled = provider.service.request(&msg, &caller.id, &credentials);
    match &handled {
        Ok((transfer, _)) => provider.keep_memberships(&transfer.provider_pid, &caller),
        Err(failure) if failure.is_no_finalized_agreement() => log_no_finalized_agreement(),
        Err(failure) => {
            if let Some(rule) = failure.rule_no_longer_met() {
                log_rule_no_longer_met(&msg, &caller.id, rule);
            }
        }
    }
    provider.finish(handled, StatusCode::CREATED)
}

/// One INFO line for a transfer request refused because the caller's
/// credentials no longer meet the agreement's policy (ADR 0019: checked
/// again at each transfer; TD-76): a credential revoked, suspended or
/// expired since the agreement. Unlike [`log_no_finalized_agreement`],
/// the line names the agreement and the consumer: the agreement was found
/// as one of this caller's. `rule` says which rule failed.
fn log_rule_no_longer_met(msg: &TransferRequestMessage, caller: &str, rule: &str) {
    tracing::info!(
        message_type = "TransferRequestMessage",
        agreement_id = %msg.agreement_id,
        consumer = %caller,
        consumer_pid = %msg.consumer_pid,
        reason = %rule,
        "transfer request is refused: the caller's credentials no longer meet the agreement's policy; answered 400"
    );
}

/// One INFO line for a transfer request refused because it names no
/// finalized agreement of the caller, so that the operator can see why a
/// partner's transfer ended (TD-44). The line names neither the agreement
/// nor the caller: the id in the request is the caller's claim and may be
/// another participant's agreement.
fn log_no_finalized_agreement() {
    tracing::info!(
        message_type = "TransferRequestMessage",
        reason = "no finalized agreement with this id for the caller",
        "transfer request is refused; answered 400"
    );
}

/// `POST /transfers/{providerPid}/start`.
pub(crate) async fn start(
    State(provider): Provider,
    Extension(caller): Extension<Caller>,
    Path(pid): Path<String>,
    body: Body,
) -> Response {
    let msg: TransferStartMessage = match provider.read(body, "TransferStartMessage", &pid) {
        Ok(m) => m,
        Err(refused) => return bad_request(*refused),
    };
    if !push_endpoint_allowed(msg.data_address.as_ref(), provider.allow_http) {
        let reason = "the dataAddress endpoint must be an https URL";
        return bad_request(TransferError::new(&pid, &msg.consumer_pid, "400", reason));
    }
    let handled = provider.service.start(&pid, &msg, &caller.id);
    let started = matches!(&handled, Ok((ack, _)) if ack.state == TransferState::Started);
    let response = provider.finish(handled, StatusCode::OK);
    if started {
        // started again: a push transfer sends its data again (ADR 0027)
        provider.begin_push(&pid);
    }
    response
}

/// Whether the endpoint of a push `address`, chosen by the consumer, may
/// be called: `https://`, or `http://` with `PORTITOR_ALLOW_HTTP` (ADR
/// 0027, section 1; the HTTP profile says a receiving party MUST reject a
/// non-HTTPS endpoint). No address, nothing to check.
fn push_endpoint_allowed(address: Option<&DataAddress>, allow_http: bool) -> bool {
    match address.and_then(|a| a.endpoint.as_deref()) {
        Some(endpoint) => outbound_url_allowed(endpoint, allow_http),
        None => true,
    }
}

/// The longest a push waits for the consumer to apply our start.
const START_WAIT: Duration = Duration::from_secs(30);

/// Waits until the consumer at `status_url` no longer says the transfer is
/// `REQUESTED`, for at most [`START_WAIT`]. A consumer may acknowledge our
/// start and apply it later: Eclipse EDC answers 200, moves to `STARTED`
/// only once it has signalled its data plane, and until then refuses a
/// completion with 400, which would end the transfer. Any other state, no
/// answer, or the time limit ends the wait: the push goes ahead.
async fn until_consumer_started(link: &Link, status_url: &str, audience: &str) {
    let still_requested = || {
        outbox::arrived(link, status_url, audience, |state| {
            reached_state(state, TransferState::Requested)
        })
    };
    let mut delay = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    while waited < START_WAIT && still_requested().await {
        tokio::time::sleep(delay).await;
        waited += delay;
        delay = delay.saturating_mul(2).min(Duration::from_secs(2));
    }
}

/// Sends `job` (a push of `provider`'s, under its push `lease`), writes
/// the audit line, then completes or terminates the transfer. A push that
/// suspend or terminate cut leaves the transfer as they made it; any
/// other cut is a failure ([`portitor_dataplane::push::send`]).
///
/// A push whose lease is lost stops at once (`cut` in the audit line) and
/// leaves the transfer as it is: the process that took the lease over
/// sends the data again and ends the transfer (module doc).
async fn run_push(
    provider: Arc<TransferProvider>,
    plane: Arc<HttpDataPlane>,
    mut job: PushJob,
    lease: HeldLease,
) {
    let pid = job.flow_id.clone();
    // the agreement and the consumer the flow kept from its start message
    let parties = job.parties.clone();
    let lost = lease.lost().wait();
    let pushed = portitor_dataplane::push::send_unless(&plane, &mut job, lost).await;
    drop(job);
    portitor_dataplane::push::audit(&pid, &parties, &pushed);
    let failure = match &pushed.sent {
        portitor_dataplane::push::Sent::Done => None,
        portitor_dataplane::push::Sent::Failed(reason) => Some(reason.as_str()),
        portitor_dataplane::push::Sent::Cut => {
            // the push is over: a later start again may send again. (A
            // lost lease is not ours to end: this ends nothing then.)
            lease.release();
            return;
        }
    };
    provider.push_finished(&pid, failure, lease).await;
}

/// `POST /transfers/{providerPid}/suspension`.
pub(crate) async fn suspension(
    State(provider): Provider,
    Extension(caller): Extension<Caller>,
    Path(pid): Path<String>,
    body: Body,
) -> Response {
    let msg: TransferSuspensionMessage =
        match provider.read(body, "TransferSuspensionMessage", &pid) {
            Ok(m) => m,
            Err(refused) => return bad_request(*refused),
        };
    let ids = (msg.provider_pid.as_str(), msg.consumer_pid.as_str());
    let handled = provider.service.suspend(&pid, ids, &caller.id);
    provider.finish(handled, StatusCode::OK)
}

/// `POST /transfers/{providerPid}/completion`.
pub(crate) async fn completion(
    State(provider): Provider,
    Extension(caller): Extension<Caller>,
    Path(pid): Path<String>,
    body: Body,
) -> Response {
    let msg: TransferCompletionMessage =
        match provider.read(body, "TransferCompletionMessage", &pid) {
            Ok(m) => m,
            Err(refused) => return bad_request(*refused),
        };
    let ids = (msg.provider_pid.as_str(), msg.consumer_pid.as_str());
    let handled = provider.service.complete(&pid, ids, &caller.id);
    provider.finish(handled, StatusCode::OK)
}

/// `POST /transfers/{providerPid}/termination`.
pub(crate) async fn termination(
    State(provider): Provider,
    Extension(caller): Extension<Caller>,
    Path(pid): Path<String>,
    body: Body,
) -> Response {
    let msg: TransferTerminationMessage =
        match provider.read(body, "TransferTerminationMessage", &pid) {
            Ok(m) => m,
            Err(refused) => return bad_request(*refused),
        };
    let handled = provider.service.terminate(&pid, &msg, &caller.id);
    if handled.is_ok() {
        log_termination_without_membership(&caller, &pid);
    }
    provider.finish(handled, StatusCode::OK)
}

/// One WARN line when a transfer termination was accepted from a caller
/// whose token is valid but whose credentials did not pass (TD-47; ADR
/// 0016, amended in 1.1): on the provider's side and on the consumer's
/// callback. `process` is our process id of the transfer. Nothing for a
/// caller that is a member.
pub(crate) fn log_termination_without_membership(caller: &Caller, process: &str) {
    if let Some(reason) = caller.without_membership() {
        tracing::warn!(
            %process,
            caller = %caller.id,
            %reason,
            "DSP termination accepted from a partner without membership"
        );
    }
}

/// The reason of the termination sent when a consumer's membership no
/// longer holds (ADR 0027, section 7.2). Fixed: the detail is in our log.
pub(crate) const MEMBERSHIP_ENDED: &str = "the consumer's membership no longer holds";

/// Ends transfers for the data plane's membership gate
/// ([`crate::flow_membership::MembershipGate`]) as the provider's own
/// termination. It holds a weak pointer, because the provider holds the
/// data plane, which holds the gate: a strong one would keep all three
/// alive forever.
pub(crate) struct EndsThroughProvider(pub(crate) Weak<TransferProvider>);

impl EndsTransfers for EndsThroughProvider {
    // the termination goes to the consumer: a fixed reason, not
    // `_reason`. The check's own text may name a status list or an
    // address inside our network; the gate has logged it
    // (`MembershipGate::end_transfer`)
    fn end_transfer(&self, provider_pid: &str, _reason: &str) {
        let Some(provider) = self.0.upgrade() else {
            return;
        };
        match provider.terminate_own(provider_pid, MEMBERSHIP_ENDED) {
            Ok(_) => {}
            // another call is changing the transfer (TD-48): tried again
            // in the background; access is refused meanwhile by the gate
            Err(failure) if failure.is_busy() => {
                let Ok(runtime) = tokio::runtime::Handle::try_current() else {
                    return;
                };
                let pid = provider_pid.to_owned();
                runtime.spawn(async move {
                    let ended = retry_while_busy::<_, Box<Failure>>(
                        |failure| failure.is_busy(),
                        || provider.terminate_own(&pid, MEMBERSHIP_ENDED),
                    )
                    .await;
                    if let Err(failure) = ended {
                        tracing::info!(transfer = %pid, failure = ?failure, "transfer not ended again");
                    }
                });
            }
            // a second request after the first ended it
            Err(failure) => {
                tracing::info!(transfer = %provider_pid, failure = ?failure, "transfer not ended again");
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The consumer's answer to a state query.
    fn state(provider_pid: &str, consumer_pid: &str, state: TransferState) -> Value {
        serde_json::to_value(TransferProcess::new(provider_pid, consumer_pid, state)).unwrap()
    }

    /// TD-61: the consumer's state counts as proof that our message
    /// arrived only for the same transfer: the state the message leads
    /// to, with both its ids.
    #[test]
    fn a_state_of_another_transfer_is_no_proof_of_delivery() {
        let sent = json!({
            "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
            "@type": "TransferStartMessage",
            "providerPid": "p",
            "consumerPid": "c"
        });
        let started = TransferState::Started;
        assert!(sent_message_reached(
            state("p", "c", started),
            started,
            &sent
        ));
        // another state of the same transfer
        let requested = state("p", "c", TransferState::Requested);
        assert!(!sent_message_reached(requested, started, &sent));
        // the same state, of another provider process
        let other_provider = state("p-other", "c", started);
        assert!(!sent_message_reached(other_provider, started, &sent));
        // the same state, of another consumer process
        let other_consumer = state("p", "c-other", started);
        assert!(!sent_message_reached(other_consumer, started, &sent));
    }
}
