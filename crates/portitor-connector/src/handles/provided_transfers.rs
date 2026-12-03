// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Transfers as provider, for the management API (ADR 0027, section
//! 7.1), and the sweep of data plane steps left over (TD-48).

use std::sync::Arc;
use std::time::Duration;

use portitor_dsp::transfer::provider::{Failure as TransferFailure, OwnStep, Transfer};

use crate::transfer::TransferProvider;

/// Reads and steps the transfers this connector runs as provider. Data
/// flows change at once; the DSP messages are sent in the background.
#[derive(Clone)]
pub struct ProvidedTransfers {
    provider: Arc<TransferProvider>,
}

impl std::fmt::Debug for ProvidedTransfers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProvidedTransfers")
    }
}

impl ProvidedTransfers {
    pub(crate) fn new(provider: Arc<TransferProvider>) -> Self {
        Self { provider }
    }

    /// The transfer `provider_pid`.
    ///
    /// # Errors
    ///
    /// Unknown transfer, or the store failed.
    pub fn get(&self, provider_pid: &str) -> Result<Transfer, Box<TransferFailure>> {
        self.provider.transfer(provider_pid)
    }

    /// Up to `limit` transfers after `after`, in provider pid order.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn list(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Transfer>, Box<TransferFailure>> {
        self.provider.list(after, limit)
    }

    /// Ends transfer `provider_pid`: its data flow is terminated at once,
    /// which cuts the downloads that run, and the DSP termination is sent
    /// in the background (ADR 0027, section 7.1).
    ///
    /// # Errors
    ///
    /// Unknown or ended transfer, data plane or store failure.
    pub fn terminate(&self, provider_pid: &str) -> Result<Transfer, Box<TransferFailure>> {
        self.provider
            .terminate_own(provider_pid, "terminated by the provider")
    }

    /// Suspends, starts again or completes transfer `provider_pid`
    /// (TD-11): its data flow changes at once, and the DSP message is sent
    /// in the background.
    ///
    /// # Errors
    ///
    /// Unknown transfer, a step its state does not allow, a message still
    /// on its way, another call changing it, data plane or store failure.
    pub fn act(&self, provider_pid: &str, step: OwnStep) -> Result<Transfer, Box<TransferFailure>> {
        self.provider.act_own(provider_pid, step)
    }

    /// Starts the sweep, every `every` in the background: it runs the data
    /// plane steps that a process (this one or another one sharing the
    /// database) left recorded once their lease has ended, and sends the
    /// messages that waited for them (TD-48). The binary uses
    /// [`TRANSFER_SWEEP_EVERY`](crate::TRANSFER_SWEEP_EVERY). Must be
    /// called inside the Tokio runtime; aborting the handle stops it.
    #[must_use]
    pub fn schedule_sweep(&self, every: Duration) -> tokio::task::JoinHandle<()> {
        self.provider.schedule_sweep(every)
    }
}
