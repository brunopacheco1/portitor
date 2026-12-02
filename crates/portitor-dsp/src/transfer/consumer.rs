// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The consumer side of the transfer process (domain, ADR 0014). Same
//! shape as the consumer side of negotiation: transfers are read and
//! written through the [`ConsumerTransferStore`] port, the
//! [`ConsumerTransferDecider`] port says what to do next, and a message for
//! the provider is returned as an [`Outgoing`] value. The adapter sends it
//! and reports the acknowledgement with [`ConsumerTransferService::delivered`];
//! only then does the state change.
//!
//! The consumer keeps its transfer from the moment it sends its request,
//! in state `REQUESTED` without a provider process id: the provider may
//! send its start message before its acknowledgement reaches us.
//!
//! The provider's start message carries the data address: where to fetch
//! the data and the access token. It is kept while the transfer can still
//! be used (STARTED or SUSPENDED) and dropped when the transfer ends, so an
//! ended transfer keeps no token.
//!
//! A push transfer (`HttpData-PUSH`, ADR 0027) goes the other way: our
//! request carries our own data address, where the provider sends the
//! data, and the provider's start message carries none. The adapter makes
//! that address and its token ([`ConsumerTransferService::start_push`]).
//!
//! As everywhere (ADR 0007): a message is saved as `pending` before it is
//! sent, a provider message that fits only the state our pending message
//! leads to proves that message arrived, and every write compares the
//! transfer's `version`. These steps are the shared core in
//! [`crate::process`].

use crate::Context;
use crate::process::{self, Lookup, Message, Record, Records, Refused, Write};

pub use super::provider::Failure;
use super::{
    DataAddress, Role, StoredTimes, Termination, TransferCompletionMessage,
    TransferCompletionMessageType, TransferError, TransferProcess, TransferRequestMessage,
    TransferRequestMessageType, TransferStartMessage, TransferStartMessageType, TransferState,
    TransferSuspensionMessage, TransferSuspensionMessageType, TransferTerminationMessage,
    TransferTerminationMessageType, Transition, TransitionError, is_push_format, next_state,
};
pub use crate::process::{Environment, StoreError};

/// One transfer as the consumer keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerTransfer {
    /// The consumer's process id (chosen here).
    pub consumer_pid: String,
    /// The provider's process id, once the provider has answered.
    pub provider_pid: Option<String>,
    /// The current state.
    pub state: TransferState,
    /// The provider's DSP endpoint URL (messages to the provider go here).
    pub provider_address: String,
    /// The provider's participant id.
    pub provider_id: String,
    /// The agreement the transfer is made under.
    pub agreement_id: String,
    /// The format asked for, for example `HttpData-PULL`.
    pub format: String,
    /// Where to fetch the data, with the access token: from the provider's
    /// latest start message; `None` before the start and once ended.
    pub data_address: Option<DataAddress>,
    /// Our message on its way to the provider, saved before it is sent.
    pub pending: Option<Outgoing>,
    /// Changes on every write; writes compare it (optimistic locking).
    pub version: u64,
    /// Why it ended, once a termination was sent (and acknowledged, or
    /// given up on) or received, or the request was not taken (TD-81).
    pub termination: Option<Termination>,
    /// When it was stored and last written; set by the store only.
    pub times: Option<StoredTimes>,
}

impl ConsumerTransfer {
    fn ack(&self) -> TransferProcess {
        TransferProcess::new(
            self.provider_pid.as_deref().unwrap_or_default(),
            &self.consumer_pid,
            self.state,
        )
    }
}

impl Record for ConsumerTransfer {
    type State = TransferState;
    type Outgoing = Outgoing;
    const PARTY: Role = Role::Consumer;

    fn parts(&self) -> (TransferState, Option<&Outgoing>, u64) {
        (self.state, self.pending.as_ref(), self.version)
    }
    fn parts_mut(&mut self) -> (&mut TransferState, &mut Option<Outgoing>, &mut u64) {
        (&mut self.state, &mut self.pending, &mut self.version)
    }
    /// The shared step, and the consumer keeps the termination it sent
    /// (TD-81).
    fn apply_sent(&mut self, sent: &Outgoing) -> Result<(), TransitionError> {
        process::apply_sent(self, sent)?;
        if sent.transition == Transition::Terminate {
            self.termination = Termination::of_sent_transfer(&sent.body, Role::Consumer);
        }
        Ok(())
    }
}

