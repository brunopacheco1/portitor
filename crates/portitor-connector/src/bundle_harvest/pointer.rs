// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Which version the authority names as its newest (ADR 0043, decisions 1
//! to 6), for a connector that follows `latest`.
//!
//! When the authority's DID document lists a pointer key, that is the
//! signed pointer `latest.jws`, which expires. Without one it is
//! `latest.json`, which is not signed. A pointer that is required but
//! cannot be used, or has expired, makes the bundle **stale**: the rules
//! stay, no new version is taken, and the run, the log and a gauge say so.
//! It never falls back to `latest.json`.

use std::sync::Arc;

use portitor_bundle::source::{BundleSource, BundleSourceError};
use portitor_dcp::DidDocument;
use portitor_dcp::bundle::{self, POINTER_FILE, Pointer, PointerKey, Validity};
use portitor_dsp::negotiation::provider::StoreError;

use super::record::{RecordedPointer, RecordedVersion, SharedBundleVersion};

/// The newest version, as the authority names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Newest {
    /// By `latest.json`: the authority uses no pointer.
    ByLatest(String),
    /// By its signed pointer, which may have expired.
    ByPointer(Pointer, Validity),
}

impl Newest {
    /// The version's name.
    pub(super) fn version(&self) -> &str {
        match self {
            Self::ByLatest(version) => version,
            Self::ByPointer(pointer, _) => &pointer.version,
        }
    }

    /// The SHA-256 its manifest must have: only a pointer says it.
    pub(super) fn manifest_sha256(&self) -> Option<&str> {
        match self {
            Self::ByLatest(_) => None,
            Self::ByPointer(pointer, _) => Some(&pointer.manifest_sha256),
        }
    }

    /// Whether a valid pointer that has not expired names it.
    pub(super) fn is_by_current_pointer(&self) -> bool {
        matches!(self, Self::ByPointer(_, Validity::Current))
    }

    /// Why no version may be taken from it, when the pointer has expired.
    pub(super) fn expired(&self) -> Option<String> {
        match self {
            Self::ByPointer(pointer, Validity::Expired) => Some(expired_at(pointer)),
            Self::ByPointer(_, Validity::Current) | Self::ByLatest(_) => None,
        }
    }
}

/// Why the newest version is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NotNamed {
    pub(super) why: String,
    /// The pointer is required and cannot be used: the bundle is stale.
    pub(super) is_stale: bool,
}

impl NotNamed {
    fn stale(why: &impl std::fmt::Display) -> Self {
        Self {
            why: format!("the authority's signed pointer cannot be used: {why}"),
            is_stale: true,
        }
    }

    fn other(why: String) -> Self {
        Self {
            why,
            is_stale: false,
        }
    }
}

/// What a check found wrong with the pointer, kept by the process until a
/// good one is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PointerProblem {
    why: String,
    /// When the pointer recorded at that time was signed, if there was one.
    known_issued: Option<String>,
}

impl PointerProblem {
    /// What is left to say after a check: `now_found`, or, when the check
    /// could not find out, what was said before.
    pub(super) fn after(
        before: Option<Self>,
        now_found: &Result<Newest, NotNamed>,
        known: Option<&RecordedPointer>,
    ) -> Option<Self> {
        match now_found {
            Ok(_) => None,
            Err(not_named) if not_named.is_stale => Some(Self {
                why: not_named.why.clone(),
                known_issued: known.map(|known| known.pointer.issued.clone()),
            }),
            Err(_) => before,
        }
    }
}

/// Why the bundle is stale at `now` (seconds since 1970), if it is: the
/// process's last check found a `problem` and no process has recorded a
/// later pointer since; or the `recorded` pointer has expired. The second
/// needs no answer from the authority, so an authority that cannot be
/// reached is noticed too.
pub(super) fn stale_because(
    recorded: Option<&RecordedPointer>,
    problem: Option<&PointerProblem>,
    now: u64,
) -> Option<String> {
    let recorded = recorded.map(|recorded| &recorded.pointer);
    if let Some(problem) = problem {
        let recorded_issued = recorded.map(|pointer| &pointer.issued);
        // both times have the same fixed form, so their text compares as
        // time; `None` is less than every time
        if recorded_issued <= problem.known_issued.as_ref() {
            return Some(problem.why.clone());
        }
    }
    match recorded {
        Some(pointer) if pointer.validity(now) == Ok(Validity::Expired) => {
            Some(expired_at(pointer))
        }
        Some(_) | None => None,
    }
}

fn expired_at(pointer: &Pointer) -> String {
    format!(
        "the authority's signed pointer expired at {}",
        pointer.expires
    )
}

/// What [`PointerCheck::run`] works with.
pub(super) struct PointerCheck<'a> {
    pub(super) authority: &'a str,
    pub(super) source: &'a dyn BundleSource,
    pub(super) shared: &'a dyn SharedBundleVersion,
    /// `PORTITOR_BUNDLE_REFRESH_SECONDS`.
    pub(super) refresh_seconds: u64,
}

