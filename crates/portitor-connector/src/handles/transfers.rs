// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Transfers as consumer, for the management API, and the routes that
//! receive a push.

use std::sync::Arc;

use axum::Router;
use portitor_dsp::transfer::consumer::{ConsumerTransfer, ConsumerTransferDecision};
use portitor_dsp::transfer::provider::Failure as TransferFailure;

use crate::consumer_transfer::TransferConsumer;

/// Requests, reads and steps our transfers as consumer. The messages are
/// sent in the background.
#[derive(Clone)]
pub struct Transfers {
    consumer: Arc<TransferConsumer>,
    /// The routes that receive push transfers (`receiving.rs`).
    receiving: Router,
}

impl std::fmt::Debug for Transfers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Transfers")
    }
}

impl Transfers {
    pub(crate) fn new(consumer: Arc<TransferConsumer>, receiving: Router) -> Self {
        Self {
            consumer,
            receiving,
        }
    }

    /// Requests a transfer under `agreement_id`, an agreement of one of
    /// our finalized negotiations, in `format` (for example
    /// `HttpData-PULL`), from the provider that granted it. Returns the new
    /// transfer in state `REQUESTED`; the request is sent in the
    /// background.
    ///
    /// # Errors
    ///
    /// We hold no such agreement, the format is empty, or the store failed.
    pub fn request(
        &self,
        agreement_id: &str,
        format: &str,
    ) -> Result<ConsumerTransfer, Box<TransferFailure>> {
        self.consumer.request(agreement_id, format)
    }

    /// The transfer with this consumer pid.
    ///
    /// # Errors
    ///
    /// Unknown transfer, or the store failed.
    pub fn get(&self, consumer_pid: &str) -> Result<ConsumerTransfer, Box<TransferFailure>> {
        self.consumer.transfer(consumer_pid)
    }

    /// Up to `limit` transfers (at most 100) after the consumer pid
    /// `after`, in consumer pid order.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn list(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ConsumerTransfer>, Box<TransferFailure>> {
        self.consumer.list(after, limit)
    }

    /// Takes our own step on a transfer: suspend, start again, complete or
    /// terminate. The message is sent in the background.
    ///
    /// # Errors
    ///
    /// Unknown transfer, a step its state does not allow, a message still
    /// on its way, or the store failed.
    pub fn act(
        &self,
        consumer_pid: &str,
        decision: ConsumerTransferDecision,
    ) -> Result<ConsumerTransfer, Box<TransferFailure>> {
        self.consumer.act(consumer_pid, decision)
    }

    /// The object the data of push transfer `consumer_pid` went into, once
    /// some arrived (ADR 0027).
    #[must_use]
    pub fn object_key(&self, consumer_pid: &str) -> Option<String> {
        self.consumer.object_key(consumer_pid)
    }

    /// The routes that receive push transfers (`/push/{consumerPid}`,
    /// ADR 0027), when the connector has object storage and a push
    /// bucket. They are not in [`build`](crate::build)'s router: the binary
    /// serves them outside the public port's body size and time limits.
    /// [`router`](crate::router) has them.
    pub fn receiving_routes(&self) -> Router {
        self.receiving.clone()
    }
}
