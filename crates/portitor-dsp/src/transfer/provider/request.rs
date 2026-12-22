// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! A new transfer request (DSP 2025-1, "Transfer Request Message"): the
//! agreement it names, with a finalization still on its way settled
//! first (ADR 0007), the checks of the request, a repeated request
//! answered again (TD-60), and the new transfer saved.

use crate::negotiation::provider::finalization_proved;
use crate::negotiation::{Agreement, NegotiationState};
use crate::policy::CallerCredentials;
use crate::process::WRITE_ATTEMPTS;

use super::{
    Agreements, CatalogDatasets, DataFlows, Environment, Failure, Handled, NO_FINALIZED_AGREEMENT,
    NOT_ALLOWED_NOW, Role, Transfer, TransferAdapters, TransferRequestMessage, TransferService,
    TransferStore, Transition, ack, bad, check_push_address, is_push_format, next_state,
    ready_to_send,
};

impl<A: TransferAdapters> TransferService<A> {
    /// The agreement `agreement_id` that a transfer request of `caller`
    /// would be checked against: finalized, or with its finalization
    /// event still on its way (TD-44), and `caller` is its assignee. The
    /// adapter derives from it the credentials to ask for before
    /// [`TransferService::request`] (ADR 0019).
    ///
    /// It only reads: `caller` is proven by its token, but not yet known
    /// to be a member (ADR 0045). [`TransferService::request`] looks the
    /// agreement up again, and settles its finalization.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn agreement_to_check(
        &self,
        agreement_id: &str,
        caller: &str,
    ) -> Result<Option<Agreement>, Failure> {
        let finalized = self
            .agreements
            .finalized(agreement_id)
            .map_err(Failure::Store)?;
        if let Some(agreement) = finalized {
            // another consumer's agreement looks like a missing one
            return Ok(Some(agreement).filter(|a| a.assignee == caller));
        }
        let found = self
            .agreements
            .negotiation_of(agreement_id)
            .map_err(Failure::Store)?;
        let Some(negotiation) = found else {
            return Ok(None);
        };
        // the same conditions as `settle_finalization_on_its_way`
        let settles = negotiation.state == NegotiationState::Finalized
            || finalization_proved(&negotiation).is_some();
        if negotiation.counter_party != caller || !settles {
            return Ok(None);
        }
        Ok(negotiation
            .agreement
            .filter(|a| a.id == agreement_id && a.assignee == caller))
    }

    /// The finalized agreement `agreement_id`, if `caller` is its
    /// assignee, for [`TransferService::request`].
    ///
    /// An agreement whose finalization event is still on its way to
    /// `caller` counts too, and its negotiation is recorded as
    /// `FINALIZED` by this call: see
    /// [`TransferService::settle_finalization_on_its_way`].
    ///
    /// # Errors
    ///
    /// The store failed, or the negotiation kept changing.
    fn agreement_settling_finalization(
        &self,
        agreement_id: &str,
        caller: &str,
    ) -> Result<Option<Agreement>, Failure> {
        let finalized = self
            .agreements
            .finalized(agreement_id)
            .map_err(Failure::Store)?;
        match finalized {
            // another consumer's agreement looks like a missing one
            Some(agreement) => Ok(Some(agreement).filter(|a| a.assignee == caller)),
            None => self.settle_finalization_on_its_way(agreement_id, caller),
        }
    }

    /// Settles a finalization that is on its way (ADR 0007, amended in
    /// 0.13). The provider records `FINALIZED` only when the consumer
    /// acknowledged the finalization event; the consumer records it on
    /// receipt, a moment earlier, and may ask for a transfer at once
    /// (TD-44). So when `caller`, the consumer of the negotiation that
    /// made `agreement_id`, names that agreement while our finalization
    /// event is pending, the consumer acts on the agreement after
    /// verifying it, and that is taken as enough: the negotiation is
    /// written as `FINALIZED` with nothing pending, and the agreement is
    /// returned. It does not prove that the event itself arrived: the
    /// consumer knows the agreement's id from the agreement message.
    ///
    /// Returns `None`, and writes nothing, when there is no such
    /// agreement, when `caller` is not its consumer and its assignee
    /// (both checked before anything is written, ADR 0013), or when the
    /// negotiation is in any other state (for example `AGREED`, or
    /// `TERMINATED`).
    ///
    /// No lock and no wait: the write compares the negotiation's
    /// `version`. If another write came first (a second transfer request,
    /// or the acknowledgement itself), the negotiation is read again; it
    /// is then usually `FINALIZED` already.
    fn settle_finalization_on_its_way(
        &self,
        agreement_id: &str,
        caller: &str,
    ) -> Result<Option<Agreement>, Failure> {
        for _ in 0..WRITE_ATTEMPTS {
            let found = self
                .agreements
                .negotiation_of(agreement_id)
                .map_err(Failure::Store)?;
            let Some(negotiation) = found else {
                return Ok(None);
            };
            if negotiation.counter_party != caller {
                return Ok(None);
            }
            let agreement = negotiation
                .agreement
                .clone()
                .filter(|a| a.id == agreement_id && a.assignee == caller);
            // not the agreement's assignee: nothing is written
            let Some(agreement) = agreement else {
                return Ok(None);
            };
            if negotiation.state == NegotiationState::Finalized {
                // another write settled it since `finalized` was read
                return Ok(Some(agreement));
            }
            let Some(mut proved) = finalization_proved(&negotiation) else {
                return Ok(None);
            };
            let expected = negotiation.version;
            proved.version = expected.wrapping_add(1);
            if self
                .agreements
                .replace_negotiation_if(&proved, expected)
                .map_err(Failure::Store)?
            {
                return Ok(Some(agreement));
            }
        }
        Err(bad(
            "",
            "",
            "the negotiation keeps changing concurrently; retry",
        ))
    }

    /// `POST /transfers/request`: checks the request against the agreement
    /// (ADR 0013), whose permissions must hold now for a caller with
    /// `credentials`, its verified credentials (ADR 0019), saves the new
    /// transfer and, if the decider says so, starts it.
    ///
    /// A request that the same caller sends again with the same
    /// `consumerPid` starts nothing: the answer is the transfer it already
    /// has (DSP 2025-1, "Transfer Request Message": "Providers SHOULD
    /// implement idempotent behavior for Transfer Request Messages based
    /// on the value of `consumerPid`"; ADR 0013, amended in 0.12). The
    /// request is checked first, then looked up, the order Eclipse EDC
    /// uses (`TransferProcessProtocolServiceImpl.requestedAction`). So a
    /// repeated request gets 400, not the transfer it already has, once
    /// the agreement's permissions no longer hold or the dataset is no
    /// longer offered in the asked format.
    ///
    /// # Errors
    ///
    /// The request breaks a rule of ADR 0013, it uses the `consumerPid` of
    /// the caller's earlier request with other content, or the store
    /// failed.
    pub fn request(
        &self,
        msg: &TransferRequestMessage,
        caller: &str,
        credentials: &CallerCredentials,
    ) -> Handled {
        let cpid = msg.consumer_pid.as_str();
        let agreement = self.check_request(msg, caller, credentials)?;
        if let Some(existing) = self.requested_before(caller, cpid)? {
            return answer_again(&existing, msg);
        }
        let state = next_state(None, Transition::Request, Role::Consumer)
            .map_err(|e| bad("", cpid, &e.to_string()))?;
        let mut transfer = Transfer {
            provider_pid: self.env.new_id(),
            consumer_pid: msg.consumer_pid.clone(),
            state,
            callback_address: msg.callback_address.clone(),
            counter_party: caller.to_owned(),
            agreement_id: agreement.id,
            dataset_id: agreement.target,
            format: msg.format.clone(),
            // checked: only a push transfer has one
            data_address: msg.data_address.clone(),
            pending: None,
            flow_step: None,
            state_before_step: None,
            lease: None,
            version: 0,
            termination: None,
            times: None,
        };
        self.decide_next(&mut transfer);
        self.save_new(&transfer, msg)
    }

    /// Saves the new `transfer` that the request `msg` asked for, then
    /// starts its data flow if the decider said so, and returns the
    /// answer. A transfer that is not saved starts nothing.
    fn save_new(&self, transfer: &Transfer, msg: &TransferRequestMessage) -> Handled {
        let Some(current) = self.insert_then_run_step(transfer)? else {
            // a copy of this request was saved while this one was being
            // checked: answer with the transfer that was saved
            let (caller, cpid) = (&transfer.counter_party, &transfer.consumer_pid);
            return match self.requested_before(caller, cpid)? {
                Some(existing) => answer_again(&existing, msg),
                None => Err(bad("", cpid, "the request was sent twice; retry")),
            };
        };
        Ok((ack(transfer), ready_to_send(&current)))
    }

    /// The transfer `caller` already asked for with `consumer_pid`, if
    /// any. Only the caller's own transfers are searched, so another
    /// participant that uses the same `consumerPid` finds nothing.
    fn requested_before(
        &self,
        caller: &str,
        consumer_pid: &str,
    ) -> Result<Option<Transfer>, Failure> {
        self.store
            .requested(caller, consumer_pid)
            .map_err(Failure::Store)
    }

    /// The rules of ADR 0013 for a new request. Returns the agreement.
    fn check_request(
        &self,
        msg: &TransferRequestMessage,
        caller: &str,
        credentials: &CallerCredentials,
    ) -> Result<Agreement, Failure> {
        let cpid = msg.consumer_pid.as_str();
        if msg.callback_address.is_empty() {
            return Err(bad("", cpid, "callbackAddress is required"));
        }
        // looked up before the other rules: a finalization on its way is
        // settled also when the request is then refused for another reason
        // (ADR 0007, amended in 0.13)
        let held = self.agreement_settling_finalization(&msg.agreement_id, caller);
        // DSP 2025-1, "Transfer Request Message": the dataAddress "MUST
        // only be provided if the format REQUIRES a push transfer"
        match (&msg.data_address, is_push_format(&msg.format)) {
            (Some(address), true) => {
                check_push_address(address).map_err(|reason| bad("", cpid, &reason))?;
            }
            (None, true) => {
                return Err(bad("", cpid, "a push transfer request has a dataAddress"));
            }
            (Some(_), false) => {
                return Err(bad(
                    "",
                    cpid,
                    "only a push transfer request has a dataAddress",
                ));
            }
            (None, false) => {}
        }
        // an unknown agreement and another consumer's agreement get the
        // same answer, so a caller cannot learn which agreement ids exist
        let agreement = held?.ok_or_else(|| bad("", cpid, NO_FINALIZED_AGREEMENT))?;
        // checked again at each new transfer, with the credentials of this
        // request: a credential revoked since the agreement stops it
        crate::policy::permissions_hold(&agreement, &self.env.now(), credentials)
            .map_err(|e| bad("", cpid, &format!("{NOT_ALLOWED_NOW}{e}")))?;
        // the agreement is a contract: a dataset withdrawn from the
        // catalog since stays available to it (ADR 0020)
        let dataset = self
            .catalog
            .get_for_agreement(&agreement.target)
            .map_err(Failure::Store)?;
        let offered =
            dataset.is_some_and(|d| d.distribution.iter().any(|x| x.format == msg.format));
        if !offered {
            return Err(bad("", cpid, "the dataset is not offered in this format"));
        }
        let supported = self
            .flows
            .supports(&agreement.target, &msg.format)
            .map_err(Failure::DataPlane)?;
        if !supported {
            return Err(bad(
                "",
                cpid,
                "this connector cannot transfer this dataset in this format",
            ));
        }
        Ok(agreement)
    }
}

/// The answer to a `TransferRequestMessage` that the consumer of
/// `existing` sent again with the same `consumerPid`: the transfer as it
/// is now, and nothing to send. No new data flow and no new token: the
/// start message of the first request carries the only one.
///
/// DSP 2025-1 does not say what to answer when the second request is not
/// the first one again. Eclipse EDC answers with the existing transfer
/// whatever the message holds. Portitor refuses it (HTTP 400) when the
/// agreement, the format or the callback address differ, as it refuses
/// other mismatched ids: the consumer would otherwise take the answer for
/// a transfer it did not ask for.
pub(super) fn answer_again(existing: &Transfer, msg: &TransferRequestMessage) -> Handled {
    let same_request = existing.agreement_id == msg.agreement_id
        && existing.format == msg.format
        && existing.callback_address == msg.callback_address
        && (existing.data_address.is_none() || existing.data_address == msg.data_address);
    if !same_request {
        return Err(bad(
            "",
            &msg.consumer_pid,
            "consumerPid is already used by another transfer request of this consumer",
        ));
    }
    Ok((ack(existing), None))
}
