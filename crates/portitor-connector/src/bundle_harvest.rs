// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The bundle harvest (ADR 0005, "Bundle format"): the connector keeps a
//! read copy of the authority's schema and vocabulary bundle and pulls new
//! versions, the same way it harvests datasets (ADR 0020).
//!
//! | | Datasets | Bundle |
//! |---|---|---|
//! | Source of truth (port) | [`crate::harvest::DatasetSource`] | [`BundleSource`] |
//! | Pulls, checks, keeps or refuses | [`crate::harvest::DatasetHarvester`] | [`BundleHarvester`] |
//! | Local copy (port) | [`crate::harvest::DatasetStore`] | [`BundleStore`] |
//! | What requests read | [`crate::harvest::StoredCatalog`] | [`BundleCopy`] |
//!
//! At start, [`BundleHarvester::start`] takes the configured version (a
//! fixed one, or the one `latest.json` names), from the authority or, if
//! it cannot be reached, from the store. Then, with `latest`, every
//! `PORTITOR_BUNDLE_REFRESH_SECONDS` it looks at `latest.json` again. A
//! newer version is fetched, checked (signature, digests, shapes) and
//! swapped in without a restart; the stored datasets are then checked
//! again with it. A version issued before the one in use is never taken,
//! so the authority's host cannot move the connector back. Whatever goes
//! wrong, the rules in use stay. Each run is a job of kind `bundle` in
//! the harvest job log (`GET /v1/harvest-jobs`).
//!
//! Several processes of the connector (replicas on one PostgreSQL
//! database) use one version (TD-55, ADR 0029): the version in use is
//! recorded in the database ([`SharedBundleVersion`]). A process that
//! takes a newer version records it there; every process looks at the
//! record when it starts, before it serves, and then every
//! [`FOLLOW_EVERY`] ([`BundleHarvester::follow_database`]), and moves to
//! the recorded version: from its own cache folder, or downloaded from
//! the authority when its container has no copy. So after a new version
//! is taken, another process checks messages with the version before for
//! at most [`FOLLOW_EVERY`] and the time it takes to load the new one.
//! The rules themselves stay in each process's memory: they are a few
//! MiB of shapes and code lists, made from the files of one version.

use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use portitor_dsp::negotiation::provider::StoreError;

use portitor_dcp::bundle::VerifiedBundle;
use portitor_dcp::bundle::sha256_hex;
use portitor_dsp::Dataset;
use portitor_dsp::guard::{Direction, MessageGuard, Rejection};

use crate::harvest::{
    CheckKind, CheckedDataset, Counts, DatasetCheck, DatasetHarvester, EntryFailure, JobKind,
    JobOutcome, JobRecord, Trigger,
};
use crate::shacl::{BundleRules, skipped_files_note};
use crate::system::now_secs;
use portitor_bundle::source::{BundleConfig, BundleSource, BundleSourceError, VersionChoice};
use portitor_bundle::store::{BundleStore, InUse};
use portitor_runtime::panics::{spawn_every, spawn_supervised};
use portitor_runtime::telemetry::metrics;

/// The rules of the bundle version in use, swapped when a new version is
/// taken. The harvest checks datasets with it ([`DatasetCheck`]) and the
/// DSP endpoints check messages with it ([`MessageGuard`]); both read the
/// version in use at the time of the call.
#[derive(Debug, Clone)]
pub struct BundleCopy(Arc<RwLock<Arc<BundleRules>>>);

impl BundleCopy {
    /// A copy holding `rules`.
    #[must_use]
    pub fn new(rules: BundleRules) -> Self {
        metrics::bundle_in_use(rules.version(), true);
        metrics::bundle_files_skipped(rules.skipped_files().len());
        Self(Arc::new(RwLock::new(Arc::new(rules))))
    }

