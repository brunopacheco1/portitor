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
//!
//! The authority may change its bundle key (ADR 0043, decisions 8 to 13).
//! So each start and each check reads the authority's DID document anew,
//! once, and first asks whether its current key signed the version in use
//! (`bundle_harvest/trust.rs`). One that it did not sign is **not
//! trusted**: the rules stay, as no rules would be worse, and the run, the
//! log and a gauge say so until a version is taken that the key did sign.
//! What is known about the version is in the database, for every process
//! ([`RecordedVersion`]).

mod record;
mod trust;

pub use record::{Move, RecordedVersion, SharedBundleVersion, may_replace};
use trust::{Finding, TrustCheck};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use portitor_dsp::negotiation::provider::StoreError;

use portitor_dcp::bundle::{self, BundleError, VerifiedBundle};
use portitor_dcp::{DidDocument, Error};
use portitor_dsp::Dataset;
use portitor_dsp::guard::{Direction, MessageGuard, Rejection};

use crate::harvest::{
    CheckKind, CheckedDataset, Counts, DatasetCheck, DatasetHarvester, EntryFailure, JobKind,
    JobOutcome, JobRecord, Trigger,
};
use crate::shacl::{BundleRules, skipped_files_note};
use crate::system::now_secs;
use portitor_bundle::source::{
    BundleConfig, BundleSource, BundleSourceError, Fetched, VersionChoice,
};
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
    using: Mutex<Using>,
    /// Whether this process last said that the version in use is not
    /// trusted, so that the log says it once, when it changes. The
    /// database knows the answer.
    said_not_trusted: AtomicBool,
    /// Held while a run is going on: one run at a time.
    busy: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for BundleHarvester {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BundleHarvester")
    }
}

/// What this process uses: the version, and the SHA-256 of its manifest.
#[derive(Debug, Clone)]
struct Using {
    in_use: InUse,
    manifest_sha256: String,
}

/// The authority's DID document as one run read it, or why it could not.
type Document = Result<Arc<DidDocument>, BundleSourceError>;

/// A version fetched or read back, and its rules.
struct Taken {
    fetched: Fetched,
    rules: BundleRules,
    /// Whether it was downloaded now, not read back from the cache.
    downloaded: bool,
}

impl Taken {
    /// As the database records it: with the key that verified it, which for
    /// a copy from the cache may be one the authority has given up. The
    /// next check compares it with the authority's DID document.
    fn record(&self) -> RecordedVersion {
        RecordedVersion {
            in_use: InUse::of(&self.fetched.bundle),
            manifest_sha256: Some(self.fetched.manifest_sha256()),
            key_thumbprint: Some(self.fetched.key.public_key_jwk.thumbprint()),
            refused_by_key: None,
        }
    }

