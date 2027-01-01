// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The bundle version the connector uses, in its database (TD-55, ADR
//! 0029): every process of the connector moves to it
//! (`crate::bundle_harvest`). Since 1.8 also the SHA-256 of its manifest,
//! the key that verified it, and whether it is still trusted (ADR 0043).
//! The last signed pointer to the newest version is beside it. The
//! bundle's files stay in each container's cache folder.

use portitor_bundle::store::InUse;
use portitor_dcp::bundle::Pointer;
use portitor_runtime::database::{DbError, Executor};
use portitor_runtime::values;

use super::{ConnectorStore, StoreError, err};
use crate::bundle_harvest::{
    Move, RecordedPointer, RecordedVersion, SharedBundleVersion, may_replace,
};

/// The recorded version, read through `db`: the database itself, or a
/// transaction.
fn recorded(db: &dyn Executor) -> Result<Option<RecordedVersion>, DbError> {
    let row = db.query_one(
        "SELECT version, issued, manifest_sha256, key_thumbprint, refused_by_key
         FROM bundle_in_use WHERE id = 1",
        values![],
    )?;
    match row {
        Some(row) => Ok(Some(RecordedVersion {
            in_use: InUse {
                version: row.get(0)?,
                issued: row.get(1)?,
            },
            manifest_sha256: row.get(2)?,
            key_thumbprint: row.get(3)?,
            refused_by_key: row.get(4)?,
        })),
        None => Ok(None),
    }
}

/// Records `to` in the transaction `tx`, as the only row.
fn record(tx: &dyn Executor, to: &RecordedVersion) -> Result<(), DbError> {
    let statements = [
        "UPDATE bundle_in_use SET version = $1, issued = $2, manifest_sha256 = $3,
             key_thumbprint = $4, refused_by_key = $5
         WHERE id = 1",
        "INSERT INTO bundle_in_use
             (id, version, issued, manifest_sha256, key_thumbprint, refused_by_key)
         VALUES (1, $1, $2, $3, $4, $5)",
    ];
    for statement in statements {
        let written = tx.execute(
            statement,
            values![
                &to.in_use.version,
                &to.in_use.issued,
                to.manifest_sha256.as_deref(),
                to.key_thumbprint.as_deref(),
                to.refused_by_key.as_deref()
            ],
        )?;
        // the row was there; otherwise the second statement adds it
        if written > 0 {
            break;
        }
    }
    Ok(())
}

/// The recorded pointer, read through `db`.
fn recorded_pointer(db: &dyn Executor) -> Result<Option<RecordedPointer>, DbError> {
    let row = db.query_one(
        "SELECT version, manifest_sha256, issued, expires, key_thumbprint
         FROM bundle_pointer WHERE id = 1",
        values![],
    )?;
    match row {
        Some(row) => Ok(Some(RecordedPointer {
            pointer: Pointer {
                version: row.get(0)?,
                manifest_sha256: row.get(1)?,
                issued: row.get(2)?,
                expires: row.get(3)?,
            },
            key_thumbprint: row.get(4)?,
        })),
        None => Ok(None),
    }
}

/// Removes the recorded pointer in the transaction `tx`.
fn remove_pointer(tx: &dyn Executor) -> Result<(), DbError> {
    tx.execute("DELETE FROM bundle_pointer WHERE id = 1", values![])?;
    Ok(())
}

impl SharedBundleVersion for ConnectorStore {
    fn bundle_in_use(&self) -> Result<Option<RecordedVersion>, StoreError> {
        recorded(self.database().as_ref()).map_err(err)
    }

    fn move_bundle_to(
        &self,
        to: &RecordedVersion,
        why: Move,
        now: u64,
    ) -> Result<RecordedVersion, StoreError> {
        // read and write in one transaction: two processes that take a new
        // version at once leave the one issued last
        self.transaction(|tx| {
            if let Some(current) = recorded(tx)? {
                let is_same = current.in_use.version == to.in_use.version;
                if is_same || may_replace(Some(&current), &to.in_use, why, now).is_err() {
                    return Ok(current);
                }
            }
            record(tx, to)?;
            Ok(to.clone())
        })
    }