impl Message<Transition> for Outgoing {
    fn transition_caused(&self) -> Transition {
        self.transition
    }
    fn is_first_request(&self) -> bool {
        self.initial
    }
}

/// A message for the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    /// The transfer it belongs to.
    pub consumer_pid: String,
    /// Where to POST it.
    pub url: String,
    /// The message.
    pub body: serde_json::Value,
    /// The transition it causes once acknowledged.
    pub transition: Transition,
    /// The state after that transition.
    pub to: TransferState,
    /// Where the provider reports its state for this transfer (`GET`), to
    /// check whether a message it refused had arrived before. Empty for
    /// the request (no provider pid yet).
    pub status_url: String,
    /// The request; its acknowledgement carries the provider pid.
    pub initial: bool,
    /// The provider's participant id (its DID): who the message is for,
    /// and the audience of the token it is sent with (ADR 0016).
    pub counter_party: String,
}

/// Port: where the consumer keeps its transfers.
pub trait ConsumerTransferStore {
    /// One transfer by consumer process id.
    ///
    /// # Errors
    ///
    /// The store cannot be read.
    fn get(&self, consumer_pid: &str) -> Result<Option<ConsumerTransfer>, StoreError>;

    /// Adds a new transfer.
    ///
    /// # Errors
    ///
    /// The store cannot be written, or the id is taken.
    fn insert(&self, transfer: &ConsumerTransfer) -> Result<(), StoreError>;

    /// Replaces a transfer only if its stored `version` is still
    /// `expected`, atomically. Returns `false` when another write came
    /// first.
    ///
    /// # Errors
    ///
    /// The store cannot be written.
    fn replace_if(&self, transfer: &ConsumerTransfer, expected: u64) -> Result<bool, StoreError>;

    /// Every transfer with a pending message (to send again after a
    /// restart).
    ///
    /// # Errors
    ///
    /// The store cannot be read.
    fn pending(&self) -> Result<Vec<ConsumerTransfer>, StoreError>;

    /// Up to `limit` transfers in consumer pid order, after `after`.
    ///
    /// # Errors
    ///
    /// The store cannot be read.
    fn list(&self, after: Option<&str>, limit: usize) -> Result<Vec<ConsumerTransfer>, StoreError>;
}

/// What a transfer request names: the provider (its DSP endpoint and
/// participant id), the agreement and the format.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// The provider's DSP endpoint URL.
    pub provider_address: &'a str,
    /// The provider's participant id.
    pub provider_id: &'a str,
    /// The agreement the transfer is made under.
    pub agreement_id: &'a str,
    /// The format, for example `HttpData-PUSH`.
    pub format: &'a str,
}

/// The most transfers [`ConsumerTransferService::list`] returns at once.
pub const MAX_PAGE: usize = 100;

/// Who granted an agreement we hold: where to ask for the transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgreementProvider {
    /// The provider's DSP endpoint URL.
    pub address: String,
    /// The provider's participant id.
    pub id: String,
}

/// Port: the agreements the consumer holds, that is, the agreements of
/// its negotiations that reached `FINALIZED`. A transfer is requested only
/// under one of them.
pub trait HeldAgreements {
    /// The provider of agreement `agreement_id`, if we hold it.
    ///
    /// # Errors
    ///
    /// The store cannot be read.
    fn provider_of(&self, agreement_id: &str) -> Result<Option<AgreementProvider>, StoreError>;

    /// The agreement `agreement_id` itself, if we hold it. The adapter
    /// derives from its policy the scopes our transfer request grants
    /// the provider (ADR 0019).
    ///
    /// # Errors
    ///
    /// The store cannot be read.
    fn agreement(
        &self,
        agreement_id: &str,
    ) -> Result<Option<crate::negotiation::Agreement>, StoreError>;
}

/// What the consumer does next with a transfer. A step the state machine
/// does not allow in the transfer's state is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumerTransferDecision {
    /// Start a SUSPENDED transfer again.
    Start,
    /// Suspend a STARTED transfer.
    Suspend,
    /// Complete a STARTED transfer.
    Complete,
    /// End the transfer.
    Terminate,
    /// Do nothing now.
    Wait,
}

/// Port: the consumer's policy. It is asked after each provider message
/// and each time the provider acknowledges one of our messages.
pub trait ConsumerTransferDecider {
    /// The next step for `transfer`.
    fn decide(&self, transfer: &ConsumerTransfer) -> ConsumerTransferDecision;
}