impl PointerCheck<'_> {
    /// The newest version, by the pointer or by `latest.json`, whichever
    /// `document`, the authority's DID document, asks for.
    ///
    /// `known` is the pointer the database recorded **before** the document
    /// was read, `in_use` the version it records. A good pointer is recorded
    /// for every process, whether or not its version can be taken.
    pub(super) async fn run(
        &self,
        document: &Result<Arc<DidDocument>, BundleSourceError>,
        known: Option<&RecordedPointer>,
        in_use: Option<&RecordedVersion>,
        now: u64,
    ) -> Result<Newest, NotNamed> {
        let document = match document {
            Ok(document) => document,
            // it cannot be known whether a pointer is required: nothing is
            // taken, and a recorded pointer goes on towards its end
            Err(e) => return Err(NotNamed::other(e.to_string())),
        };
        let key = match bundle::pointer_key_from_document(document, self.authority) {
            PointerKey::Usable(key) => key,
            // never "no pointer": that would trust the unsigned latest.json
            PointerKey::Refused(why) => {
                return Err(NotNamed::stale(&format!("its key is refused: {why}")));
            }
            PointerKey::NotListed => {
                self.forget(known)?;
                return match self.source.latest().await {
                    Ok(version) => Ok(Newest::ByLatest(version)),
                    Err(e) => Err(NotNamed::other(format!("latest.json: {e}"))),
                };
            }
        };
        let jws = self
            .source
            .pointer()
            .await
            .map_err(|e| NotNamed::stale(&e))?;
        let pointer =
            bundle::verify_pointer(&jws, key, self.authority).map_err(|e| NotNamed::stale(&e))?;
        let validity = pointer.validity(now).map_err(|e| NotNamed::stale(&e))?;
        if let Some(in_use) = in_use
            && in_use.version() == pointer.version
            && !in_use.has_manifest(&pointer.manifest_sha256)
        {
            return Err(NotNamed::stale(&format!(
                "{POINTER_FILE} names version {} with another manifest than the one in use; a \
                 published version never changes",
                pointer.version
            )));
        }
        let read = RecordedPointer {
            pointer,
            key_thumbprint: key.thumbprint(),
        };
        let recorded = self
            .shared
            .record_bundle_pointer(&read)
            .map_err(cannot_record)?;
        if recorded != read {
            // a replay, or a cache: nothing is wrong until the recorded one
            // expires
            return Err(NotNamed::other(format!(
                "{POINTER_FILE} was signed at {}, before the one this connector took ({})",
                read.pointer.issued, recorded.pointer.issued
            )));
        }
        if known != Some(&read) {
            self.warn_if_read_too_seldom(&read.pointer);
        }
        Ok(Newest::ByPointer(read.pointer, validity))
    }

    /// The authority does not use a pointer (any more).
    fn forget(&self, known: Option<&RecordedPointer>) -> Result<(), NotNamed> {
        let Some(known) = known else {
            return Ok(());
        };
        if self
            .shared
            .forget_bundle_pointer(known)
            .map_err(cannot_record)?
        {
            tracing::warn!(
                "bundle: the authority does not use a signed pointer any more; following \
                 latest.json, which is not signed"
            );
        }
        Ok(())
    }

    /// A connector that looks less often than the pointer lives goes stale
    /// although nothing is wrong (decision 6).
    fn warn_if_read_too_seldom(&self, pointer: &Pointer) {
        // it was checked, so its times can be read
        let life = pointer.life_seconds().unwrap_or_default();
        let refresh = i64::try_from(self.refresh_seconds).unwrap_or(i64::MAX);
        if refresh == 0 || refresh > life {
            tracing::warn!(
                refresh_seconds = self.refresh_seconds,
                pointer_valid_seconds = life,
                "bundle: PORTITOR_BUNDLE_REFRESH_SECONDS is 0 or longer than the authority's \
                 signed pointer is valid: the bundle will be reported as stale although nothing \
                 is wrong"
            );
        }
    }
}

#[allow(clippy::needless_pass_by_value)] // used as map_err(cannot_record)
fn cannot_record(e: StoreError) -> NotNamed {
    NotNamed::other(format!(
        "the signed pointer cannot be recorded in the database: {}",
        e.0
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-06T12:00:00Z.
    const NOW: u64 = 1_796_558_400;
    const DAY: u64 = 86_400;

    fn recorded(issued: u64) -> RecordedPointer {
        let Ok(pointer) = Pointer::new("1", b"{}", issued, 7) else {
            panic!("not a pointer");
        };
        RecordedPointer {
            pointer,
            key_thumbprint: "key".to_owned(),
        }
    }

    fn problem_with(known: Option<&RecordedPointer>) -> Option<PointerProblem> {
        PointerProblem::after(None, &Err(NotNamed::stale(&"HTTP 404")), known)
    }

    #[test]
    fn a_problem_lasts_until_a_later_pointer_is_recorded() {
        let (first, later) = (recorded(NOW), recorded(NOW + 1));
        let problem = problem_with(Some(&first));
        assert!(stale_because(Some(&first), problem.as_ref(), NOW).is_some());
        // another process read a good one
        assert_eq!(stale_because(Some(&later), problem.as_ref(), NOW), None);
        // the first contact failed: no pointer is known
        let problem = problem_with(None);
        assert!(stale_because(None, problem.as_ref(), NOW).is_some());
        assert_eq!(stale_because(Some(&first), problem.as_ref(), NOW), None);
        // a check that could not find out changes nothing, a good one does
        let unreadable = Err(NotNamed::other("HTTP 502".to_owned()));
        let after = PointerProblem::after(problem.clone(), &unreadable, None);
        assert_eq!(after, problem);
        let good = Ok(Newest::ByLatest("1".to_owned()));
        assert_eq!(PointerProblem::after(problem, &good, None), None);
    }

    #[test]
    fn a_recorded_pointer_goes_stale_by_itself() {
        let pointer = recorded(NOW);
        let end = NOW + 7 * DAY;
        assert_eq!(stale_because(Some(&pointer), None, end + 60), None);
        assert!(stale_because(Some(&pointer), None, end + 61).is_some());
        assert_eq!(stale_because(None, None, end), None, "no pointer is used");
    }
}