    fn update_bundle_in_use(
        &self,
        seen: &RecordedVersion,
        new: &RecordedVersion,
    ) -> Result<bool, StoreError> {
        self.transaction(|tx| {
            if recorded(tx)?.as_ref() != Some(seen) {
                return Ok(false);
            }
            record(tx, new)?;
            Ok(true)
        })
    }

    fn bundle_pointer(&self) -> Result<Option<RecordedPointer>, StoreError> {
        recorded_pointer(self.database().as_ref()).map_err(err)
    }

    fn record_bundle_pointer(
        &self,
        read: &RecordedPointer,
        known_key: Option<&str>,
    ) -> Result<RecordedPointer, StoreError> {
        self.transaction(|tx| {
            if let Some(recorded) = recorded_pointer(tx)?
                && (recorded == *read || !read.may_replace(&recorded, known_key))
            {
                return Ok(recorded);
            }
            remove_pointer(tx)?;
            tx.execute(
                "INSERT INTO bundle_pointer
                     (id, version, manifest_sha256, issued, expires, key_thumbprint)
                 VALUES (1, $1, $2, $3, $4, $5)",
                values![
                    &read.pointer.version,
                    &read.pointer.manifest_sha256,
                    &read.pointer.issued,
                    &read.pointer.expires,
                    &read.key_thumbprint
                ],
            )?;
            Ok(read.clone())
        })
    }

