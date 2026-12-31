// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The dataset harvest (ADR 0020), for the binary, the readiness check
//! and the management API.

use std::sync::Arc;
use std::time::Duration;

use portitor_runtime::leases::Leases;

use crate::Config;
use crate::bundle_harvest::BundleListener;
use crate::harvest::{DatasetHarvester, HarvestJob, JobWithErrors, StoreError};

/// Schedules the dataset harvest and reads its jobs.
#[derive(Clone)]
pub struct Harvest {
    harvester: Arc<DatasetHarvester>,
    /// The leases of this process (ADR 0029, decision 6): one harvest per
    /// interval between the processes that share the database.
    leases: Leases,
}

impl std::fmt::Debug for Harvest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Harvest")
    }
}

impl Harvest {
    pub(crate) fn new(harvester: Arc<DatasetHarvester>, leases: Leases) -> Self {
        Self { harvester, leases }
    }

    /// Runs a dataset harvest every `every`, in the background, the first
    /// one `every` after now (the start run is done by
    /// [`build`](crate::build)). A zero `every` means no schedule (`None`).
    /// Processes that share the database run one harvest per interval
    /// between them (TD-56). Must be called inside the Tokio runtime.
    #[must_use]
    pub fn schedule(&self, every: Duration) -> Option<tokio::task::JoinHandle<()>> {
        self.harvester.schedule(every, &self.leases)
    }

    /// With a datasets URL in `config`: tries a failed start run again, in
    /// the background, until the URL was read
    /// ([`DatasetHarvester::retry_failed_start`]); whether that is needed.
    /// A file that cannot be read needs the operator, and waits for the
    /// next interval. Must be called inside the Tokio runtime.
    ///
    /// # Errors
    ///
    /// The stored datasets cannot be read.
    pub fn retry_failed_start(&self, config: &Config) -> Result<bool, StoreError> {
        if config.datasets_url.is_none() {
            return Ok(false);
        }
        Ok(self.harvester.retry_failed_start()?.is_some())
    }

    /// The dataset harvester, told by the bundle harvester about its runs
    /// and new rules.
    #[must_use]
    pub fn bundle_listener(&self) -> Arc<dyn BundleListener> {
        Arc::clone(&self.harvester) as _
    }

    /// Whether the start harvest ran ([`build`](crate::build) runs it):
    /// readiness, ADR 0023.
    #[must_use]
    pub fn started(&self) -> bool {
        self.harvester.started()
    }

    /// How many datasets are in the catalog now.
    ///
    /// # Errors
    ///
    /// The stored datasets cannot be read.
    pub fn catalog_size(&self) -> Result<usize, StoreError> {
        self.harvester.catalog().active_count()
    }

    /// Up to `limit` harvest jobs older than job `before` (all when
    /// `None`), newest first.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn jobs(&self, before: Option<u64>, limit: usize) -> Result<Vec<HarvestJob>, StoreError> {
        self.harvester.store().jobs(before, limit)
    }

    /// One harvest job with its entry errors.
    ///
    /// # Errors
    ///
    /// The store failed.
    pub fn job(&self, id: u64) -> Result<Option<JobWithErrors>, StoreError> {
        self.harvester.store().job(id)
    }
}