    /// The rules in use. A read lock is held only to clone the pointer.
    #[must_use]
    pub fn current(&self) -> Arc<BundleRules> {
        Arc::clone(&self.0.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Puts `rules` in use. Calls already going on finish with the old
    /// rules.
    fn replace(&self, rules: BundleRules) {
        let new_version = rules.version().to_owned();
        let skipped_files = rules.skipped_files().len();
        let mut in_use = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let old_version = in_use.version().to_owned();
        *in_use = Arc::new(rules);
        // `drop` ends the write lock here, before the measures below,
        // instead of at the end of the function: other threads waiting to
        // read the rules go on at once, and recording a measure never
        // runs while the lock is held
        drop(in_use);
        if old_version != new_version {
            metrics::bundle_in_use(&old_version, false);
        }
        metrics::bundle_in_use(&new_version, true);
        metrics::bundle_files_skipped(skipped_files);
    }
}

impl DatasetCheck for BundleCopy {
    /// `bundle:<version>`: a new version makes the harvest check the
    /// stored datasets again.
    fn rules_version(&self) -> String {
        format!("bundle:{}", self.current().version())
    }

    /// The version's dataset shapes. A version without `datasets` shapes
    /// checks nothing more than the DSP rules and states no
    /// `dct:conformsTo`.
    fn check(&self, entry: &serde_json::Value) -> Result<CheckedDataset, EntryFailure> {
        let rules = self.current();
        if let Some(check) = rules.dataset_check() {
            return check.check(entry);
        }
        let dataset: Dataset = serde_json::from_value(entry.clone())
            .map_err(|e| EntryFailure::new(CheckKind::Dsp, format!("not a DSP dataset: {e}")))?;
        Ok(CheckedDataset {
            dataset,
            conforms_to: None,
            access_policy: None,
        })
    }
}

impl MessageGuard for BundleCopy {
    /// The version's message shapes; a version without any lets every
    /// message pass.
    fn check(
        &self,
        direction: Direction,
        message_type: &str,
        message: &serde_json::Value,
    ) -> Result<(), Rejection> {
        match self.current().guard() {
            Some(guard) => guard.check(direction, message_type, message),
            None => Ok(()),
        }
    }
}

/// How often each process looks at the version recorded in the database
/// and moves to it (TD-55): as often as a running download looks at its
/// flow's state (ADR 0029, D6).
pub const FOLLOW_EVERY: Duration = Duration::from_secs(5);

/// Port: the bundle version the connector uses, shared by all its
/// processes (TD-55). The connector's database is the adapter
/// (`store/bundle_in_use.rs`).
pub trait SharedBundleVersion: Send + Sync {
    /// The version recorded, if one was ever recorded.
    ///
    /// # Errors
    ///
    /// The database cannot be read.
    fn bundle_in_use(&self) -> Result<Option<InUse>, StoreError>;

    /// Records `to` as the version in use, unless the version recorded
    /// was issued after it (`even_if_older`: also then, for a version
    /// the operator fixed). Returns the version recorded after the call:
    /// `to`, or the newer one another process recorded first.
    ///
    /// # Errors
    ///
    /// The database cannot be read or written; nothing was written.
    fn move_bundle_to(&self, to: &InUse, even_if_older: bool) -> Result<InUse, StoreError>;
}

/// Who hears about the bundle harvester's runs: the dataset harvester,
/// which keeps the job log and checks the stored datasets again when the
/// rules change. Every call blocks.
pub trait BundleListener: Send + Sync {
    /// Adds a bundle run to the job log.
    fn record(&self, job: JobRecord);

    /// This process took a new version: check the datasets again, and
    /// the entries of the source.
    fn rules_changed(&self);

    /// Another process took a new version, and this one moved to it: check
    /// the stored datasets again, unless that process already did.
    fn rules_moved(&self);
}

impl BundleListener for DatasetHarvester {
    fn record(&self, job: JobRecord) {
        if let Err(e) = self.record_bundle_run(&job) {
            tracing::error!(error = %e, "bundle harvest: cannot store the run in the job log");
        }
    }

    fn rules_changed(&self) {
        // the run logs and stores its own outcome
        let _ = DatasetHarvester::rules_changed(self);
    }

    fn rules_moved(&self) {
        DatasetHarvester::rules_moved(self);
    }
}

/// What the start took.
#[derive(Debug)]
pub struct Started {
    /// The harvester, with the rules in use.
    pub harvester: BundleHarvester,
    /// The start run, for the job log once it exists.
    pub job: JobRecord,
}

/// Pulls the authority's bundle: at start, then (with `latest`) on a
/// schedule.
pub struct BundleHarvester {
    config: BundleConfig,
    source: Arc<dyn BundleSource>,
    /// This container's cache folder.
    store: Arc<dyn BundleStore>,
    /// The version the connector uses, in its database.
    shared: Arc<dyn SharedBundleVersion>,
    copy: BundleCopy,
    /// The version of this process's rules (`copy`).
    in_use: Mutex<InUse>,
    /// Held while a run is going on: one run at a time.
    busy: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for BundleHarvester {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BundleHarvester")
    }
}

/// A version fetched or read back, and its rules.
struct Taken {
    bundle: VerifiedBundle,
    rules: BundleRules,
    /// SHA-256 of `manifest.json`, when it was fetched now.
    manifest_sha256: Option<String>,
}

impl BundleHarvester {
    /// Takes the configured version: fetched and kept in the store, or,
    /// when the authority cannot be reached, read back from the store.
    /// With `latest`, a version that cannot be taken (unreachable,
    /// refused, issued before the one in use) leaves the version in use
    /// before, and the start run says why. The version in use is the one
    /// recorded in `shared`, the connector's database (TD-55); a database
    /// of 1.2 has none, and the store's record is used.
    ///
    /// # Errors
    /// No version can be used, or the database cannot be read: the start
    /// should stop, as for a missing key.
    pub async fn start(
        config: BundleConfig,
        source: Arc<dyn BundleSource>,
        store: Arc<dyn BundleStore>,
        shared: Arc<dyn SharedBundleVersion>,
    ) -> Result<Started, String> {
        let started_at = now_secs();
        let recorded = shared.bundle_in_use().map_err(cannot_read)?;
        let before = recorded.or_else(|| store.in_use());
        let pull = Pull {
            config: &config,
            source: source.as_ref(),
            store: store.as_ref(),
        };
        // step 1: the configured version, or the one in use before
        let attempt = pull.configured_version(before.as_ref()).await;
        let run = pull.taken_or_previous(attempt, before).await?;
        // step 2: the connector's version, in its database
        let run = pull.connector_version(run, shared.as_ref()).await?;
        // step 3: this process uses it
        let in_use = InUse::of(&run.taken.bundle);
        if let Err(e) = store.set_in_use(&in_use) {
            tracing::warn!(error = %e, "bundle: the version in use is not recorded in the cache");
        }
        run.taken.rules.log_start();
        let job = JobRecord {
            kind: JobKind::Bundle,
            started_at,
            finished_at: now_secs(),
            trigger: Trigger::Start,
            source: source.name(),
            snapshot_sha256: run.taken.manifest_sha256,
            outcome: run.outcome,
            counts: Counts::default(),
            summary: run.summary,
        };
        let harvester = Self {
            config,
            source,
            store,
            shared,
            copy: BundleCopy::new(run.taken.rules),
            in_use: Mutex::new(in_use),
            busy: tokio::sync::Mutex::new(()),
        };
        Ok(Started { harvester, job })
    }

    /// The rules in use, for the harvest and the message guard.
    #[must_use]
    pub fn copy(&self) -> BundleCopy {
        self.copy.clone()
    }

    /// How often a newer version is looked for, in seconds; 0 for a fixed
    /// version or no schedule.
    #[must_use]
    pub fn refresh_seconds(&self) -> u64 {
        self.config
            .refresh_every()
            .map_or(0, |every| every.as_secs())
    }

    /// The version in use.
    #[must_use]
    pub fn in_use(&self) -> InUse {
        self.in_use
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// One check for a newer version (a fixed version is never changed).
    /// Returns the run, and whether the rules changed. Never fails: what
    /// goes wrong is in the run, and the rules in use stay.
    pub async fn check(&self, trigger: Trigger) -> (JobRecord, bool) {
        let _running = self.busy.lock().await;
        let started_at = now_secs();
        let current = self.in_use();
        let job = |outcome, summary, snapshot_sha256| JobRecord {
            kind: JobKind::Bundle,
            started_at,
            finished_at: now_secs(),
            trigger,
            source: self.source.name(),
            snapshot_sha256,
            outcome,
            counts: Counts::default(),
            summary,
        };
        let failed = |why: String| {
            tracing::error!(
                error = %why,
                version = %current.version,
                "bundle: no new version taken; keeping the version in use"
            );
            let summary = format!("{why}; keeping version {}", current.version);
            (job(JobOutcome::Failed, summary, None), false)
        };
        if let VersionChoice::Fixed(version) = &self.config.version {
            let summary = format!("version {version} is fixed (PORTITOR_BUNDLE_VERSION)");
            return (job(JobOutcome::Unchanged, summary, None), false);
        }
        let latest = match self.source.latest().await {
            Ok(latest) => latest,
            Err(e) => return failed(format!("latest.json: {e}")),
        };
        if latest == current.version {
            let summary = format!("version {latest} is the newest");
            return (job(JobOutcome::Unchanged, summary, None), false);
        }
        let fetched = match self.source.fetch(&latest).await {
            Ok(fetched) => fetched,
            Err(e) => return failed(format!("version {latest}: {e}")),
        };
        let manifest_sha256 = Some(sha256_hex(&fetched.signed.manifest_bytes));
        if let Some(why) = older_than(&fetched.bundle, &current) {
            return failed(why);
        }
        let rules = match rules_of(&fetched.bundle).await {
            Ok(rules) => rules,
            Err(why) => return failed(why),
        };
        if let Err(e) = self.store.keep(&fetched) {
            tracing::warn!(error = %e, "bundle verified, but not written to the cache");
        }
        let in_use = InUse::of(&fetched.bundle);
        // the connector's version first, in the database: every process
        // moves to it ([`BundleHarvester::follow`])
        let recorded = match self.shared.move_bundle_to(&in_use, false) {
            Ok(recorded) => recorded,
            Err(e) => return failed(format!("the version cannot be recorded: {}", e.0)),
        };
        if recorded != in_use {
            // another process recorded a version issued after this one:
            // this process moves to it on its next follow
            let summary = format!(
                "version {latest} not taken: another process of this connector took version {}",
                recorded.version
            );
            return (job(JobOutcome::Unchanged, summary, None), false);
        }
        let skipped = skipped_files_note(rules.skipped_files().len());
        self.use_rules(rules, in_use);
        tracing::info!(
            from = %current.version,
            to = %latest,
            "bundle: new version in use; checking the stored datasets again"
        );
        let summary = format!("version {latest} in use (was {}){skipped}", current.version);
        (job(JobOutcome::Succeeded, summary, manifest_sha256), true)
    }

    /// Puts `rules`, of version `in_use`, in use in this process, and
    /// records the version in the cache folder.
    fn use_rules(&self, rules: BundleRules, in_use: InUse) {
        if let Err(e) = self.store.set_in_use(&in_use) {
            tracing::warn!(error = %e, "bundle: the version in use is not recorded in the cache");
        }
        rules.log_start();
        self.copy.replace(rules);
        *self.in_use.lock().unwrap_or_else(PoisonError::into_inner) = in_use;
    }

    /// Moves this process to the version recorded in the database, when
    /// another process took a newer one (TD-55). Returns whether it moved.
    /// A fixed version never moves. What goes wrong is logged, and the
    /// rules in use stay until the next try.
    pub async fn follow(&self) -> bool {
        if matches!(self.config.version, VersionChoice::Fixed(_)) {
            return false;
        }
        let _running = self.busy.lock().await;
        let current = self.in_use();
        let recorded = match self.shared.bundle_in_use() {
            Ok(Some(recorded)) if recorded.version != current.version => recorded,
            Ok(_) => return false,
            Err(e) => {
                tracing::warn!(error = %e.0, "bundle: cannot read the version in use from the database");
                return false;
            }
        };
        let taken = kept_or_fetched(
            &self.config,
            self.source.as_ref(),
            self.store.as_ref(),
            &recorded,
        )
        .await;
        match taken {
            Ok(taken) => {
                self.use_rules(taken.rules, recorded.clone());
                tracing::info!(
                    from = %current.version,
                    to = %recorded.version,
                    "bundle: another process of this connector took a new version; now in use here too"
                );
                true
            }
            Err(e) => {
                tracing::error!(
                    error = %e,
                    version = %recorded.version,
                    "bundle: cannot move to the version in use; keeping version {}",
                    current.version
                );
                false
            }
        }
    }

    /// One check, then tells `listener`: the run for the job log and, if
    /// a new version is in use, that the rules changed. The listener's
    /// work (the database, SHACL) runs on a blocking thread.
    pub async fn run(&self, trigger: Trigger, listener: &Arc<dyn BundleListener>) -> JobRecord {
        let (job, changed) = self.check(trigger).await;
        let told = Arc::clone(listener);
        let record = job.clone();
        let ran = tokio::task::spawn_blocking(move || {
            told.record(record);
            if changed {
                told.rules_changed();
            }
        })
        .await;
        if let Err(e) = ran {
            tracing::error!(error = %e, "bundle harvest: the dataset check stopped unexpectedly");
            metrics::task_panicked("bundle_harvest");
        }
        job
    }

    /// Looks for a newer version every `PORTITOR_BUNDLE_REFRESH_SECONDS`,
    /// in the background, the first time one interval after now. `None`
    /// for a fixed version or a refresh of 0. Must be called inside the
    /// Tokio runtime.
    #[must_use]
    pub fn schedule(
        self: &Arc<Self>,
        listener: Arc<dyn BundleListener>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let every: Duration = self.config.refresh_every()?;
        let harvester = Arc::clone(self);
        // one round; `spawn_every` runs it on the timer, supervised: a
        // run that panics is logged, and the schedule starts again
        let round = move || {
            let harvester = Arc::clone(&harvester);
            let listener = Arc::clone(&listener);
            async move {
                // the job record is kept in the database; not needed here
                let _job = harvester.run(Trigger::Interval, &listener).await;
            }
        };
        Some(spawn_every("bundle_harvest", every, round))
    }

    /// Every [`FOLLOW_EVERY`], in the background: moves this process to
    /// the version recorded in the database ([`BundleHarvester::follow`])
    /// and tells `listener`, which checks the stored datasets again if no
    /// process did yet. `None` for a fixed version. Must be called inside
    /// the Tokio runtime.
    #[must_use]
    pub fn follow_database(
        self: &Arc<Self>,
        listener: Arc<dyn BundleListener>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        if matches!(self.config.version, VersionChoice::Fixed(_)) {
            return None;
        }
        let harvester = Arc::clone(self);
        let follow = move || {
            let harvester = Arc::clone(&harvester);
            let listener = Arc::clone(&listener);
            async move {
                let mut ticks = tokio::time::interval(FOLLOW_EVERY);
                ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    ticks.tick().await;
                    if !harvester.follow().await {
                        continue;
                    }
                    let told = Arc::clone(&listener);
                    // the dataset check (database, SHACL) is blocking work
                    let ran = tokio::task::spawn_blocking(move || told.rules_moved()).await;
                    if let Err(e) = ran {
                        tracing::error!(error = %e, "bundle: the dataset check stopped unexpectedly");
                        metrics::task_panicked("bundle_follow");
                    }
                }
            }
        };
        Some(spawn_supervised("bundle_follow", follow))
    }
}

/// What the start run took, and what its job record says about it.
struct StartRun {
    taken: Taken,
    outcome: JobOutcome,
    summary: String,
}

/// Where the start pulls a version from: the settings, the authority
/// (`source`) and this container's cache folder (`store`). The steps of
/// [`BundleHarvester::start`].
struct Pull<'a> {
    config: &'a BundleConfig,
    source: &'a dyn BundleSource,
    store: &'a dyn BundleStore,
}

impl Pull<'_> {
    /// The version the settings name, fetched or read back from the
    /// cache. With `latest`, the newest one, which must not be issued
    /// before the version in use (`before`).
    async fn configured_version(&self, before: Option<&InUse>) -> Result<Taken, String> {
        match &self.config.version {
            VersionChoice::Fixed(version) => {
                fetch_or_kept(self.config, self.source, self.store, version).await
            }
            VersionChoice::Latest => match self.source.latest().await {
                Ok(version) => fetch_or_kept(self.config, self.source, self.store, &version)
                    .await
                    .and_then(|taken| not_older(taken, before)),
                Err(e) => Err(format!("latest.json: {e}")),
            },
        }
    }

