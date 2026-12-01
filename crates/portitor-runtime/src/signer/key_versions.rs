// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Which version of a key store's key signs at a given time (ADR 0033).
//! Pure: no I/O, no clock; the times come from the caller.
//!
//! A key store such as `OpenBao` keeps several versions of one key. A new
//! version (after a rotation) is listed in the DID document at once, but
//! signs only once it is older than the signing delay
//! (`PORTITOR_OPENBAO_SIGNING_DELAY_SECONDS`). Until then the version
//! before it signs. So a verifier that cached the DID document before
//! the rotation (for `PORTITOR_DID_CACHE_SECONDS` at another Portitor,
//! or its own cache time) still knows the key that signs.
//!
//! Each replica decides from the creation times the key store gives,
//! and its own clock: no state in the process decides which version
//! signs, so two replicas agree (ARCHITECTURE, principle 14), up to the
//! difference between their clocks (see [`signing_version`]).

/// One version of a key, as the key store lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionTime {
    /// The version number, from 1.
    pub number: u64,
    /// When the key store made it, in seconds since 1970 (UTC).
    pub created: i64,
}

/// The version that signs at `now` (seconds since 1970), among
/// `versions` (the live versions: those the DID document lists), when a
/// version may sign only from `min_signing` up (the key store refuses to
/// sign with an older one), and a new version waits `delay_seconds`.
///
/// The rule:
///
/// 1. Only versions from `min_signing` up can sign.
/// 2. Of those, the newest one that is at least `delay_seconds` old
///    signs.
/// 3. If none is that old, the oldest of them signs. This happens when
///    the key has only one version and it is new (nothing else can
///    sign), and when the operator raised the store's minimum version
///    (`min_decryption_version` or `min_encryption_version` in
///    `OpenBao`) above every version that is old enough. The operator
///    then chose to stop the older versions before the delay was over;
///    signing with the oldest version left is the closest to the rule,
///    and the alternative, not signing at all, would stop the
///    component.
///
/// Clocks: `created` comes from the key store's clock, `now` from ours.
/// If ours is ahead by `s` seconds, a new version signs `s` seconds
/// early (the delay is `s` shorter); if ours is behind, it signs later.
/// A creation time in the future counts as new. Two replicas whose
/// clocks differ may sign with different versions for that long; both
/// versions are listed in the DID document, so every signature still
/// verifies. Keep the clocks in sync (NTP), and the delay well above any
/// difference.
///
/// `None` when no version can sign (`versions` is empty, or all are
/// below `min_signing`).
#[must_use]
pub fn signing_version(
    versions: &[VersionTime],
    min_signing: u64,
    now: i64,
    delay_seconds: u64,
) -> Option<u64> {
    let delay = i64::try_from(delay_seconds).unwrap_or(i64::MAX);
    let mut newest_old_enough: Option<u64> = None;
    let mut oldest: Option<u64> = None;
    for version in versions {
        if version.number < min_signing {
            continue;
        }
        if oldest.is_none_or(|number| version.number < number) {
            oldest = Some(version.number);
        }
        // `saturating_sub`: a time far in the past or future cannot
        // overflow
        let age = now.saturating_sub(version.created);
        let old_enough = age >= delay;
        if old_enough && newest_old_enough.is_none_or(|number| version.number > number) {
            newest_old_enough = Some(version.number);
        }
    }
    newest_old_enough.or(oldest)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELAY: u64 = 300;
    const NOW: i64 = 1_800_000_000;

    fn version(number: u64, age: i64) -> VersionTime {
        VersionTime {
            number,
            created: NOW - age,
        }
    }

    #[test]
    fn one_version_signs_even_when_it_is_new() {
        assert_eq!(signing_version(&[version(1, 0)], 1, NOW, DELAY), Some(1));
        assert_eq!(signing_version(&[version(1, 9999)], 1, NOW, DELAY), Some(1));
    }

    #[test]
    fn a_new_version_signs_only_after_the_delay() {
        let versions = [version(1, 10_000), version(2, 10)];
        assert_eq!(signing_version(&versions, 1, NOW, DELAY), Some(1));
        // one second before the delay is over, then exactly at it
        let versions = [version(1, 10_000), version(2, 299)];
        assert_eq!(signing_version(&versions, 1, NOW, DELAY), Some(1));
        let versions = [version(1, 10_000), version(2, 300)];
        assert_eq!(signing_version(&versions, 1, NOW, DELAY), Some(2));
    }

    #[test]
    fn the_newest_version_old_enough_signs_whatever_the_order() {
        let versions = [version(3, 5), version(1, 9000), version(2, 600)];
        assert_eq!(signing_version(&versions, 1, NOW, DELAY), Some(2));
    }

    #[test]
    fn a_raised_minimum_stops_older_versions_even_before_the_delay() {
        // the operator raised min_decryption_version to 2 while version 2
        // is new: version 1 can no longer sign, so version 2 does
        let versions = [version(2, 10)];
        assert_eq!(signing_version(&versions, 2, NOW, DELAY), Some(2));
        // listed, but below the minimum for signing (OpenBao's
        // min_encryption_version)
        let versions = [version(1, 9000), version(2, 10), version(3, 5)];
        assert_eq!(signing_version(&versions, 2, NOW, DELAY), Some(2));
    }

    #[test]
    fn no_delay_means_the_newest_signs_at_once() {
        let versions = [version(1, 9000), version(2, 0)];
        assert_eq!(signing_version(&versions, 1, NOW, 0), Some(2));
    }

    #[test]
    fn a_creation_time_in_the_future_counts_as_new() {
        // the key store's clock is ahead of ours
        let versions = [version(1, 9000), version(2, -30)];
        assert_eq!(signing_version(&versions, 1, NOW, DELAY), Some(1));
        assert_eq!(signing_version(&versions, 1, NOW, 0), Some(1));
        // our clock 30 seconds ahead: version 2 signs 30 seconds early
        let versions = [version(1, 9000), version(2, 270)];
        assert_eq!(signing_version(&versions, 1, NOW + 30, DELAY), Some(2));
    }

    #[test]
    fn nothing_signs_without_a_version_at_or_above_the_minimum() {
        assert_eq!(signing_version(&[], 1, NOW, DELAY), None);
        assert_eq!(signing_version(&[version(1, 9000)], 2, NOW, DELAY), None);
    }

    #[test]
    fn extreme_times_do_not_overflow() {
        let versions = [
            VersionTime {
                number: 1,
                created: i64::MIN,
            },
            VersionTime {
                number: 2,
                created: i64::MAX,
            },
        ];
        assert_eq!(signing_version(&versions, 1, NOW, u64::MAX), Some(1));
        assert_eq!(signing_version(&versions, 1, i64::MIN, DELAY), Some(1));
    }
}