    fn forget_bundle_pointer(&self, seen: &RecordedPointer) -> Result<bool, StoreError> {
        self.transaction(|tx| {
            if recorded_pointer(tx)?.as_ref() != Some(seen) {
                return Ok(false);
            }
            remove_pointer(tx)?;
            Ok(true)
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::store::on_every_database;

    /// 2026-12-06T12:00:00Z.
    const NOW: u64 = 1_796_558_400;

    fn version(version: &str, issued: &str) -> RecordedVersion {
        RecordedVersion {
            manifest_sha256: Some(format!("sha256 of {version}")),
            key_thumbprint: Some("key 1".to_owned()),
            ..RecordedVersion::unverified(InUse {
                version: version.to_owned(),
                issued: issued.to_owned(),
            })
        }
    }

    #[test]
    fn the_version_moves_forward_only_unless_fixed() {
        on_every_database(|store| {
            let forward = |to: &RecordedVersion| store.move_bundle_to(to, Move::Forward, NOW);
            assert_eq!(store.bundle_in_use().unwrap(), None);
            let first = version("2026.11.0", "2026-11-14T00:00:00Z");
            let newer = version("2026.12.0", "2026-12-01T00:00:00Z");
            assert_eq!(forward(&first).unwrap(), first);
            assert_eq!(forward(&newer).unwrap(), newer);
            // an older one is not taken: the answer is the version recorded
            assert_eq!(forward(&first).unwrap(), newer);
            assert_eq!(store.bundle_in_use().unwrap(), Some(newer));
            // a fixed version (PORTITOR_BUNDLE_VERSION) is the operator's
            // choice, also an older one
            let fixed = store.move_bundle_to(&first, Move::Fixed, NOW).unwrap();
            assert_eq!(fixed, first);
            assert_eq!(store.bundle_in_use().unwrap(), Some(first));
        });
    }

    /// A start from an old copy must not undo what another process found:
    /// a move to the version already recorded writes nothing.
    #[test]
    fn a_move_to_the_recorded_version_changes_nothing() {
        on_every_database(|store| {
            let mut recorded = version("1", "2026-11-14T00:00:00Z");
            recorded.refused_by_key = Some("key 2".to_owned());
            store.move_bundle_to(&recorded, Move::Forward, NOW).unwrap();
            let mut other = version("1", "2026-11-14T00:00:00Z");
            other.manifest_sha256 = Some("other content".to_owned());
            for why in [Move::Forward, Move::Fixed] {
                assert_eq!(store.move_bundle_to(&other, why, NOW).unwrap(), recorded);
            }
            assert_eq!(store.bundle_in_use().unwrap(), Some(recorded));
        });
    }

    /// The compare-and-swap: only the process that saw the current state
    /// writes, whatever field another one changed.
    #[test]
    fn an_update_needs_the_state_it_was_made_from() {
        on_every_database(|store| {
            let first = version("1", "2026-11-14T00:00:00Z");
            let mut not_trusted = first.clone();
            not_trusted.refused_by_key = Some("key 2".to_owned());
            // nothing recorded yet
            assert!(!store.update_bundle_in_use(&first, &not_trusted).unwrap());
            store.move_bundle_to(&first, Move::Forward, NOW).unwrap();
            assert!(store.update_bundle_in_use(&first, &not_trusted).unwrap());
            // a second process that still saw the first state
            let mut verified = first.clone();
            verified.key_thumbprint = Some("key 2".to_owned());
            assert!(!store.update_bundle_in_use(&first, &verified).unwrap());
            assert_eq!(store.bundle_in_use().unwrap(), Some(not_trusted.clone()));
            assert!(store.update_bundle_in_use(&not_trusted, &verified).unwrap());
            assert_eq!(store.bundle_in_use().unwrap(), Some(verified));
        });
    }

    fn pointer(issued: u64, key: &str) -> RecordedPointer {
        RecordedPointer {
            pointer: Pointer::new("1", b"{}", issued, 7).unwrap(),
            key_thumbprint: key.to_owned(),
        }
    }

    #[test]
    fn the_pointer_signed_last_stays_unless_the_key_changed() {
        on_every_database(|store| {
            let record = |read: &RecordedPointer, known_key: Option<&str>| {
                store.record_bundle_pointer(read, known_key).unwrap()
            };
            assert_eq!(store.bundle_pointer().unwrap(), None);
            let (first, later) = (pointer(NOW, "key 1"), pointer(NOW + 1, "key 1"));
            assert_eq!(record(&first, None), first);
            assert_eq!(record(&first, Some("key 1")), first);
            assert_eq!(record(&later, Some("key 1")), later);
            // one read by a replica in the other order, or a replay
            assert_eq!(record(&first, Some("key 1")), later);
            assert_eq!(store.bundle_pointer().unwrap(), Some(later));
            let new_key = pointer(NOW - 1, "key 2");
            assert_eq!(record(&new_key, Some("key 1")), new_key);
            // a process that read the DID document before the key changed,
            // or before the first pointer was recorded
            let of_the_old_key = pointer(NOW + 2, "key 1");
            for known_key in [Some("key 1"), None] {
                assert_eq!(record(&of_the_old_key, known_key), new_key);
            }
            assert_eq!(store.bundle_pointer().unwrap(), Some(new_key));
        });
    }

    /// A process with an older DID document, which asks for no pointer,
    /// does not remove what another one has just recorded.
    #[test]
    fn only_the_pointer_that_was_seen_is_forgotten() {
        on_every_database(|store| {
            let (seen, newer) = (pointer(NOW, "key 1"), pointer(NOW + 1, "key 1"));
            assert!(!store.forget_bundle_pointer(&seen).unwrap());
            store.record_bundle_pointer(&newer, None).unwrap();
            assert!(!store.forget_bundle_pointer(&seen).unwrap());
            assert_eq!(store.bundle_pointer().unwrap(), Some(newer.clone()));
            assert!(store.forget_bundle_pointer(&newer).unwrap());
            assert_eq!(store.bundle_pointer().unwrap(), None);
        });
    }
}
