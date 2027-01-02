// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The connector's readiness checks (ADR 0023, section 1), served on the
//! management port by `portitor_runtime::health`. Only the connector's
//! own dependencies are checked, never another participant, so a
//! partner's outage never makes a healthy connector look broken:
//!
//! - `database`: the database answers (PostgreSQL, or the `SQLite` file);
//! - `harvest`: the start harvest ran (the catalog is loaded);
//! - `bundle`: a bundle version is in force, when a bundle is configured;
//! - `identity`: our DID document resolves and our STS signs for it (the
//!   start check, run again in the background every
//!   [`IDENTITY_REFRESH`]; see [`OwnIdentityCheck`]).
//!
//! `harvest` and `bundle` are start gates: the connector serves only after
//! the start harvest ran and, with a bundle configured, a version is in
//! force (`main.rs` stops otherwise), and neither goes back later. So
//! while the connector serves, they cannot fail; they are listed so that
//! the answer shows them, and in case the start order changes.
//!
//! Bundle files that are skipped because this version does not know
//! their role (ADR 0005, amended in 0.13) do not fail `bundle`: the
//! connector works, and failing readiness would take every connector
//! that has not upgraded out of service when the authority adds a role.
//! The answer follows EDC's `HealthStatus`, which has a text only for a
//! failed check, so the number of skipped files is not in it. It is in
//! the log (one WARN for each file), in the gauge
//! `portitor.bundle.file.skipped` and in the bundle run of the job log.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use portitor_runtime::database::{Database, Executor as _};
use portitor_runtime::health::{HealthChecks, blocking, sqlite_file_answers};
use portitor_runtime::values;
pub use portitor_verifier::own_identity::{
    IDENTITY_FAILURES_TO_FAIL, IDENTITY_REFRESH, IDENTITY_TIMEOUT, OwnIdentityCheck,
};

use crate::Harvest;
use crate::bundle_harvest::BundleHarvester;

/// What the connector's readiness checks look at.
#[derive(Debug)]
pub struct Dependencies {
    /// The database the stores are on.
    pub database: Arc<Database>,
    /// Its `SQLite` file (`PORTITOR_DB_FILE`), or `None` for PostgreSQL
    /// (and in tests, for an in-memory `SQLite` database).
    pub db_file: Option<PathBuf>,
    /// The harvest, which knows whether its start run ran.
    pub harvest: Harvest,
    /// The bundle harvester, when a bundle is configured.
    pub bundle: Option<Arc<BundleHarvester>>,
    /// The identity check, when DCP is configured (always, except in the
    /// TCK build without `PORTITOR_STS_URL`).
    pub identity: Option<Arc<OwnIdentityCheck>>,
}

/// Check: the database answers. A `SQLite` file is opened apart from the
/// store's own connection, so a file the volume lost is seen
/// (`sqlite_file_answers`). Otherwise the database itself is asked for
/// `SELECT 1`: on PostgreSQL that takes a connection of the pool, as a
/// request would. Blocking.
fn database_answers(database: &Database, db_file: Option<&Path>) -> Result<(), String> {
    if let Some(file) = db_file {
        return sqlite_file_answers(file);
    }
    match database.query("SELECT 1", values![]) {
        Ok(_) => Ok(()),
        Err(e) => Err(format!("the database does not answer: {e}")),
    }
}

/// The connector's readiness checks, in the order of the module doc.
#[must_use]
pub fn readiness_checks(dependencies: Dependencies) -> HealthChecks {
    let mut checks = HealthChecks::new();
    let (database, db_file) = (dependencies.database, dependencies.db_file);
    checks.add(
        "database",
        blocking(move || database_answers(&database, db_file.as_deref())),
    );
    let harvest = dependencies.harvest;
    checks.add(
        "harvest",
        blocking(move || {
            if harvest.started() {
                Ok(())
            } else {
                Err("the start harvest has not run yet".to_owned())
            }
        }),
    );
    if let Some(bundle) = dependencies.bundle {
        checks.add(
            "bundle",
            blocking(move || {
                if bundle.in_use().version.is_empty() {
                    Err("no bundle version is in force".to_owned())
                } else {
                    Ok(())
                }
            }),
        );
    }
    if let Some(identity) = dependencies.identity {
        // `as _`: the pointer to the check becomes the `Arc<dyn Check>`
        // the list holds
        checks.add("identity", identity as _);
    }
    checks
}