/// The default policy: never act on its own. The consumer's own steps
/// come from the management API (ADR 0014).
#[derive(Debug, Clone, Copy, Default)]
pub struct OnlyWhenAsked;

impl ConsumerTransferDecider for OnlyWhenAsked {
    fn decide(&self, _: &ConsumerTransfer) -> ConsumerTransferDecision {
        ConsumerTransferDecision::Wait
    }
}

/// The acknowledgement for the HTTP response and, possibly, the next
/// message to send.
pub type Handled = Result<(TransferProcess, Option<Outgoing>), Failure>;

/// The adapters a [`ConsumerTransferService`] works with: one type for
/// each port it uses (ADR 0004), as for the negotiation
/// ([`crate::negotiation::provider::ProviderAdapters`]).
pub trait ConsumerTransferAdapters {
    /// Where transfers are kept.
    type Store: ConsumerTransferStore;
    /// What the consumer does on its own.
    type Decider: ConsumerTransferDecider;
    /// New ids and the clock.
    type Env: Environment;
}

/// The consumer side of the transfer process.
#[derive(Debug, Clone)]
pub struct ConsumerTransferService<A: ConsumerTransferAdapters> {
    store: A::Store,
    decider: A::Decider,
    env: A::Env,
    callback_address: String,
}

impl<A: ConsumerTransferAdapters> ConsumerTransferService<A> {
    /// Builds the service. Providers send their messages to
    /// `callback_address`.
    pub fn new(
        store: A::Store,
        decider: A::Decider,
        env: A::Env,
        callback_address: String,
    ) -> Self {
        Self {
            store,
            decider,
            env,
            callback_address,
        }
    }

    /// Requests a transfer under `agreement_id` in `format` from the
    /// provider at `provider_address`. Returns the new transfer and the
    /// request to send. The caller checks that the agreement is ours.
    ///
    /// # Errors
    ///
    /// An empty agreement id or format, or the store failed.
    pub fn start(
        &self,
        provider_address: &str,
        provider_id: &str,
        agreement_id: &str,
        format: &str,
    ) -> Result<(ConsumerTransfer, Outgoing), Failure> {
        let request = Request {
            provider_address,
            provider_id,
            agreement_id,
            format,
        };
        self.begin(&request, None)
    }

    /// Like [`ConsumerTransferService::start`], for a push transfer
    /// (`format` must be a push format, ADR 0027): the request carries
    /// `address_for(consumer_pid)`, our data address for the new
    /// transfer, where the provider sends the data.
    ///
    /// # Errors
    ///
    /// As [`ConsumerTransferService::start`], or `format` is not a push
    /// format.
    pub fn start_push(
        &self,
        request: &Request<'_>,
        address_for: &dyn Fn(&str) -> DataAddress,
    ) -> Result<(ConsumerTransfer, Outgoing), Failure> {
        if !is_push_format(request.format) {
            return Err(bad("", "", "not a push format"));
        }
        self.begin(request, Some(address_for))
    }

    /// The request of `start` and `start_push`.
    fn begin(
        &self,
        request: &Request<'_>,
        address_for: Option<&dyn Fn(&str) -> DataAddress>,
    ) -> Result<(ConsumerTransfer, Outgoing), Failure> {
        let Request {
            provider_address,
            provider_id,
            agreement_id,
            format,
        } = *request;
        if agreement_id.is_empty() || format.is_empty() {
            return Err(bad("", "", "agreementId and format are required"));
        }
        let state = next_state(None, Transition::Request, Role::Consumer)
            .map_err(|e| bad("", "", &e.to_string()))?;
        let mut transfer = ConsumerTransfer {
            consumer_pid: self.env.new_id(),
            provider_pid: None,
            state,
            provider_address: provider_address.trim_end_matches('/').to_owned(),
            provider_id: provider_id.to_owned(),
            agreement_id: agreement_id.to_owned(),
            format: format.to_owned(),
            data_address: None,
            pending: None,
            version: 0,
            termination: None,
            times: None,
        };
        // pull: no data address of ours (ADR 0013); push: where to send
        // the data (ADR 0027)
        let msg = TransferRequestMessage {
            context: Context::default(),
            kind: TransferRequestMessageType,
            consumer_pid: transfer.consumer_pid.clone(),
            agreement_id: transfer.agreement_id.clone(),
            format: transfer.format.clone(),
            data_address: address_for.map(|address_for| address_for(&transfer.consumer_pid)),
            callback_address: self.callback_address.clone(),
        };
        let out = Outgoing {
            consumer_pid: transfer.consumer_pid.clone(),
            url: format!("{}/transfers/request", transfer.provider_address),
            body: serde_json::to_value(&msg).unwrap_or_default(),
            transition: Transition::Request,
            // the request created the state already
            to: state,
            status_url: String::new(),
            initial: true,
            counter_party: transfer.provider_id.clone(),
        };
        transfer.pending = Some(out.clone());
        self.store.insert(&transfer).map_err(Failure::Store)?;
        Ok((transfer, out))
    }

