// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Contract negotiations as consumer, for the management API.

use std::sync::Arc;

use portitor_dsp::Offer;
use portitor_dsp::negotiation::consumer::ConsumerNegotiation;
use portitor_dsp::negotiation::provider::Failure;

use crate::consumer::Consumer;

/// Starts and reads our contract negotiations as consumer. The messages
/// are sent in the background.
#[derive(Clone)]
pub struct Negotiations {
    consumer: Arc<Consumer>,
}

impl std::fmt::Debug for Negotiations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Negotiations")
    }
}

impl Negotiations {
    pub(crate) fn new(consumer: Arc<Consumer>) -> Self {
        Self { consumer }
    }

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
        offer: Offer,
    ) -> Result<ConsumerNegotiation, Box<Failure>> {
        self.consumer.start(provider_address, provider_id, offer)
    }

    /// The negotiation with this consumer pid.
    ///
    /// # Errors
    ///
    /// Unknown negotiation, or the store failed.
    pub fn get(&self, consumer_pid: &str) -> Result<ConsumerNegotiation, Box<Failure>> {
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
    ) -> Result<Vec<ConsumerNegotiation>, Box<Failure>> {
        self.consumer.list(after, limit)
    }
}