    /// The start run from the `attempt` of [`Pull::configured_version`].
    /// When it failed, only `latest` falls back to the version in use
    /// before (`before`), and the run says why.
    async fn taken_or_previous(
        &self,
        attempt: Result<Taken, String>,
        before: Option<InUse>,
    ) -> Result<StartRun, String> {
        let why = match attempt {
            Ok(taken) => {
                let summary = format!(
                    "version {} in use{}",
                    taken.bundle.version(),
                    skipped_files_note(taken.rules.skipped_files().len())
                );
                return Ok(StartRun {
                    taken,
                    outcome: JobOutcome::Succeeded,
                    summary,
                });
            }
            Err(why) => why,
        };
        // only `latest` falls back: a fixed version is what the operator
        // asked for, or nothing
        let (VersionChoice::Latest, Some(previous)) = (&self.config.version, before) else {
            return Err(why);
        };
        let taken = kept_or_fetched(self.config, self.source, self.store, &previous)
            .await
            .map_err(|e| format!("{why}; and {e}"))?;
        tracing::error!(
            error = %why,
            version = %previous.version,
            "bundle: the newest version cannot be taken; keeping the version in use"
        );
        let summary = format!(
            "{why}; keeping version {}{}",
            previous.version,
            skipped_files_note(taken.rules.skipped_files().len())
        );
        Ok(StartRun {
            taken,
            outcome: JobOutcome::Failed,
            summary,
        })
    }