    /// For the job log: the manifest's SHA-256, when it was fetched now.
    fn snapshot_sha256(&self) -> Option<String> {
        self.downloaded.then(|| self.fetched.manifest_sha256())
    }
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
    /// A fixed version that the authority's current key did not sign is
    /// used only when it is the recorded one and this container has a copy
    /// of it (ADR 0043, decision 13).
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
        // after the database: a document read later is never older than
        // what another process wrote there
        let document = source.authority().await;
        let pull = Pull {
            config: &config,
            source: source.as_ref(),
            store: store.as_ref(),
            document: &document,
        };
        let check = TrustCheck {
            authority: &config.authority,
            source: source.as_ref(),
            store: store.as_ref(),
            shared: shared.as_ref(),
        };
        // step 1: is the version in use still trusted?
        let (recorded, finding) = match (recorded, &document) {
            (Some(recorded), Ok(document)) => {
                let (recorded, finding) = check.run(recorded, document).await;
                (Some(recorded), finding)
            }
            (recorded, _) => (recorded, Finding::Unchanged),
        };
        let checked_version = recorded.as_ref().map(|r| r.version().to_owned());
        let before = match (recorded, &config.version) {
            (None, VersionChoice::Latest) => store.in_use().map(RecordedVersion::unverified),
            (recorded, _) => recorded,
        };
        // step 2: the configured version, or the one in use before
        let attempt = pull.configured_version(before.as_ref()).await;
        let run = pull.taken_or_previous(attempt, before).await?;
        // step 3: the connector's version, in its database
        let (mut run, recorded) = pull.connector_version(run, shared.as_ref()).await?;
        let (recorded, finding) = match (&document, &checked_version) {
            // the version comes from the cache, and its key was not checked
            (Err(e), _) => (recorded, Finding::NotChecked(e.to_string())),
            (Ok(_), Some(checked)) if checked == recorded.version() => (recorded, finding),
            // verified just now; what was found about the version it
            // replaced does not matter any more
            (Ok(_), _) if run.taken.downloaded => (recorded, Finding::Unchanged),
            // a copy that step 1 did not check, as the database did not
            // record it then; the document is read again, after the record
            (Ok(_), _) => match source.authority().await {
                Ok(document) => check.run(recorded, &document).await,
                Err(e) => (recorded, Finding::NotChecked(e.to_string())),
            },
        };
        if let Some(why) = trouble(&recorded, &finding) {
            run.outcome = JobOutcome::Failed;
            run.summary = format!("{why}; {}", run.summary);
        }
        // step 4: this process uses it
        let in_use = recorded.in_use.clone();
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
            snapshot_sha256: run.taken.snapshot_sha256(),
            outcome: run.outcome,
            counts: Counts::default(),
            summary: run.summary,
        };
        let using = Using {
            in_use,
            manifest_sha256: run.taken.fetched.manifest_sha256(),
        };
        let harvester = Self {
            config,
            source,
            store,
            shared,
            copy: BundleCopy::new(run.taken.rules),
            using: Mutex::new(using),
            said_not_trusted: AtomicBool::new(false),
            busy: tokio::sync::Mutex::new(()),
        };
        harvester.say_whether_trusted(&recorded);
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
        self.using().in_use
    }

    fn using(&self) -> Using {
        self.using
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether the version this process uses is not trusted, as it last
    /// read it from the database.
    #[must_use]
    pub fn is_not_trusted(&self) -> bool {
        self.said_not_trusted.load(Ordering::Relaxed)
    }

    /// Sets the gauge from `recorded`, the version this process uses, and
    /// logs when the answer changed.
    fn say_whether_trusted(&self, recorded: &RecordedVersion) {
        let not_trusted = recorded.is_not_trusted();
        metrics::bundle_not_trusted(not_trusted);
        let before = self.said_not_trusted.swap(not_trusted, Ordering::Relaxed);
        let version = recorded.version();
        match (before, not_trusted) {
            (false, true) => tracing::error!(
                version,
                "bundle: the version in use is not trusted, the authority's current bundle key \
                 did not sign it; its rules stay in force"
            ),
            (true, false) => tracing::info!(version, "bundle: the version in use is trusted again"),
            (true, true) | (false, false) => {}
        }
    }

    /// One check: whether the version in use is still trusted, then for a
    /// newer version (a fixed version is never changed, and was checked at
    /// the start). Returns the run, and whether the rules changed. Never fails: what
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
        let recorded = match self.shared.bundle_in_use() {
            Ok(Some(recorded)) => recorded,
            // a start records one; without it, only the name is known
            Ok(None) => RecordedVersion::unverified(current.clone()),
            Err(e) => return failed(cannot_read(e)),
        };
        // after the database, as at the start
        let document = self.source.authority().await;
        let (recorded, finding) = match &document {
            Ok(document) => self.trust_check().run(recorded, document).await,
            Err(e) => (recorded, Finding::NotChecked(e.to_string())),
        };
        if recorded.version() == current.version {
            self.say_whether_trusted(&recorded);
        }
        let trouble = trouble(&recorded, &finding);
        let failed = |why: String| match &trouble {
            Some(trouble) => failed(format!("{trouble}; {why}")),
            None => failed(why),
        };
        let latest = match self.source.latest().await {
            Ok(latest) => latest,
            Err(e) => return failed(format!("latest.json: {e}")),
        };
        if latest == recorded.version() {
            // this process may still use another one: it moves to the
            // recorded one on its next follow
            let mut summary = format!("version {latest} is the newest");
            if trouble.is_some() {
                return failed(summary);
            }
            if finding == Finding::Verified {
                summary.push_str("; the authority's current bundle key signed it");
            }
            return (job(JobOutcome::Unchanged, summary, None), false);
        }
        let taken = match self.newer_version(&latest, &recorded, &document).await {
            Ok(taken) => taken,
            Err(why) => return failed(why),
        };
        // the connector's version first, in the database: every process
        // moves to it ([`BundleHarvester::follow`])
        let wanted = taken.record();
        let recorded = match self
            .shared
            .move_bundle_to(&wanted, Move::Forward, now_secs())
        {
            Ok(recorded) => recorded,
            Err(e) => return failed(format!("the version cannot be recorded: {}", e.0)),
        };
        if recorded.in_use != wanted.in_use {
            // another process recorded a version issued after this one:
            // this process moves to it on its next follow
            let summary = format!(
                "version {latest} not taken: another process of this connector took version {}",
                recorded.version()
            );
            return (job(JobOutcome::Unchanged, summary, None), false);
        }
        if let Err(why) = same_content(&taken.fetched, &recorded) {
            return failed(why);
        }
        let skipped = skipped_files_note(taken.rules.skipped_files().len());
        let snapshot_sha256 = taken.snapshot_sha256();
        self.use_rules(taken, &recorded);
        tracing::info!(
            from = %current.version,
            to = %latest,
            "bundle: new version in use; checking the stored datasets again"
        );
        let summary = format!("version {latest} in use (was {}){skipped}", current.version);
        (job(JobOutcome::Succeeded, summary, snapshot_sha256), true)
    }

    /// The check of the version in use, with this harvester's ports.
    fn trust_check(&self) -> TrustCheck<'_> {
        TrustCheck {
            authority: &self.config.authority,
            source: self.source.as_ref(),
            store: self.store.as_ref(),
            shared: self.shared.as_ref(),
        }
    }

    /// Fetches `latest`, if it may take the place of the `recorded`
    /// version, and keeps it in the cache.
    async fn newer_version(
        &self,
        latest: &str,
        recorded: &RecordedVersion,
        document: &Document,
    ) -> Result<Taken, String> {
        let fetched = fetch(self.source.as_ref(), document, latest)
            .await
            .map_err(|e| format!("version {latest}: {e}"))?;
        may_be_taken(&fetched.bundle, Some(recorded))?;
        let rules = rules_of(&fetched.bundle).await?;
        keep(self.store.as_ref(), &fetched);
        Ok(Taken {
            fetched,
            rules,
            downloaded: true,
        })
    }

    /// Puts the rules of `taken`, the version `recorded` in the database, in
    /// use in this process, and records the version in the cache folder.
    fn use_rules(&self, taken: Taken, recorded: &RecordedVersion) {
        let using = Using {
            in_use: recorded.in_use.clone(),
            manifest_sha256: taken.fetched.manifest_sha256(),
        };
        if let Err(e) = self.store.set_in_use(&using.in_use) {
            tracing::warn!(error = %e, "bundle: the version in use is not recorded in the cache");
        }
        taken.rules.log_start();
        self.copy.replace(taken.rules);
        *self.using.lock().unwrap_or_else(PoisonError::into_inner) = using;
        self.say_whether_trusted(recorded);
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
        let Using {
            in_use: current,
            manifest_sha256,
        } = self.using();
        let recorded = match self.shared.bundle_in_use() {
            Ok(Some(recorded)) => recorded,
            Ok(None) => return false,
            Err(e) => {
                tracing::warn!(error = %e.0, "bundle: cannot read the version in use from the database");
                return false;
            }
        };
        // other content under the same name: this process started from a bad
        // copy before the content was recorded (a database from before 1.8)
        if recorded.version() == current.version && recorded.has_manifest(&manifest_sha256) {
            // another process may have found out that it is not trusted, or
            // is again
            self.say_whether_trusted(&recorded);
            return false;
        }
        let taken = kept_or_fetched(
            &self.config,
            self.source.as_ref(),
            self.store.as_ref(),
            &recorded,
            None,
        )
        .await;
        match taken {
            Ok(taken) => {
                self.use_rules(taken, &recorded);
                tracing::info!(
                    from = %current.version,
                    to = %recorded.version(),
                    "bundle: another process of this connector took a new version; now in use here too"
                );
                true
            }
            Err(e) => {
                tracing::error!(
                    error = %e,
                    version = %recorded.version(),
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

/// What a run must say first, because it makes the run fail: the version
/// `recorded` is not trusted, or this could not be found out.
fn trouble(recorded: &RecordedVersion, finding: &Finding) -> Option<String> {
    match finding {
        Finding::NotTrusted(why) if recorded.is_not_trusted() => Some(format!(
            "not trusted: version {}: {why}",
            recorded.version()
        )),
        _ if recorded.is_not_trusted() => {
            Some(format!("not trusted: version {}", recorded.version()))
        }
        Finding::NotChecked(why) => Some(why.clone()),
        Finding::Unchanged | Finding::Verified | Finding::NotTrusted(_) => None,
    }
}

/// What the start run took, and what its job record says about it.
struct StartRun {
    taken: Taken,
    outcome: JobOutcome,
    summary: String,
}

/// Why the configured version was not taken.
struct NotTaken {
    why: String,
    /// Whether the copy of a **fixed** version may stand in (ADR 0043,
    /// decision 13): the authority's current key is missing or did not
    /// sign it, or the authority serves other content under its name.
    copy_may_stand_in: bool,
}

/// Every other reason: a copy never stands in for a fixed version.
impl From<String> for NotTaken {
    fn from(why: String) -> Self {
        Self {
            why,
            copy_may_stand_in: false,
        }
    }
}

/// Where the start pulls a version from: the settings, the authority
/// (`source`, and its DID document) and this container's cache folder
/// (`store`). The steps of [`BundleHarvester::start`].
struct Pull<'a> {
    config: &'a BundleConfig,
    source: &'a dyn BundleSource,
    store: &'a dyn BundleStore,
    document: &'a Document,
}

impl Pull<'_> {
    /// The version the settings name, fetched or read back from the
    /// cache. With `latest`, the newest one, if it may take the place of
    /// the version in use (`before`).
    async fn configured_version(
        &self,
        before: Option<&RecordedVersion>,
    ) -> Result<Taken, NotTaken> {
        match &self.config.version {
            VersionChoice::Fixed(version) => {
                let taken = self.fetch_or_kept(version, before).await?;
                let bundle = &taken.fetched.bundle;
                if bundle::issued_in_the_future(bundle.issued(), now_secs()) {
                    tracing::warn!(
                        version,
                        issued = bundle.issued(),
                        "bundle: the fixed version is issued in the future; with latest, no \
                         version issued before it will be taken"
                    );
                }
                Ok(taken)
            }
            VersionChoice::Latest => {
                let version = self
                    .source
                    .latest()
                    .await
                    .map_err(|e| format!("latest.json: {e}"))?;
                // without the authority's keys, a copy of a version that
                // the connector does not use may be an old one that was
                // given up: only the version in use is used
                if let (Err(e), Some(before)) = (self.document, before)
                    && before.version() != version
                {
                    return Err(format!("version {version}: {e}").into());
                }
                let taken = self.fetch_or_kept(&version, before).await?;
                may_be_taken(&taken.fetched.bundle, before)?;
                Ok(taken)
            }
        }
    }

    /// `version`, fetched (and kept in the store), or, when the source
    /// cannot be reached, the kept copy read back, with a warning. A
    /// version fetched but refused is an error.
    async fn fetch_or_kept(
        &self,
        version: &str,
        before: Option<&RecordedVersion>,
    ) -> Result<Taken, NotTaken> {
        let recorded = before.filter(|before| before.version() == version);
        let (fetched, downloaded) = match fetch(self.source, self.document, version).await {
            Ok(fetched) => {
                if let Some(recorded) = recorded {
                    same_content(&fetched, recorded).map_err(|why| NotTaken {
                        why,
                        copy_may_stand_in: true,
                    })?;
                }
                keep(self.store, &fetched);
                tracing::info!(version, source = %self.source.name(), "bundle downloaded and verified");
                (fetched, true)
            }
            Err(error @ (BundleSourceError::Unavailable(_) | BundleSourceError::NotFound(_))) => {
                let kept = self.kept_copy(version, recorded).map_err(|cache| {
                    BundleSourceError::NoUsableCopy {
                        download: error.to_string(),
                        cache,
                    }
                    .to_string()
                })?;
                tracing::warn!(
                    error = %error,
                    version,
                    "bundle download failed; using the cached copy, checked again"
                );
                (kept, false)
            }
            Err(other) => {
                return Err(NotTaken {
                    why: other.to_string(),
                    copy_may_stand_in: matches!(
                        other,
                        BundleSourceError::Invalid(
                            BundleError::KeyNotListed { .. }
                                | BundleError::Signature(Error::BadSignature)
                        )
                    ),
                });
            }
        };
        Ok(Taken {
            rules: rules_of(&fetched.bundle).await?,
            fetched,
            downloaded,
        })
    }

    /// This container's copy of `version`. Of the `recorded` version it
    /// must have the recorded content. Any other version would be a new one
    /// for the connector, so when the authority's keys are known, its
    /// current key must have signed the copy: an old copy signed with a
    /// leaked key must not come back.
    fn kept_copy(
        &self,
        version: &str,
        recorded: Option<&RecordedVersion>,
    ) -> Result<Fetched, String> {
        let kept = self
            .store
            .load(version, &self.config.authority)
            .map_err(|e| e.to_string())?;
        match recorded {
            Some(recorded) => same_content(&kept, recorded)?,
            None if self.document.is_ok() && !self.lists(&kept) => {
                return Err(format!(
                    "the copy of version {version} is not signed with the authority's current \
                     bundle key"
                ));
            }
            None => {}
        }
        Ok(kept)
    }

    /// Whether the key that verified `fetched` is the bundle key in the
    /// authority's DID document of this run.
    fn lists(&self, fetched: &Fetched) -> bool {
        let Ok(document) = self.document else {
            return false;
        };
        bundle::key_from_document(document, &fetched.key.kid, &self.config.authority)
            .is_ok_and(|key| *key == fetched.key.public_key_jwk)
    }

    /// The start run from the `attempt` of [`Pull::configured_version`].
    /// When it failed, the version in use before (`before`) is used, and
    /// the run says why: always with `latest`; a fixed version is what the
    /// operator asked for, or nothing, but see [`NotTaken`].
    async fn taken_or_previous(
        &self,
        attempt: Result<Taken, NotTaken>,
        before: Option<RecordedVersion>,
    ) -> Result<StartRun, String> {
        let NotTaken {
            why,
            copy_may_stand_in,
        } = match attempt {
            Ok(taken) => {
                let summary = format!(
                    "version {} in use{}",
                    taken.fetched.bundle.version(),
                    skipped_files_note(taken.rules.skipped_files().len())
                );
                return Ok(StartRun {
                    taken,
                    outcome: JobOutcome::Succeeded,
                    summary,
                });
            }
            Err(not_taken) => not_taken,
        };
        let previous = match (&self.config.version, before) {
            (VersionChoice::Latest, Some(before)) => before,
            (VersionChoice::Fixed(version), Some(before))
                if copy_may_stand_in && before.version() == version =>
            {
                before
            }
            _ => return Err(why),
        };
        let taken = kept_or_fetched(
            self.config,
            self.source,
            self.store,
            &previous,
            Some(self.document),
        )
        .await
        .map_err(|e| format!("{why}; and {e}"))?;
        match self.config.version {
            VersionChoice::Latest => tracing::error!(
                error = %why,
                version = %previous.version(),
                "bundle: the newest version cannot be taken; keeping the version in use"
            ),
            VersionChoice::Fixed(_) => tracing::error!(
                error = %why,
                version = %previous.version(),
                "bundle: the fixed version is not confirmed by the authority; using the cached copy"
            ),
        }
        let summary = format!(
            "{why}; keeping version {}{}",
            previous.version(),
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
    /// Gives what the database records now, too.
    async fn connector_version(
        &self,
        run: StartRun,
        shared: &dyn SharedBundleVersion,
    ) -> Result<(StartRun, RecordedVersion), String> {
        let why = match self.config.version {
            VersionChoice::Fixed(_) => Move::Fixed,
            VersionChoice::Latest => Move::Forward,
        };
        let wanted = run.taken.record();
        let recorded = shared
            .move_bundle_to(&wanted, why, now_secs())
            .map_err(|e| format!("the bundle version in use cannot be recorded: {}", e.0))?;
        if recorded.in_use == wanted.in_use {
            same_content(&run.taken.fetched, &recorded)?;
            return Ok((run, recorded));
        }
        let taken = kept_or_fetched(
            self.config,
            self.source,
            self.store,
            &recorded,
            Some(self.document),
        )
        .await?;
        let summary = format!(
            "version {} in use, taken by another process of this connector{}",
            recorded.version(),
            skipped_files_note(taken.rules.skipped_files().len())
        );
        let run = StartRun {
            taken,
            outcome: JobOutcome::Succeeded,
            summary,
        };
        Ok((run, recorded))
    }
}

/// A database error at start or in a check, as its reason.
#[allow(clippy::needless_pass_by_value)] // used as map_err(cannot_read)
fn cannot_read(e: StoreError) -> String {
    format!(
        "the bundle version in use cannot be read from the database: {}",
        e.0
    )
}

/// Fetches `version` with the authority's DID document of this run.
async fn fetch(
    source: &dyn BundleSource,
    document: &Document,
    version: &str,
) -> Result<Fetched, BundleSourceError> {
    match document {
        Ok(document) => source.fetch(version, document).await,
        Err(e) => Err(e.clone()),
    }
}

/// Keeps `fetched` in this container's cache. Best effort: without it, a
/// restart needs the authority.
fn keep(store: &dyn BundleStore, fetched: &Fetched) {
    if let Err(e) = store.keep(fetched) {
        tracing::warn!(error = %e, "bundle verified, but not written to the cache");
    }
}

/// Version `recorded`, which this connector used before or another of its
/// processes took: the kept copy, checked again, or, when this container
/// has none with the recorded content, downloaded (and kept). `document`
/// is the authority's DID document of this run; without one it is read
/// when it is needed.
async fn kept_or_fetched(
    config: &BundleConfig,
    source: &dyn BundleSource,
    store: &dyn BundleStore,
    recorded: &RecordedVersion,
    document: Option<&Document>,
) -> Result<Taken, String> {
    let version = recorded.version();
    let kept = match store.load(version, &config.authority) {
        Ok(kept) => same_content(&kept, recorded).map(|()| kept),
        Err(e) => Err(e.to_string()),
    };
    let fetched = match kept {
        Ok(kept) => kept,
        Err(kept) => {
            let download = match document {
                Some(document) => fetch(source, document, version).await,
                None => fetch(source, &source.authority().await, version).await,
            };
            let fetched = download.map_err(|download| {
                format!(
                    "the kept copy of version {version} cannot be used: {kept}; \
                     and it cannot be downloaded: {download}"
                )
            })?;
            same_content(&fetched, recorded)?;
            keep(store, &fetched);
            fetched
        }
    };
    Ok(Taken {
        rules: rules_of(&fetched.bundle).await?,
        fetched,
        downloaded: false,
    })
}

/// A published version never changes: `fetched` must have the manifest
/// that is recorded for its version (`recorded`).
fn same_content(fetched: &Fetched, recorded: &RecordedVersion) -> Result<(), String> {
    if recorded.has_manifest(&fetched.manifest_sha256()) {
        return Ok(());
    }
    Err(format!(
        "version {} has another manifest than the one this connector uses; a published version \
         never changes",
        recorded.version()
    ))
}

/// Whether `bundle`, found by following `latest`, may take the place of
/// the version in use (`recorded`): see [`may_replace`]. A new version from
/// the future is refused: it would block every honest one after it (ADR
/// 0043, decision 11).
fn may_be_taken(bundle: &VerifiedBundle, recorded: Option<&RecordedVersion>) -> Result<(), String> {
    let now = now_secs();
    let is_new = recorded.is_none_or(|recorded| recorded.version() != bundle.version());
    if is_new && bundle::issued_in_the_future(bundle.issued(), now) {
        return Err(format!(
            "version {} is issued in the future ({})",
            bundle.version(),
            bundle.issued()
        ));
    }
    may_replace(recorded, &InUse::of(bundle), Move::Forward, now)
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
