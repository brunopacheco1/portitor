// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The handles the binary and the management API use, one per topic
//! (TD-65). [`build`](crate::build) returns them together as a
//! [`Connector`]:
//!
//! - [`Negotiations`]: contract negotiations as consumer: start one, read
//!   them.
//! - [`Transfers`]: transfers as consumer: request one, read them, take
//!   our own steps; the routes that receive a push.
//! - [`ProvidedTransfers`]: transfers as provider: read them, take our
//!   own steps; the sweep of data plane steps left over.
//! - [`Harvest`]: the dataset harvest: its schedule, its jobs, the
//!   catalog's size.
//! - [`ProviderCatalogs`]: reading another provider's catalog.
//! - [`OutboxLoop`]: the DSP messages saved but not acknowledged, and the
//!   pushes that should run, taken up by every process (ADR 0029).
//!
//! Each handle only passes calls on to the services of the other modules
//! (`consumer.rs`, `consumer_transfer.rs`, `transfer.rs`, `harvest.rs`,
//! `catalog_reader.rs`, `negotiation.rs`); it adds no rule. Each is cheap
//! to clone: it holds `Arc`s.

use axum::extract::FromRef;

mod catalogs;
mod harvest;
mod negotiations;
mod outbox_loop;
mod provided_transfers;
mod transfers;

pub use catalogs::ProviderCatalogs;
pub use harvest::Harvest;
pub use negotiations::Negotiations;
pub use outbox_loop::OutboxLoop;
pub use provided_transfers::ProvidedTransfers;
pub use transfers::Transfers;

/// Every handle of one connector, as [`build`](crate::build) returns
/// them. The management API's router takes it as its state; each handler
/// asks for the one handle it needs (`State<Negotiations>`, through the
/// `FromRef` implementations below). Must be used inside the Tokio
/// runtime: messages are sent in the background.
#[derive(Clone)]
pub struct Connector {
    /// Negotiations as consumer.
    pub negotiations: Negotiations,
    /// Transfers as consumer.
    pub transfers: Transfers,
    /// Transfers as provider.
    pub provided_transfers: ProvidedTransfers,
    /// The dataset harvest.
    pub harvest: Harvest,
    /// Reading other providers' catalogs.
    pub provider_catalogs: ProviderCatalogs,
    /// The loop that takes up pending messages and pushes.
    pub outbox: OutboxLoop,
}

impl std::fmt::Debug for Connector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connector")
    }
}

// `FromRef` tells axum how to take one handle out of the router's state,
// the `Connector`: a handler with `State(negotiations): State<Negotiations>`
// gets a clone of `connector.negotiations` (docs/RUST-IDIOMS.md, "Web
// handlers (axum)").

impl FromRef<Connector> for Negotiations {
    fn from_ref(connector: &Connector) -> Self {
        connector.negotiations.clone()
    }
}

impl FromRef<Connector> for Transfers {
    fn from_ref(connector: &Connector) -> Self {
        connector.transfers.clone()
    }
}

impl FromRef<Connector> for ProvidedTransfers {
    fn from_ref(connector: &Connector) -> Self {
        connector.provided_transfers.clone()
    }
}

impl FromRef<Connector> for Harvest {
    fn from_ref(connector: &Connector) -> Self {
        connector.harvest.clone()
    }
}

impl FromRef<Connector> for ProviderCatalogs {
    fn from_ref(connector: &Connector) -> Self {
        connector.provider_catalogs.clone()
    }
}