    /// Records the version of `run` as the connector's in `shared`,
    /// unless another process recorded a newer one in the meantime: then
    /// that one is taken instead (a fixed version is always recorded).
    async fn connector_version(
        &self,
        run: StartRun,
        shared: &dyn SharedBundleVersion,
    ) -> Result<StartRun, String> {
        let fixed = matches!(self.config.version, VersionChoice::Fixed(_));
        let wanted = InUse::of(&run.taken.bundle);
        let recorded = shared
            .move_bundle_to(&wanted, fixed)
            .map_err(|e| format!("the bundle version in use cannot be recorded: {}", e.0))?;
        if recorded == wanted {
            return Ok(run);
        }
        let taken = kept_or_fetched(self.config, self.source, self.store, &recorded).await?;
        let summary = format!(
            "version {} in use, taken by another process of this connector{}",
            recorded.version,
            skipped_files_note(taken.rules.skipped_files().len())
        );
        Ok(StartRun {
            taken,
            outcome: JobOutcome::Succeeded,
            summary,
        })
    }
}

/// A database error at start, as the start's error.
#[allow(clippy::needless_pass_by_value)] // used as map_err(cannot_read)
fn cannot_read(e: StoreError) -> String {
    format!(
        "the bundle version in use cannot be read from the database: {}",
        e.0
    )
}

