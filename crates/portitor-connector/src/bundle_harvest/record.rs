// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! What the database records about the bundle version in use (TD-55, ADR
//! 0043), and the one rule for which version may take its place. Pure: the
//! store applies the rule inside its transaction
//! (`store/bundle_in_use.rs`).

use portitor_bundle::store::InUse;
use portitor_dcp::bundle;
use portitor_dsp::negotiation::provider::StoreError;

/// The version the connector uses, as its database records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedVersion {
    /// The version and its issue date.
    pub in_use: InUse,
    /// The SHA-256 of its `manifest.json`. A published version never
    /// changes, so another manifest under this name is refused. `None`:
    /// recorded before 1.8.
    pub manifest_sha256: Option<String>,
    /// The thumbprint (RFC 7638) of the authority's bundle key that
    /// verified it. For a copy from a cache it is the key it was kept with,
    /// which the next check compares with the authority's current one.
    /// `None`: recorded before 1.8.
    pub key_thumbprint: Option<String>,
    /// Set while the version is **not trusted**: the thumbprint of the
    /// authority's newer bundle key, which did not sign it.
    pub refused_by_key: Option<String>,
}

impl RecordedVersion {
    /// A version of which only the name and the date are known.
    #[must_use]
    pub fn unverified(in_use: InUse) -> Self {
        Self {
            in_use,
            manifest_sha256: None,
            key_thumbprint: None,
            refused_by_key: None,
        }
    }

    /// The version's name.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.in_use.version
    }

    /// Whether the authority's current bundle key did not sign it, as far
    /// as the connector knows.
    #[must_use]
    pub fn is_not_trusted(&self) -> bool {
        self.refused_by_key.is_some()
    }

    /// Whether a manifest with this SHA-256 is the recorded version's. An
    /// unknown digest (before 1.8) fits every manifest.
    #[must_use]
    pub fn has_manifest(&self, sha256: &str) -> bool {
        match &self.manifest_sha256 {
            Some(recorded) => recorded == sha256,
            None => true,
        }
    }
}

/// Why a version is to take the place of the recorded one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// It is the newest (`latest`): never one issued before the recorded
    /// one.
    Forward,
    /// The operator fixed it (`PORTITOR_BUNDLE_VERSION`): also an older
    /// one.
    Fixed,
}

/// Whether `to` may take the place of `recorded` at `now` (seconds since
/// 1970).
///
/// A version is never replaced by an older one, so whoever controls the
/// authority's host cannot move the connector back. The exception (ADR
/// 0043, decision 10): the recorded version is not trusted **and** issued
/// in the future. Only a leaked key makes such a version, and it would
/// block every honest one.
///
/// # Errors
/// Why it may not.
pub fn may_replace(
    recorded: Option<&RecordedVersion>,
    to: &InUse,
    why: Move,
    now: u64,
) -> Result<(), String> {
    let Some(recorded) = recorded else {
        return Ok(());
    };
    let current = &recorded.in_use;
    // both dates have the same fixed form, so their text compares as time
    let is_older = to.version != current.version && to.issued < current.issued;
    let blocks_honest_versions =
        recorded.is_not_trusted() && bundle::issued_in_the_future(&current.issued, now);
    if why == Move::Fixed || !is_older || blocks_honest_versions {
        return Ok(());
    }
    Err(format!(
        "version {} was issued {}, before version {} in use ({}); a version is never replaced by an older one",
        to.version, to.issued, current.version, current.issued
    ))
}

/// Port: the bundle version the connector uses, shared by all its
/// processes (TD-55). The connector's database is the adapter
/// (`store/bundle_in_use.rs`).
pub trait SharedBundleVersion: Send + Sync {
    /// The version recorded, if one was ever recorded.
    ///
    /// # Errors
    ///
    /// The database cannot be read.
    fn bundle_in_use(&self) -> Result<Option<RecordedVersion>, StoreError>;

    /// Records `to` as the version in use, if [`may_replace`] allows it.
    /// When `to` is the version already recorded, nothing is written: what
    /// is known about it changes only through
    /// [`SharedBundleVersion::update_bundle_in_use`]. Returns the version
    /// recorded after the call: `to`, or the one that stays.
    ///
    /// # Errors
    ///
    /// The database cannot be read or written; nothing was written.
    fn move_bundle_to(
        &self,
        to: &RecordedVersion,
        why: Move,
        now: u64,
    ) -> Result<RecordedVersion, StoreError>;

    /// Writes `new` in place of `seen`, if the database still records
    /// exactly `seen`: a compare-and-swap, so that a process that read an
    /// older state never undoes what another one found out. Returns
    /// whether it wrote.
    ///
    /// # Errors
    ///
    /// The database cannot be read or written; nothing was written.
    fn update_bundle_in_use(
        &self,
        seen: &RecordedVersion,
        new: &RecordedVersion,
    ) -> Result<bool, StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-06T12:00:00Z.
    const NOW: u64 = 1_796_558_400;

    fn in_use(version: &str, issued: &str) -> InUse {
        InUse {
            version: version.to_owned(),
            issued: issued.to_owned(),
        }
    }

    #[test]
    fn only_a_distrusted_version_from_the_future_gives_way_to_an_older_one() {
        let old = in_use("old", "2026-11-01T00:00:00Z");
        let current = "2026-12-01T00:00:00Z";
        let future = "2099-01-01T00:00:00Z";
        for (issued, not_trusted, allowed) in [
            (current, false, false),
            // not trusted alone is not enough: an old signature could be
            // served again during a change of the key
            (current, true, false),
            (future, false, false),
            (future, true, true),
        ] {
            let mut recorded = RecordedVersion::unverified(in_use("current", issued));
            recorded.refused_by_key = not_trusted.then(|| "key".to_owned());
            let answer = may_replace(Some(&recorded), &old, Move::Forward, NOW);
            assert_eq!(answer.is_ok(), allowed, "{issued} {not_trusted}");
            // the operator's choice
            assert!(may_replace(Some(&recorded), &old, Move::Fixed, NOW).is_ok());
        }
    }

    #[test]
    fn a_version_issued_later_or_at_the_same_time_is_taken() {
        let recorded = RecordedVersion::unverified(in_use("1", "2026-12-01T00:00:00Z"));
        for to in [
            in_use("2", "2026-12-01T00:00:01Z"),
            in_use("2", "2026-12-01T00:00:00Z"),
            // the same one
            in_use("1", "2026-12-01T00:00:00Z"),
        ] {
            assert!(may_replace(Some(&recorded), &to, Move::Forward, NOW).is_ok());
        }
        let first = in_use("1", "2026-12-01T00:00:00Z");
        assert!(may_replace(None, &first, Move::Forward, NOW).is_ok());
    }
}
