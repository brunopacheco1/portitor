// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The loop that every process runs (ADR 0029, TD-53 and TD-54): DSP
//! messages saved but not acknowledged, and pushes that should run, that
//! no process leases. The sending itself is in `outbox.rs`.

use std::sync::Arc;
use std::time::Duration;

use portitor_dsp::negotiation::provider::{Failure, StoreError};
use portitor_dsp::transfer::provider::Failure as TransferFailure;
use portitor_runtime::leases::Leases;

use crate::consumer::Consumer;
use crate::consumer_transfer::TransferConsumer;
use crate::negotiation::Provider;
use crate::transfer::TransferProvider;

/// The four senders of DSP messages (negotiations and transfers, as
/// provider and as consumer) and the leases of this process.
#[derive(Clone)]
pub struct OutboxLoop {
    negotiation_provider: Arc<Provider>,
    negotiation_consumer: Arc<Consumer>,
    transfer_provider: Arc<TransferProvider>,
    transfer_consumer: Arc<TransferConsumer>,
    /// The leases of this process (ADR 0029, decision 6).
    leases: Leases,
}

impl std::fmt::Debug for OutboxLoop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OutboxLoop")
    }
}

impl OutboxLoop {
    pub(crate) fn new(
        negotiation_provider: Arc<Provider>,
        negotiation_consumer: Arc<Consumer>,
        transfer_provider: Arc<TransferProvider>,
        transfer_consumer: Arc<TransferConsumer>,
        leases: Leases,
    ) -> Self {
        Self {
            negotiation_provider,
            negotiation_consumer,
            transfer_provider,
            transfer_consumer,
            leases,
        }
    }

    /// One round of the loop of [`OutboxLoop::schedule`], now: sends in
    /// the background every message that was saved but not acknowledged
    /// and that no process leases (negotiations and transfers, as provider
    /// and as consumer), and starts the pushes that should run and that no
    /// process sends. The binary calls it once at start, before the loop.
    /// Returns how many messages it took up.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn resume(&self) -> Result<usize, Box<Failure>> {
        let transfers = self
            .transfer_provider
            .resume()
            .map_err(transfer_failure_as_store_failure)?;
        let consumer_transfers = self
            .transfer_consumer
            .resume()
            .map_err(transfer_failure_as_store_failure)?;
        let negotiations = self.negotiation_provider.resume()?;
        let consumer_negotiations = self.negotiation_consumer.resume()?;
        Ok(negotiations + consumer_negotiations + transfers + consumer_transfers)
    }

    /// Runs [`OutboxLoop::resume`] every `every` (the binary:
    /// [`OUTBOX_LOOP_EVERY`](crate::OUTBOX_LOOP_EVERY)) in the background,
    /// the first round `every` after now, until the process stops (ADR
    /// 0029, TD-53 and TD-54). So the messages and pushes of a process
    /// that stopped are taken over once their leases have ended, without
    /// waiting for a restart. A round that fails is logged; the next one
    /// tries again. Must be called inside the Tokio runtime; aborting the
    /// handle stops it.
    #[must_use]
    pub fn schedule(&self, every: Duration) -> tokio::task::JoinHandle<()> {
        let outbox = self.clone();
        // one round; `spawn_every` runs it on the timer, supervised
        let round = move || {
            let outbox = outbox.clone();
            async move {
                match outbox.resume() {
                    Ok(0) => {}
                    Ok(count) => tracing::info!(count, "pending messages taken up"),
                    Err(failure) => {
                        tracing::error!(?failure, "cannot read pending messages");
                    }
                }
                outbox.leases.forget_old();
            }
        };
        portitor_runtime::panics::spawn_every("outbox_loop", every, round)
    }
}

/// A transfer's failure, reported as a negotiation store failure: the
/// transfers and the negotiations are in the same database.
// its shape is that of `map_err` here: it takes the transfer's `Box` as
// it comes, and `resume` returns a `Box`
#[allow(clippy::needless_pass_by_value, clippy::unnecessary_box_returns)]
fn transfer_failure_as_store_failure(failure: Box<TransferFailure>) -> Box<Failure> {
    Box::new(Failure::Store(StoreError(format!("{failure:?}"))))
}