    /// `GET <callback>/transfers/:consumerPid`.
    ///
    /// # Errors
    ///
    /// Unknown transfer or store failure.
    pub fn get(&self, consumer_pid: &str) -> Result<TransferProcess, Failure> {
        Ok(self.load(consumer_pid)?.ack())
    }

    /// Checks that `caller`, the participant proven by the request's
    /// token (ADR 0016), is the provider this transfer was requested from.
    /// Call it before handling any provider message. Another caller gets
    /// the same answer as for an unknown transfer.
    ///
    /// # Errors
    ///
    /// Unknown transfer, another provider, or store failure.
    pub fn from_provider(&self, consumer_pid: &str, caller: &str) -> Result<(), Failure> {
        let transfer = self.load(consumer_pid)?;
        if transfer.provider_id == caller {
            Ok(())
        } else {
            Err(not_found(consumer_pid))
        }
    }

    /// The transfer with this consumer pid, as stored.
    ///
    /// # Errors
    ///
    /// Unknown transfer or store failure.
    pub fn transfer(&self, consumer_pid: &str) -> Result<ConsumerTransfer, Failure> {
        self.load(consumer_pid)
    }

    /// One page of transfers in consumer pid order: up to `limit` (at most
    /// [`MAX_PAGE`]) after `after`.
    ///
    /// # Errors
    ///
    /// Store failure.
    pub fn list(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ConsumerTransfer>, Failure> {
        self.store
            .list(after, limit.clamp(1, MAX_PAGE))
            .map_err(Failure::Store)
    }

    /// `POST <callback>/transfers/:consumerPid/start`: the provider started
    /// the transfer, or started it again. A pull transfer needs the data
    /// address the first time (DSP 2025-1, "Transfer Start Message"); a
    /// start again without one keeps the address we have. A push transfer
    /// needs none, and one sent anyway is not kept: the data comes to us.
    ///
    /// # Errors
    ///
    /// Unknown transfer, mismatched ids, missing address, invalid
    /// transition, or store failure.
    pub fn started(&self, consumer_pid: &str, msg: &TransferStartMessage) -> Handled {
        self.handle(consumer_pid, |transfer| {
            check_ids(transfer, &msg.provider_pid, &msg.consumer_pid)?;
            let push = is_push_format(&transfer.format);
            if !push && msg.data_address.is_none() && transfer.data_address.is_none() {
                return Err(bad(
                    &msg.provider_pid,
                    &transfer.consumer_pid,
                    "a pull transfer starts with a dataAddress",
                ));
            }
            receive(transfer, Transition::Start)?;
            if let Some(address) = msg.data_address.as_ref().filter(|_| !push) {
                transfer.data_address = Some(address.clone());
            }
            Ok(())
        })
    }

    /// `POST <callback>/transfers/:consumerPid/suspension`, `/completion`
    /// or `/termination`: the provider's `transition`. `ids` are the
    /// provider and consumer pids the message names.
    ///
    /// # Errors
    ///
    /// Unknown transfer, mismatched ids, invalid transition, or store
    /// failure.
    pub fn provider_step(
        &self,
        consumer_pid: &str,
        ids: (&str, &str),
        transition: Transition,
    ) -> Handled {
        let (provider_pid, named_consumer) = ids;
        if matches!(transition, Transition::Request | Transition::Start) {
            return Err(bad(
                provider_pid,
                consumer_pid,
                "not a step this endpoint takes",
            ));
        }
        self.handle(consumer_pid, |transfer| {
            check_ids(transfer, provider_pid, named_consumer)?;
            receive(transfer, transition)
        })
    }

    /// `POST <callback>/transfers/:consumerPid/termination`: the provider
    /// ended the transfer. The transfer keeps the message's `code` and
    /// `reason` (TD-81; DSP 2025-1, "Transfer Termination Message").
    ///
    /// # Errors
    ///
    /// Unknown transfer, mismatched ids, a transfer that has ended, or
    /// store failure.
    pub fn terminated(&self, consumer_pid: &str, msg: &TransferTerminationMessage) -> Handled {
        let termination = Termination::of_transfer(msg, Role::Provider);
        self.handle(consumer_pid, |transfer| {
            check_ids(transfer, &msg.provider_pid, &msg.consumer_pid)?;
            receive(transfer, Transition::Terminate)?;
            transfer.termination = Some(termination.clone());
            Ok(())
        })
    }

    /// Our own step on `consumer_pid` (from the management API): suspend,
    /// start again, complete or terminate. Returns the message to send.
    ///
    /// # Errors
    ///
    /// Unknown transfer, a step the state does not allow, a message still
    /// on its way, or store failure.
    pub fn act(
        &self,
        consumer_pid: &str,
        decision: ConsumerTransferDecision,
    ) -> Result<Outgoing, Failure> {
        self.act_with_address(consumer_pid, decision, None)
    }

    /// Like [`ConsumerTransferService::act`]; a start again of a push
    /// transfer carries `address`, our data address with a new token
    /// (ADR 0027), which replaces the one the provider has.
    ///
    /// # Errors
    ///
    /// As [`ConsumerTransferService::act`].
    pub fn act_with_address(
        &self,
        consumer_pid: &str,
        decision: ConsumerTransferDecision,
        address: Option<&DataAddress>,
    ) -> Result<Outgoing, Failure> {
        let saved = process::update(self, &Lookup::own(consumer_pid), |transfer| {
            if transfer.pending.is_some() {
                return Err(bad(
                    transfer.provider_pid.as_deref().unwrap_or_default(),
                    &transfer.consumer_pid,
                    "a message for this transfer is still on its way; try again",
                ));
            }
            let out = message(
                transfer,
                decision,
                "terminated by the consumer",
                address.cloned(),
            )
            .ok_or_else(|| {
                bad(
                    transfer.provider_pid.as_deref().unwrap_or_default(),
                    &transfer.consumer_pid,
                    &format!("cannot {decision:?} a {:?} transfer", transfer.state),
                )
            })?;
            transfer.pending = Some(out);
            Ok(Write::Save)
        })?;
        saved
            .and_then(|transfer| transfer.pending)
            .ok_or_else(|| not_found(consumer_pid))
    }

    /// Records that the provider acknowledged `sent` (`ack`: its answer).
    /// The acknowledgement of the request carries the provider pid. Returns
    /// the next message, if the decider wants one.
    ///
    /// # Errors
    ///
    /// Unknown transfer, an answer without a provider pid, or store
    /// failure.
    pub fn delivered(
        &self,
        sent: &Outgoing,
        ack: Option<&serde_json::Value>,
    ) -> Result<Option<Outgoing>, Failure> {
        let saved = process::update(self, &Lookup::own(&sent.consumer_pid), |transfer| {
            if !process::is_pending(transfer, sent) {
                return Ok(Write::Skip);
            }
            if sent.initial {
                let pid = ack
                    .and_then(|a| serde_json::from_value::<TransferProcess>(a.clone()).ok())
                    .map(|a| a.provider_pid)
                    .filter(|p| !p.is_empty())
                    .ok_or_else(|| {
                        bad(
                            "",
                            &transfer.consumer_pid,
                            "the provider's answer has no providerPid",
                        )
                    })?;
                transfer.provider_pid = Some(pid);
            }
            transfer
                .apply_sent(sent)
                .map_err(|e| transition_failure(transfer, e))?;
            self.settle(transfer);
            Ok(Write::Save)
        })?;
        Ok(saved.and_then(|transfer| transfer.pending))
    }

    /// The provider did not take the request, for `reason` (it was
    /// refused, or could not be delivered): the transfer never started on
    /// the provider's side, so it ends here without a message, keeping
    /// `reason` (TD-81).
    ///
    /// # Errors
    ///
    /// Unknown transfer, or store failure.
    pub fn not_started(&self, consumer_pid: &str, reason: &str) -> Result<(), Failure> {
        process::update(self, &Lookup::own(consumer_pid), |transfer| {
            if !transfer.pending.as_ref().is_some_and(|p| p.initial) {
                return Ok(Write::Skip);
            }
            transfer.state = TransferState::Terminated;
            transfer.pending = None;
            transfer.termination = Some(Termination::not_started(reason));
            Ok(Write::Save)
        })?;
        Ok(())
    }

    /// `sent` could not be delivered: end the transfer and return the
    /// termination to send. Changes nothing if `sent` is no longer pending
    /// or the transfer has ended.
    ///
    /// # Errors
    ///
    /// Unknown transfer, or store failure.
    pub fn abort(&self, sent: &Outgoing, reason: &str) -> Result<Option<Outgoing>, Failure> {
        let saved = process::update(self, &Lookup::own(&sent.consumer_pid), |transfer| {
            if !process::can_abort(transfer, sent) {
                return Ok(Write::Skip);
            }
            let Some(out) = message(transfer, ConsumerTransferDecision::Terminate, reason, None)
            else {
                return Ok(Write::Skip);
            };
            transfer.pending = Some(out);
            Ok(Write::Save)
        })?;
        Ok(saved.and_then(|transfer| transfer.pending))
    }

    /// Transfers with a message still to send, for example after a
    /// restart.
    ///
    /// # Errors
    ///
    /// Store failure.
    pub fn pending(&self) -> Result<Vec<Outgoing>, Failure> {
        let transfers = self.store.pending().map_err(Failure::Store)?;
        Ok(process::pending_messages(transfers))
    }

    /// Applies a provider's message with `receive`, then asks the decider
    /// for the next step.
    fn handle(
        &self,
        consumer_pid: &str,
        receive: impl Fn(&mut ConsumerTransfer) -> Result<(), Failure>,
    ) -> Handled {
        let saved = process::update(self, &Lookup::own(consumer_pid), |transfer| {
            receive(transfer)?;
            self.settle(transfer);
            Ok(Write::Save)
        })?;
        let transfer = saved.ok_or_else(|| not_found(consumer_pid))?;
        Ok((transfer.ack(), transfer.pending))
    }

    /// Asks the decider for our next message, unless one is still on its
    /// way.
    fn settle(&self, transfer: &mut ConsumerTransfer) {
        if transfer.pending.is_none() {
            transfer.pending = self.next(transfer);
        }
    }

    /// The consumer's next message, as the decider says.
    fn next(&self, transfer: &ConsumerTransfer) -> Option<Outgoing> {
        if transfer.state.is_terminal() || transfer.provider_pid.is_none() {
            return None;
        }
        message(
            transfer,
            self.decider.decide(transfer),
            "terminated by the consumer",
            None,
        )
    }

    fn load(&self, consumer_pid: &str) -> Result<ConsumerTransfer, Failure> {
        // the caller is checked separately, in `from_provider`
        self.store
            .get(consumer_pid)
            .map_err(Failure::Store)?
            .ok_or_else(|| not_found(consumer_pid))
    }
}

/// How the shared core ([`process::update`]) reads and writes transfers.
/// The provider is checked separately, in `from_provider`.
impl<A: ConsumerTransferAdapters> Records for ConsumerTransferService<A> {
    type Record = ConsumerTransfer;
    type Failure = Failure;