/// `version`, fetched (and kept in the store), or, when the source cannot
/// be reached, the kept copy read back, with a warning. A version fetched
/// but refused is an error: it is never replaced by a kept copy.
async fn fetch_or_kept(
    config: &BundleConfig,
    source: &dyn BundleSource,
    store: &dyn BundleStore,
    version: &str,
) -> Result<Taken, String> {
    let (bundle, manifest_sha256) = match source.fetch(version).await {
        Ok(fetched) => {
            if let Err(e) = store.keep(&fetched) {
                tracing::warn!(error = %e, "bundle verified, but not written to the cache");
            }
            tracing::info!(version, source = %source.name(), "bundle downloaded and verified");
            let sha256 = sha256_hex(&fetched.signed.manifest_bytes);
            (fetched.bundle, Some(sha256))
        }
        Err(BundleSourceError::Unavailable(download)) => {
            let kept = store.load(version, &config.authority).map_err(|cache| {
                BundleSourceError::NoUsableCopy {
                    download: download.clone(),
                    cache: cache.to_string(),
                }
                .to_string()
            })?;
            tracing::warn!(
                error = %download,
                version,
                "bundle download failed; using the cached copy, checked again"
            );
            (kept, None)
        }
        Err(other) => return Err(other.to_string()),
    };
    let rules = rules_of(&bundle).await?;
    Ok(Taken {
        bundle,
        rules,
        manifest_sha256,
    })
}

