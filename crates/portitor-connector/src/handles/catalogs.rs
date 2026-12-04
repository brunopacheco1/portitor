// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Reading another provider's catalog as consumer, for the management
//! API (see `catalog_reader.rs`).

use std::sync::Arc;

use crate::catalog_reader::{CatalogReader, ProviderAnswer, ReadFailure};

/// Reads the catalogs and datasets of other providers. One try; the
/// caller waits for the provider's answer.
#[derive(Clone)]
pub struct ProviderCatalogs {
    reader: Arc<CatalogReader>,
}

impl std::fmt::Debug for ProviderCatalogs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProviderCatalogs")
    }
}

impl ProviderCatalogs {
    pub(crate) fn new(reader: Arc<CatalogReader>) -> Self {
        Self { reader }
    }

    /// Reads the catalog of the provider `provider_id` (a `did:web` DID)
    /// at its DSP endpoint `provider_address`, with a token of ours that
    /// also grants `additional_scopes`.
    ///
    /// # Errors
    ///
    /// The address or the id is refused, no token could be had, or the
    /// provider gave no usable answer.
    pub async fn catalog(
        &self,
        provider_address: &str,
        provider_id: &str,
        additional_scopes: &[String],
    ) -> Result<ProviderAnswer, ReadFailure> {
        self.reader
            .catalog(provider_address, provider_id, additional_scopes)
            .await
    }

    /// Reads the dataset `dataset_id` from the provider `provider_id` at
    /// its DSP endpoint `provider_address`, as [`ProviderCatalogs::catalog`]
    /// reads the catalog.
    ///
    /// # Errors
    ///
    /// As [`ProviderCatalogs::catalog`].
    pub async fn dataset(
        &self,
        provider_address: &str,
        provider_id: &str,
        dataset_id: &str,
        additional_scopes: &[String],
    ) -> Result<ProviderAnswer, ReadFailure> {
        self.reader
            .dataset(provider_address, provider_id, dataset_id, additional_scopes)
            .await
    }
}