    fn read(&self, lookup: &Lookup<'_>) -> Result<ConsumerTransfer, Failure> {
        self.store
            .get(lookup.pid)
            .map_err(Failure::Store)?
            .ok_or_else(|| not_found(lookup.pid))
    }

    fn replace_if(&self, transfer: &ConsumerTransfer, expected: u64) -> Result<bool, Failure> {
        self.store
            .replace_if(transfer, expected)
            .map_err(Failure::Store)
    }

    fn keeps_changing(&self, lookup: &Lookup<'_>) -> Failure {
        let reason = "the transfer keeps changing concurrently; retry";
        bad("", lookup.pid, reason)
    }

    fn before_write(&self, transfer: &mut ConsumerTransfer) {
        if transfer.state.is_terminal() {
            // an ended transfer keeps no token
            transfer.data_address = None;
        }
    }
}

/// The message for `decision` on `transfer`, if the state machine allows
/// it and the provider pid is known. `address`: our new data address for
/// a start again of a push transfer.
fn message(
    transfer: &ConsumerTransfer,
    decision: ConsumerTransferDecision,
    reason: &str,
    address: Option<DataAddress>,
) -> Option<Outgoing> {
    let provider_pid = transfer.provider_pid.clone()?;
    let consumer_pid = transfer.consumer_pid.clone();
    let (path, transition, body) = match decision {
        ConsumerTransferDecision::Wait => return None,
        // starting again needs no address from us in a pull transfer
        ConsumerTransferDecision::Start => (
            "start",
            Transition::Start,
            serde_json::to_value(TransferStartMessage {
                context: Context::default(),
                kind: TransferStartMessageType,
                provider_pid,
                consumer_pid,
                data_address: address,
            }),
        ),
        ConsumerTransferDecision::Suspend => (
            "suspension",
            Transition::Suspend,
            serde_json::to_value(TransferSuspensionMessage {
                context: Context::default(),
                kind: TransferSuspensionMessageType,
                provider_pid,
                consumer_pid,
                code: None,
                reason: vec![serde_json::Value::String(
                    "suspended by the consumer".to_owned(),
                )],
            }),
        ),
        ConsumerTransferDecision::Complete => (
            "completion",
            Transition::Complete,
            serde_json::to_value(TransferCompletionMessage {
                context: Context::default(),
                kind: TransferCompletionMessageType,
                provider_pid,
                consumer_pid,
            }),
        ),
        ConsumerTransferDecision::Terminate => (
            "termination",
            Transition::Terminate,
            serde_json::to_value(TransferTerminationMessage {
                context: Context::default(),
                kind: TransferTerminationMessageType,
                provider_pid,
                consumer_pid,
                code: None,
                reason: vec![serde_json::Value::String(reason.to_owned())],
            }),
        ),
    };
    let to = next_state(Some(transfer.state), transition, Role::Consumer).ok()?;
    let status_url = format!(
        "{}/transfers/{}",
        transfer.provider_address,
        transfer.provider_pid.as_deref().unwrap_or_default()
    );
    Some(Outgoing {
        consumer_pid: transfer.consumer_pid.clone(),
        url: format!("{status_url}/{path}"),
        body: body.unwrap_or_default(),
        transition,
        to,
        status_url,
        initial: false,
        counter_party: transfer.provider_id.clone(),
    })
}

/// Applies a provider's message to `transfer` with the shared core
/// ([`process::receive`]). A provider message proves our request arrived,
/// and one that fits only the state our pending message leads to proves
/// that message arrived (ADR 0007).
fn receive(transfer: &mut ConsumerTransfer, transition: Transition) -> Result<(), Failure> {
    match process::receive(transfer, transition) {
        Ok(()) => Ok(()),
        Err(Refused::Ending) => Err(bad(
            transfer.provider_pid.as_deref().unwrap_or_default(),
            &transfer.consumer_pid,
            "the consumer is ending this transfer",
        )),
        Err(Refused::NotAllowed(error)) => Err(transition_failure(transfer, error)),
    }
}

/// The message must name this transfer. The provider's first message may
/// arrive before the acknowledgement of our request; it sets the provider
/// pid.
fn check_ids(
    transfer: &mut ConsumerTransfer,
    provider_pid: &str,
    consumer_pid: &str,
) -> Result<(), Failure> {
    if consumer_pid != transfer.consumer_pid {
        return Err(bad(
            provider_pid,
            &transfer.consumer_pid,
            "consumerPid does not match the path",
        ));
    }
    match transfer.provider_pid.as_deref() {
        Some(p) if p == provider_pid => Ok(()),
        Some(_) => Err(bad(
            provider_pid,
            &transfer.consumer_pid,
            "process ids do not match",
        )),
        None if provider_pid.is_empty() => {
            Err(bad("", &transfer.consumer_pid, "providerPid is required"))
        }
        None => {
            transfer.provider_pid = Some(provider_pid.to_owned());
            Ok(())
        }
    }
}

fn transition_failure(transfer: &ConsumerTransfer, e: TransitionError) -> Failure {
    bad(
        transfer.provider_pid.as_deref().unwrap_or_default(),
        &transfer.consumer_pid,
        &e.to_string(),
    )
}

fn bad(pid: &str, cpid: &str, reason: &str) -> Failure {
    Failure::BadRequest(TransferError::new(pid, cpid, "400", reason))
}

fn not_found(cpid: &str) -> Failure {
    Failure::NotFound(TransferError::new("", cpid, "404", "no such transfer"))
}

#[cfg(test)]
mod tests;