/// Version `in_use`, which this connector used before or another of its
/// processes took: the kept copy, checked again, or, when this container
/// has none, downloaded (and kept).
async fn kept_or_fetched(
    config: &BundleConfig,
    source: &dyn BundleSource,
    store: &dyn BundleStore,
    in_use: &InUse,
) -> Result<Taken, String> {
    let version = in_use.version.as_str();
    let bundle = match store.load(version, &config.authority) {
        Ok(bundle) => bundle,
        Err(kept) => match source.fetch(version).await {
            Ok(fetched) => {
                if let Err(e) = store.keep(&fetched) {
                    tracing::warn!(error = %e, "bundle verified, but not written to the cache");
                }
                fetched.bundle
            }
            Err(download) => {
                return Err(format!(
                    "the kept copy of version {version} cannot be used: {kept}; \
                     and it cannot be downloaded: {download}"
                ));
            }
        },
    };
    let rules = rules_of(&bundle).await?;
    Ok(Taken {
        bundle,
        rules,
        manifest_sha256: None,
    })
}

/// `taken`, unless it was issued before the version in use.
fn not_older(taken: Taken, in_use: Option<&InUse>) -> Result<Taken, String> {
    match in_use.and_then(|current| older_than(&taken.bundle, current)) {
        Some(why) => Err(why),
        None => Ok(taken),
    }
}

/// Why `bundle` is not taken: a different version issued before the one
/// in use (`YYYY-MM-DD` dates compare as text). `None`: it may be taken.
fn older_than(bundle: &VerifiedBundle, current: &InUse) -> Option<String> {
    let older = bundle.version() != current.version && bundle.issued() < current.issued.as_str();
    older.then(|| {
        format!(
            "version {} was issued {}, before version {} in use ({}); a version is never replaced by an older one",
            bundle.version(),
            bundle.issued(),
            current.version,
            current.issued
        )
    })
}

/// The rules of `bundle`: its shapes, vocabulary and contexts loaded. On
/// a blocking thread: a bundle holds a few MiB of code lists.
async fn rules_of(bundle: &VerifiedBundle) -> Result<BundleRules, String> {
    let bundle = bundle.clone();
    let version = bundle.version().to_owned();
    tokio::task::spawn_blocking(move || BundleRules::from_bundle(&bundle))
        .await
        .map_err(|e| format!("version {version}: loading its rules stopped: {e}"))?
        .map_err(|e| format!("version {version}: {e}"))
}
