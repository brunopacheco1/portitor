// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Adapter: the [`IssuerStore`] port in the issuer's database
//! ([`DatabaseStore`]), on PostgreSQL (several replicas) or a `SQLite`
//! file (one process). The schema is in `migrations.rs`.

use std::collections::BTreeSet;

use portitor_dcp::credential::Profile;
use portitor_dcp::issuance::STATUS_LIST_ENTRIES;
use portitor_dcp::message::RequestStatus;
use portitor_runtime::component_store::{ComponentSchema, ComponentStore};
use portitor_runtime::database::{Executor, Migrations, Row, from_db_int, to_db_int};
use portitor_runtime::system::random_below;
use portitor_runtime::values;
use serde_json::{Map, Value};

use super::migrations::MIGRATIONS;
use super::{
    CredentialRequest, Delivery, DeliveryState, IssueOutcome, IssueRules, IssuedCredential,
    IssuedWithDelivery, IssuerStore, Lease, Participant, Planned, Reservation, Revocation,
    SignedRequest, SignedStatusList, StoreError,
};

/// The columns of a participant, in the order of [`participant_from`]'s
/// reads.
const PARTICIPANT_COLUMNS: &str = "did, claims, registered_at";

/// The columns of an issued credential, in the order of
/// [`issued_from`]'s reads and of the `INSERT` in [`insert_issued`].
const ISSUED_COLUMNS: &str = "id, issuer_pid, holder_did, definition_id, credential_type, \
     profile, status_index, issued_at, expires_at, revoked_at";

/// The columns of a delivery, in the order of [`delivery_from`]'s reads:
/// the outbox `o` joined with its request `r`.
const DELIVERY_COLUMNS: &str =
    "o.issuer_pid, r.holder_did, r.access_token, o.message, o.attempts, o.next_attempt_at";

/// Names the issuer component's schema ([`MIGRATIONS`]) for the shared
/// [`ComponentStore`].
#[derive(Debug, Clone, Copy)]
pub struct IssuerSchema;

impl ComponentSchema for IssuerSchema {
    const MIGRATIONS: &'static Migrations = &MIGRATIONS;
}

/// Adapter: the store in the issuer component's database (PostgreSQL, or
/// a `SQLite` file), shared with the health check. `new`, `open`,
/// `in_memory`, `database`, `db` and the used token ids and leases are
/// written once, in `portitor-runtime` ([`ComponentStore`], TD-71); the
/// [`IssuerStore`] methods are below.
pub type DatabaseStore = ComponentStore<IssuerSchema>;

impl IssuerStore for DatabaseStore {
    fn add_participant(&self, participant: &Participant) -> Result<bool, StoreError> {
        let claims = to_json(&participant.claims)?;
        let added = self.db().execute(
            &format!(
                "INSERT INTO participant ({PARTICIPANT_COLUMNS}) VALUES ($1, $2, $3)
                 ON CONFLICT (did) DO NOTHING"
            ),
            values![
                &participant.did,
                claims,
                to_db_int(participant.registered_at)
            ],
        )?;
        Ok(added == 1)
    }

    fn participant(&self, did: &str) -> Result<Option<Participant>, StoreError> {
        let row = self.db().query_one(
            &format!("SELECT {PARTICIPANT_COLUMNS} FROM participant WHERE did = $1"),
            values![did],
        )?;
        row.as_ref().map(participant_from).transpose()
    }

    fn participants(&self) -> Result<Vec<Participant>, StoreError> {
        let rows = self.db().query(
            &format!("SELECT {PARTICIPANT_COLUMNS} FROM participant ORDER BY did"),
            values![],
        )?;
        rows.iter().map(participant_from).collect()
    }

    fn replace_claims(&self, did: &str, claims: &Map<String, Value>) -> Result<bool, StoreError> {
        let claims = to_json(claims)?;
        let replaced = self.db().execute(
            "UPDATE participant SET claims = $1 WHERE did = $2",
            values![claims, did],
        )?;
        Ok(replaced == 1)
    }

    fn delete_participant(&self, did: &str) -> Result<bool, StoreError> {
        let deleted = self
            .db()
            .execute("DELETE FROM participant WHERE did = $1", values![did])?;
        Ok(deleted == 1)
    }

    fn add_request(&self, request: &CredentialRequest) -> Result<bool, StoreError> {
        let ids = to_json(&request.credential_ids)?;
        let added = self.db().execute(
            "INSERT INTO credential_request (issuer_pid, holder_did, holder_pid, credential_ids,
                 access_token, status, received_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT DO NOTHING",
            values![
                &request.issuer_pid,
                &request.holder_did,
                &request.holder_pid,
                ids,
                request.access_token.as_deref(),
                request.status.as_str(),
                to_db_int(request.received_at)
            ],
        )?;
        Ok(added == 1)
    }

    fn request(&self, issuer_pid: &str) -> Result<Option<CredentialRequest>, StoreError> {
        let row = self.db().query_one(
            "SELECT issuer_pid, holder_did, holder_pid, credential_ids, access_token, status,
                 received_at FROM credential_request WHERE issuer_pid = $1",
            values![issuer_pid],
        )?;
        let Some(row) = row else {
            return Ok(None);
        };
        let ids: String = row.get(3)?;
        let status: String = row.get(5)?;
        Ok(Some(CredentialRequest {
            issuer_pid: row.get(0)?,
            holder_did: row.get(1)?,
            holder_pid: row.get(2)?,
            credential_ids: from_json(&ids)?,
            access_token: row.get(4)?,
            status: status_from_text(&status)?,
            received_at: from_db_int(row.get(6)?),
        }))
    }

    fn received_requests(&self) -> Result<Vec<String>, StoreError> {
        let rows = self.db().query(
            "SELECT issuer_pid FROM credential_request WHERE status = $1 ORDER BY received_at",
            values![RequestStatus::Received.as_str()],
        )?;
        let mut found = Vec::new();
        for row in &rows {
            found.push(row.get(0)?);
        }
        Ok(found)
    }

    fn reject(&self, issuer_pid: &str) -> Result<bool, StoreError> {
        let rejected = self.db().transaction(|tx| -> Result<_, StoreError> {
            // the access token is no longer needed: nothing is delivered;
            // a reservation ends with the request
            let changed = tx.execute(
                "UPDATE credential_request SET status = $2, access_token = NULL,
                         reserved_by = NULL, reserved_until = NULL
                     WHERE issuer_pid = $1 AND status = $3",
                values![
                    issuer_pid,
                    RequestStatus::Rejected.as_str(),
                    RequestStatus::Received.as_str()
                ],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            free_reserved_positions(tx, issuer_pid)?;
            Ok(true)
        })?;
        Ok(rejected)
    }

    fn reserve_issue(
        &self,
        issuer_pid: &str,
        planned: &[Planned],
        rules: IssueRules,
        reservation: &Lease,
    ) -> Result<Reservation, StoreError> {
        // One transaction: an `Err` (a `?`) writes nothing. It reads
        // first and writes only once the request is reserved.
        let outcome = self.db().transaction(|tx| -> Result<_, StoreError> {
            // 1. The request must still be RECEIVED, and no other try may
            // hold it.
            let Some(holder_did) = holder_if_free(tx, issuer_pid, rules.now)? else {
                return Ok(Reservation::NotReceived);
            };
            // 2. The holder must stay within its limit for each definition.
            if let Some(definition_id) = first_limit_reached(tx, &holder_did, planned, rules)? {
                return Ok(Reservation::LimitReached(definition_id));
            }
            // 3. One free status list position per credential.
            let positions = match choose_positions(tx, planned)? {
                Positions::Chosen(positions) => positions,
                Positions::ListFull(profile) => return Ok(Reservation::ListFull(profile)),
            };
            // 4. Reserve (compare-and-swap). Step 1 read it free in this
            // transaction, so this changes one row; should it not, the
            // `Err` rolls everything back.
            let taken = tx.execute(
                "UPDATE credential_request SET reserved_by = $2, reserved_until = $3
                     WHERE issuer_pid = $1 AND status = $4
                     AND (reserved_until IS NULL OR reserved_until <= $5)",
                values![
                    issuer_pid,
                    &reservation.owner,
                    to_db_int(reservation.until),
                    RequestStatus::Received.as_str(),
                    to_db_int(rules.now)
                ],
            )?;
            if taken != 1 {
                return Err(StoreError(format!(
                    "request {issuer_pid} was reserved by another try meanwhile"
                )));
            }
            // 5. The positions of an ended reservation of this request are
            // freed; the new ones are held.
            free_reserved_positions(tx, issuer_pid)?;
            for (credential, position) in planned.iter().zip(&positions) {
                tx.execute(
                    "INSERT INTO reserved_position (profile, status_index, issuer_pid)
                         VALUES ($1, $2, $3)",
                    values![credential.profile.alias(), to_db_int(*position), issuer_pid],
                )?;
            }
            Ok(Reservation::Reserved(positions))
        })?;
        Ok(outcome)
    }

    fn complete_issue(
        &self,
        issuer_pid: &str,
        owner: &str,
        planned: &[Planned],
        rules: IssueRules,
        signed: &SignedRequest,
    ) -> Result<IssueOutcome, StoreError> {
        let outcome = self.db().transaction(|tx| -> Result<_, StoreError> {
            // 1. Still RECEIVED, and still reserved by this try.
            let Some(holder_did) = holder_if_reserved_by(tx, issuer_pid, owner)? else {
                return Ok(IssueOutcome::NotReceived);
            };
            // 2. Another request of the holder may have been issued
            // since the reservation: the limit is checked again.
            if let Some(definition_id) = first_limit_reached(tx, &holder_did, planned, rules)? {
                return Ok(IssueOutcome::LimitReached(definition_id));
            }
            // 3. Write (compare-and-swap on the reservation): the request
            // is ISSUED, the credentials recorded, the message in the
            // outbox.
            let changed = tx.execute(
                "UPDATE credential_request SET status = $3, delivery = $4,
                         reserved_by = NULL, reserved_until = NULL
                     WHERE issuer_pid = $1 AND reserved_by = $2 AND status = $5",
                values![
                    issuer_pid,
                    owner,
                    RequestStatus::Issued.as_str(),
                    DeliveryState::Pending.text(),
                    RequestStatus::Received.as_str()
                ],
            )?;
            if changed != 1 {
                return Err(StoreError(format!(
                    "the reservation of request {issuer_pid} ended meanwhile"
                )));
            }
            free_reserved_positions(tx, issuer_pid)?;
            for credential in &signed.records {
                insert_issued(tx, credential)?;
            }
            tx.execute(
                "INSERT INTO outbox (issuer_pid, message, attempts, next_attempt_at)
                     VALUES ($1, $2, 0, $3)",
                values![issuer_pid, &signed.message_json, to_db_int(rules.now)],
            )?;
            Ok(IssueOutcome::Issued)
        })?;
        Ok(outcome)
    }

    fn release_issue(&self, issuer_pid: &str, owner: &str) -> Result<bool, StoreError> {
        let released = self.db().transaction(|tx| -> Result<_, StoreError> {
            let changed = tx.execute(
                "UPDATE credential_request SET reserved_by = NULL, reserved_until = NULL
                     WHERE issuer_pid = $1 AND reserved_by = $2",
                values![issuer_pid, owner],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            free_reserved_positions(tx, issuer_pid)?;
            Ok(true)
        })?;
        Ok(released)
    }

    fn due_deliveries(&self, now: u64) -> Result<Vec<Delivery>, StoreError> {
        let rows = self.db().query(
            &format!(
                "SELECT {DELIVERY_COLUMNS}
                 FROM outbox o JOIN credential_request r ON r.issuer_pid = o.issuer_pid
                 WHERE o.next_attempt_at <= $1 ORDER BY o.next_attempt_at, o.issuer_pid"
            ),
            values![to_db_int(now)],
        )?;
        rows.iter().map(delivery_from).collect()
    }

    fn claim_due_delivery(&self, now: u64, lease: Lease) -> Result<Option<Delivery>, StoreError> {
        let claimed = self.db().transaction(|tx| -> Result<_, StoreError> {
            let Some(issuer_pid) = oldest_free_delivery(tx, now)? else {
                return Ok(None);
            };
            // compare-and-swap: the lease is taken only if the delivery
            // is still due and free. Another process that took it first
            // makes this change no row (or, on PostgreSQL, makes the
            // transaction collide and run again)
            let taken = tx.execute(
                "UPDATE outbox SET lease_holder = $2, lease_until = $3
                     WHERE issuer_pid = $1 AND next_attempt_at <= $4
                     AND (lease_until IS NULL OR lease_until <= $4)",
                values![
                    &issuer_pid,
                    &lease.owner,
                    to_db_int(lease.until),
                    to_db_int(now)
                ],
            )?;
            if taken == 0 {
                return Ok(None);
            }
            delivery(tx, &issuer_pid)
        })?;
        Ok(claimed)
    }

    fn next_delivery_at(&self) -> Result<Option<u64>, StoreError> {
        // a delivery that another process holds is not due before its
        // lease ends, nor before the leases on the other deliveries to
        // the same holder DID end (R-44): the latest of these times.
        // `own` is the later of the delivery's time and its own lease;
        // `others` the last lease on another delivery to the holder
        // (NULL when none: a comparison with NULL is not true)
        let row = self.db().query_one(
            "SELECT MIN(CASE WHEN others > own THEN others ELSE own END) FROM (
                 SELECT CASE WHEN o.lease_until > o.next_attempt_at THEN o.lease_until
                             ELSE o.next_attempt_at END AS own,
                        (SELECT MAX(b.lease_until) FROM outbox b
                             JOIN credential_request br ON br.issuer_pid = b.issuer_pid
                             WHERE br.holder_did = r.holder_did
                             AND b.issuer_pid <> o.issuer_pid) AS others
                 FROM outbox o JOIN credential_request r ON r.issuer_pid = o.issuer_pid
             ) AS times",
            values![],
        )?;
        let next: Option<i64> = match row {
            Some(row) => row.get(0)?,
            None => None,
        };
        Ok(next.map(from_db_int))
    }

    fn retry_later(
        &self,
        issuer_pid: &str,
        owner: &str,
        attempts: u32,
        next_attempt_at: u64,
    ) -> Result<bool, StoreError> {
        let changed = self.db().execute(
            "UPDATE outbox SET attempts = $3, next_attempt_at = $4,
                     lease_holder = NULL, lease_until = NULL
                 WHERE issuer_pid = $1 AND lease_holder = $2",
            values![issuer_pid, owner, attempts, to_db_int(next_attempt_at)],
        )?;
        Ok(changed == 1)
    }

    fn end_delivery(
        &self,
        issuer_pid: &str,
        owner: &str,
        state: DeliveryState,
    ) -> Result<bool, StoreError> {
        let ended = self.db().transaction(|tx| -> Result<_, StoreError> {
            let removed = tx.execute(
                "DELETE FROM outbox WHERE issuer_pid = $1 AND lease_holder = $2",
                values![issuer_pid, owner],
            )?;
            if removed == 0 {
                // another process holds it now: it records the end
                return Ok(false);
            }
            tx.execute(
                "UPDATE credential_request SET delivery = $2, access_token = NULL
                     WHERE issuer_pid = $1",
                values![issuer_pid, state.text()],
            )?;
            Ok(true)
        })?;
        Ok(ended)
    }

    fn issued(&self, holder: Option<&str>) -> Result<Vec<IssuedWithDelivery>, StoreError> {
        let rows = self.db().query(
            "SELECT c.id, c.issuer_pid, c.holder_did, c.definition_id, c.credential_type,
                 c.profile, c.status_index, c.issued_at, c.expires_at, c.revoked_at,
                 r.delivery
                 FROM issued_credential c
                 JOIN credential_request r ON r.issuer_pid = c.issuer_pid
                 WHERE CAST($1 AS TEXT) IS NULL OR c.holder_did = $1
                 ORDER BY c.issued_at DESC, c.id",
            values![holder],
        )?;
        let mut found = Vec::new();
        for row in &rows {
            // `issue` sets `delivery` together with the credentials, so it
            // is never NULL here; should it be, the delivery has not
            // ended, which is what PENDING means
            let delivery: Option<String> = row.get(10)?;
            found.push(IssuedWithDelivery {
                credential: issued_from(row)?,
                delivery: DeliveryState::from_text(delivery.as_deref().unwrap_or("PENDING"))?,
            });
        }
        Ok(found)
    }

    fn revoke(&self, id: &str, now: u64) -> Result<Revocation, StoreError> {
        let outcome = self.db().transaction(|tx| -> Result<_, StoreError> {
            let found = tx.query_one(
                "SELECT profile, revoked_at FROM issued_credential WHERE id = $1",
                values![id],
            )?;
            let Some(found) = found else {
                return Ok(Revocation::NotFound);
            };
            let profile = profile_from_text(&found.get::<String>(0)?)?;
            if found.get::<Option<i64>>(1)?.is_some() {
                return Ok(Revocation::AlreadyRevoked(profile));
            }
            tx.execute(
                "UPDATE issued_credential SET revoked_at = $2 WHERE id = $1",
                values![id, to_db_int(now)],
            )?;
            Ok(Revocation::Revoked(profile))
        })?;
        Ok(outcome)
    }

    fn revoked_indexes(&self, profile: Profile) -> Result<Vec<u64>, StoreError> {
        revoked_positions(self.db(), profile)
    }

    fn status_list(&self, profile: Profile) -> Result<Option<SignedStatusList>, StoreError> {
        let row = self.db().query_one(
            "SELECT credential, kid, revoked_count FROM status_list WHERE profile = $1",
            values![profile.alias()],
        )?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(SignedStatusList {
            credential: row.get(0)?,
            kid: row.get(1)?,
            revoked_count: from_db_int(row.get(2)?),
        }))
    }

    fn store_status_list(
        &self,
        profile: Profile,
        list: &SignedStatusList,
    ) -> Result<bool, StoreError> {
        // compare-and-swap in one statement: a list built from fewer
        // revocations never replaces one built from more
        let stored = self.db().execute(
            "INSERT INTO status_list (profile, credential, kid, revoked_count)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (profile) DO UPDATE
                     SET credential = excluded.credential, kid = excluded.kid,
                         revoked_count = excluded.revoked_count
                     WHERE status_list.revoked_count <= excluded.revoked_count",
            values![
                profile.alias(),
                &list.credential,
                &list.kid,
                to_db_int(list.revoked_count)
            ],
        )?;
        Ok(stored == 1)
    }
}

/// Frees the status list positions a reservation of request
/// `issuer_pid` held.
fn free_reserved_positions(tx: &dyn Executor, issuer_pid: &str) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM reserved_position WHERE issuer_pid = $1",
        values![issuer_pid],
    )?;
    Ok(())
}

/// The positions of the revoked credentials of `profile`, in order.
fn revoked_positions(tx: &dyn Executor, profile: Profile) -> Result<Vec<u64>, StoreError> {
    let rows = tx.query(
        "SELECT status_index FROM issued_credential
             WHERE profile = $1 AND revoked_at IS NOT NULL ORDER BY status_index",
        values![profile.alias()],
    )?;
    let mut found = Vec::new();
    for row in &rows {
        found.push(from_db_int(row.get(0)?));
    }
    Ok(found)
}

/// The `issuer_pid` of the oldest delivery due at `now` whose lease, if
/// any, has ended, and whose holder DID has no other delivery under a
/// lease that has not ended (R-44). On PostgreSQL the claim runs at the
/// `SERIALIZABLE` level: two replicas that each read "no lease for this
/// holder" and each take a different delivery to it collide, and one
/// runs again (and then finds the other's lease).
fn oldest_free_delivery(tx: &dyn Executor, now: u64) -> Result<Option<String>, StoreError> {
    let row = tx.query_one(
        "SELECT o.issuer_pid FROM outbox o
             JOIN credential_request r ON r.issuer_pid = o.issuer_pid
             WHERE o.next_attempt_at <= $1
             AND (o.lease_until IS NULL OR o.lease_until <= $1)
             AND NOT EXISTS (
                 SELECT 1 FROM outbox busy
                     JOIN credential_request br ON br.issuer_pid = busy.issuer_pid
                     WHERE br.holder_did = r.holder_did AND busy.lease_until > $1)
             ORDER BY o.next_attempt_at, o.issuer_pid LIMIT 1",
        values![to_db_int(now)],
    )?;
    Ok(row.map(|row| row.get(0)).transpose()?)
}

/// The delivery of request `issuer_pid`, if it is in the outbox.
fn delivery(tx: &dyn Executor, issuer_pid: &str) -> Result<Option<Delivery>, StoreError> {
    let row = tx.query_one(
        &format!(
            "SELECT {DELIVERY_COLUMNS}
             FROM outbox o JOIN credential_request r ON r.issuer_pid = o.issuer_pid
             WHERE o.issuer_pid = $1"
        ),
        values![issuer_pid],
    )?;
    row.as_ref().map(delivery_from).transpose()
}

/// A delivery from a row with the [`DELIVERY_COLUMNS`], in their order.
fn delivery_from(row: &Row) -> Result<Delivery, StoreError> {
    let attempts: i64 = row.get(4)?;
    Ok(Delivery {
        issuer_pid: row.get(0)?,
        holder_did: row.get(1)?,
        access_token: row.get(2)?,
        message: row.get(3)?,
        attempts: u32::try_from(attempts).unwrap_or(u32::MAX),
        next_attempt_at: from_db_int(row.get(5)?),
    })
}

/// Writes one issued credential.
fn insert_issued(tx: &dyn Executor, credential: &IssuedCredential) -> Result<(), StoreError> {
    tx.execute(
        &format!(
            "INSERT INTO issued_credential ({ISSUED_COLUMNS})
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"
        ),
        values![
            &credential.id,
            &credential.issuer_pid,
            &credential.holder_did,
            &credential.definition_id,
            &credential.credential_type,
            credential.profile.alias(),
            to_db_int(credential.status_index),
            to_db_int(credential.issued_at),
            to_db_int(credential.expires_at),
            credential.revoked_at.map(to_db_int)
        ],
    )?;
    Ok(())
}

/// The holder DID of request `issuer_pid` if the request is still
/// `RECEIVED` and not reserved, or its reservation has ended at `now`;
/// `None` if it is unknown, decided already, or another try holds it.
fn holder_if_free(
    tx: &dyn Executor,
    issuer_pid: &str,
    now: u64,
) -> Result<Option<String>, StoreError> {
    let row = tx.query_one(
        "SELECT holder_did FROM credential_request
             WHERE issuer_pid = $1 AND status = $2
             AND (reserved_until IS NULL OR reserved_until <= $3)",
        values![issuer_pid, RequestStatus::Received.as_str(), to_db_int(now)],
    )?;
    Ok(row.map(|row| row.get(0)).transpose()?)
}

/// The holder DID of request `issuer_pid` if the request is still
/// `RECEIVED` and reserved by `owner` (whether or not the reservation
/// has ended: until another try takes it over, it is still this one's).
fn holder_if_reserved_by(
    tx: &dyn Executor,
    issuer_pid: &str,
    owner: &str,
) -> Result<Option<String>, StoreError> {
    let row = tx.query_one(
        "SELECT holder_did FROM credential_request
             WHERE issuer_pid = $1 AND status = $2 AND reserved_by = $3",
        values![issuer_pid, RequestStatus::Received.as_str(), owner],
    )?;
    Ok(row.map(|row| row.get(0)).transpose()?)
}

/// The first planned definition of which the holder already has
/// [`IssueRules::max_active_per_holder`] active credentials, if any.
fn first_limit_reached(
    tx: &dyn Executor,
    holder_did: &str,
    planned: &[Planned],
    rules: IssueRules,
) -> Result<Option<String>, StoreError> {
    for credential in planned {
        let active = active_credentials(tx, holder_did, &credential.definition_id, rules.now)?;
        if active >= rules.max_active_per_holder {
            return Ok(Some(credential.definition_id.clone()));
        }
    }
    Ok(None)
}

/// What [`choose_positions`] found.
enum Positions {
    /// One free position per planned credential, in the same order.
    Chosen(Vec<u64>),
    /// The status list of this profile has no free position.
    ListFull(Profile),
}

/// One free status list position per planned credential.
fn choose_positions(tx: &dyn Executor, planned: &[Planned]) -> Result<Positions, StoreError> {
    let mut positions: Vec<u64> = Vec::new();
    for credential in planned {
        let taken_here: Vec<u64> = positions_in(planned, &positions, credential.profile);
        match free_position(tx, credential.profile, &taken_here, STATUS_LIST_ENTRIES)? {
            Some(position) => positions.push(position),
            None => return Ok(Positions::ListFull(credential.profile)),
        }
    }
    Ok(Positions::Chosen(positions))
}

/// How many credentials of `definition_id` the holder has that are
/// neither revoked nor expired at `now`.
fn active_credentials(
    tx: &dyn Executor,
    holder_did: &str,
    definition_id: &str,
    now: u64,
) -> Result<u64, StoreError> {
    let row = tx.query_one(
        "SELECT COUNT(*) FROM issued_credential
             WHERE holder_did = $1 AND definition_id = $2
             AND revoked_at IS NULL AND expires_at > $3",
        values![holder_did, definition_id, to_db_int(now)],
    )?;
    let count: i64 = match row {
        Some(row) => row.get(0)?,
        None => 0,
    };
    Ok(from_db_int(count))
}

/// The positions already chosen in this request for credentials of
/// `profile` (two definitions may share a profile, and so a list).
fn positions_in(planned: &[Planned], chosen: &[u64], profile: Profile) -> Vec<u64> {
    let mut taken = Vec::new();
    for (credential, position) in planned.iter().zip(chosen) {
        if credential.profile == profile {
            taken.push(*position);
        }
    }
    taken
}

/// How many random positions are tried before the free ones are counted.
/// Until a list is nearly full, one or two tries find a free position.
const RANDOM_TRIES: usize = 32;

/// A random free position below `entries` in the status list of
/// `profile`, other than `taken_here`; `None` if there is none.
fn free_position(
    tx: &dyn Executor,
    profile: Profile,
    taken_here: &[u64],
    entries: u64,
) -> Result<Option<u64>, StoreError> {
    for _ in 0..RANDOM_TRIES {
        let candidate = random_below(entries);
        if !taken_here.contains(&candidate) && !is_recorded(tx, profile, candidate)? {
            return Ok(Some(candidate));
        }
    }
    // the list is nearly full (or unlucky): read every taken position
    // (given to a credential, or held by a reservation) and pick one of
    // the free ones at random
    let mut taken: BTreeSet<u64> = taken_here.iter().copied().collect();
    let rows = tx.query(
        "SELECT status_index FROM issued_credential WHERE profile = $1
         UNION SELECT status_index FROM reserved_position WHERE profile = $1",
        values![profile.alias()],
    )?;
    for row in &rows {
        taken.insert(from_db_int(row.get(0)?));
    }
    let free = entries.saturating_sub(u64::try_from(taken.len()).unwrap_or(u64::MAX));
    if free == 0 {
        return Ok(None);
    }
    Ok(nth_free(&taken, entries, random_below(free)))
}

/// Whether a credential of `profile` has `position` in its status list,
/// or a reservation holds it.
fn is_recorded(tx: &dyn Executor, profile: Profile, position: u64) -> Result<bool, StoreError> {
    let found = tx.query_one(
        "SELECT 1 FROM issued_credential WHERE profile = $1 AND status_index = $2
         UNION SELECT 1 FROM reserved_position WHERE profile = $1 AND status_index = $2",
        values![profile.alias(), to_db_int(position)],
    )?;
    Ok(found.is_some())
}

/// The `n`th position (from 0) below `entries` that is not in `taken`.
fn nth_free(taken: &BTreeSet<u64>, entries: u64, n: u64) -> Option<u64> {
    let mut skipped = 0;
    for position in 0..entries {
        if taken.contains(&position) {
            continue;
        }
        if skipped == n {
            return Some(position);
        }
        skipped += 1;
    }
    None
}

/// An issued credential from a row with the [`ISSUED_COLUMNS`], in their
/// order.
fn issued_from(row: &Row) -> Result<IssuedCredential, StoreError> {
    let profile: String = row.get(5)?;
    let revoked_at: Option<i64> = row.get(9)?;
    Ok(IssuedCredential {
        id: row.get(0)?,
        issuer_pid: row.get(1)?,
        holder_did: row.get(2)?,
        definition_id: row.get(3)?,
        credential_type: row.get(4)?,
        profile: profile_from_text(&profile)?,
        status_index: from_db_int(row.get(6)?),
        issued_at: from_db_int(row.get(7)?),
        expires_at: from_db_int(row.get(8)?),
        revoked_at: revoked_at.map(from_db_int),
    })
}

/// A participant from a row with the [`PARTICIPANT_COLUMNS`], in their
/// order.
fn participant_from(row: &Row) -> Result<Participant, StoreError> {
    let claims: String = row.get(1)?;
    Ok(Participant {
        did: row.get(0)?,
        claims: from_json(&claims)?,
        registered_at: from_db_int(row.get(2)?),
    })
}

fn status_from_text(text: &str) -> Result<RequestStatus, StoreError> {
    RequestStatus::from_name(text)
        .ok_or_else(|| StoreError(format!("unknown request status {text}")))
}

fn profile_from_text(text: &str) -> Result<Profile, StoreError> {
    Profile::from_alias(text).ok_or_else(|| StoreError(format!("unknown profile {text}")))
}

fn to_json(value: &impl serde::Serialize) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(|e| StoreError(e.to_string()))
}

fn from_json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, StoreError> {
    serde_json::from_str(text).map_err(|e| StoreError(e.to_string()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;

    use portitor_runtime::database::{Database, DatabaseSetting};

    use super::*;
    use crate::store::migrations::{POSTGRES_MIGRATIONS, SQLITE_MIGRATIONS};
    use portitor_runtime::testing::{databases, schema};
    use portitor_runtime::used_tokens::UsedTokenStore;
    use std::path::Path;

    const HOLDER: &str = "did:web:holder.example";

    fn request(issuer_pid: &str, holder_pid: &str) -> CredentialRequest {
        CredentialRequest {
            issuer_pid: issuer_pid.to_owned(),
            holder_did: HOLDER.to_owned(),
            holder_pid: holder_pid.to_owned(),
            credential_ids: vec!["membership-vc11".to_owned()],
            access_token: Some("token".to_owned()),
            status: RequestStatus::Received,
            received_at: 100,
        }
    }

    fn credential(id: &str, issuer_pid: &str, index: u64) -> IssuedCredential {
        IssuedCredential {
            id: id.to_owned(),
            issuer_pid: issuer_pid.to_owned(),
            holder_did: HOLDER.to_owned(),
            definition_id: "membership-vc11".to_owned(),
            credential_type: "MembershipCredential".to_owned(),
            profile: Profile::Vc11,
            status_index: index,
            issued_at: 100,
            expires_at: 200,
            revoked_at: None,
        }
    }

    fn planned(definition_id: &str, profile: Profile) -> Planned {
        Planned {
            definition_id: definition_id.to_owned(),
            profile,
        }
    }

    const RULES: IssueRules = IssueRules {
        max_active_per_holder: 10,
        now: 100,
    };

    /// The "signed" credentials of request `issuer_pid`, one per planned
    /// one, at `positions`.
    fn signed(issuer_pid: &str, planned: &[Planned], positions: &[u64]) -> SignedRequest {
        let mut credentials = Vec::new();
        for (one, position) in planned.iter().zip(positions) {
            let mut record = credential(&new_id(), issuer_pid, *position);
            record.definition_id.clone_from(&one.definition_id);
            record.profile = one.profile;
            credentials.push(record);
        }
        SignedRequest {
            records: credentials,
            message_json: "{}".to_owned(),
        }
    }

    /// Issues the request in the three steps (reserve, "sign", complete),
    /// and returns the outcome and the positions given. A refused
    /// reservation is returned as the outcome it leads to.
    fn issue_as(
        store: &dyn IssuerStore,
        issuer_pid: &str,
        planned: &[Planned],
        rules: IssueRules,
    ) -> (IssueOutcome, Vec<u64>) {
        let owner = format!("try-{}", new_id());
        let reservation = lease(&owner, rules.now + 30);
        let positions = match store
            .reserve_issue(issuer_pid, planned, rules, &reservation)
            .unwrap()
        {
            Reservation::Reserved(positions) => positions,
            Reservation::NotReceived => return (IssueOutcome::NotReceived, Vec::new()),
            Reservation::LimitReached(id) => return (IssueOutcome::LimitReached(id), Vec::new()),
            Reservation::ListFull(profile) => panic!("list {profile:?} full"),
        };
        let records = signed(issuer_pid, planned, &positions);
        let outcome = store
            .complete_issue(issuer_pid, &owner, planned, rules, &records)
            .unwrap();
        (outcome, positions)
    }

    fn new_id() -> String {
        portitor_runtime::system::new_uuid()
    }

    /// "Signs" the status list of `profile` with the key `kid` from the
    /// revoked credentials, as the issuer does, and stores it; returns
    /// whether it was stored. The "credential" names the profile and the
    /// revoked positions, so a test can read what was signed.
    fn store_list(store: &dyn IssuerStore, profile: Profile, kid: &str) -> bool {
        let revoked = store.revoked_indexes(profile).unwrap();
        let list = list_of(profile, kid, &revoked);
        store.store_status_list(profile, &list).unwrap()
    }

    /// The "signed" list of `profile` with `revoked`, by `kid`.
    fn list_of(profile: Profile, kid: &str, revoked: &[u64]) -> SignedStatusList {
        SignedStatusList {
            credential: format!("{}:{revoked:?}", profile.alias()),
            kid: kid.to_owned(),
            revoked_count: u64::try_from(revoked.len()).unwrap(),
        }
    }

    /// The lease or reservation of `owner` until `until`.
    fn lease(owner: &str, until: u64) -> Lease {
        Lease {
            owner: owner.to_owned(),
            until,
        }
    }

    /// Every database the tests run on, each with a store.
    fn stores() -> Vec<DatabaseStore> {
        databases::all(&MIGRATIONS)
            .into_iter()
            .map(|db| DatabaseStore::new(Arc::new(db)))
            .collect()
    }

    /// Run by [`check`]: the outbox of request `i-1`, issued at 100, is
    /// claimed, tried, retried and delivered.
    fn check_outbox(store: &dyn IssuerStore) {
        assert_eq!(store.next_delivery_at().unwrap(), Some(100));
        assert!(store.due_deliveries(99).unwrap().is_empty());
        assert_eq!(
            store.claim_due_delivery(99, lease("p-1", 129)).unwrap(),
            None
        );
        let due = store.due_deliveries(100).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].holder_did, HOLDER);
        assert_eq!(due[0].access_token.as_deref(), Some("token"));
        let claimed = store.claim_due_delivery(100, lease("p-1", 130)).unwrap();
        assert_eq!(claimed.as_ref(), due.first());
        assert!(store.retry_later("i-1", "p-1", 1, 160).unwrap());
        assert!(store.due_deliveries(150).unwrap().is_empty());
        assert_eq!(store.due_deliveries(160).unwrap()[0].attempts, 1);
        let listed = store.issued(Some(HOLDER)).unwrap();
        assert_eq!(listed[0].delivery, DeliveryState::Pending);
        let claimed = store.claim_due_delivery(160, lease("p-1", 190)).unwrap();
        assert_eq!(claimed.unwrap().attempts, 1);
        assert!(
            store
                .end_delivery("i-1", "p-1", DeliveryState::Delivered)
                .unwrap()
        );
        assert_eq!(store.next_delivery_at().unwrap(), None);
    }

    /// Runs every operation; returns the status list position of the one
    /// credential issued and revoked.
    fn check(store: &dyn IssuerStore) -> u64 {
        // participants
        let mut claims = Map::new();
        claims.insert("role".to_owned(), Value::from("provider"));
        let participant = Participant {
            did: HOLDER.to_owned(),
            claims,
            registered_at: 50,
        };
        assert!(store.add_participant(&participant).unwrap());
        assert!(!store.add_participant(&participant).unwrap(), "exists");
        assert_eq!(
            store.participant(HOLDER).unwrap(),
            Some(participant.clone())
        );
        assert_eq!(
            store.participants().unwrap(),
            std::slice::from_ref(&participant)
        );
        // new claims replace the old ones; the registration time stays
        let mut new_claims = Map::new();
        new_claims.insert("role".to_owned(), Value::from("consumer"));
        assert!(store.replace_claims(HOLDER, &new_claims).unwrap());
        assert!(
            !store
                .replace_claims("did:web:unknown", &new_claims)
                .unwrap()
        );
        let replaced = store.participant(HOLDER).unwrap().unwrap();
        assert_eq!(replaced.claims, new_claims);
        assert_eq!(replaced.registered_at, 50);
        assert!(store.replace_claims(HOLDER, &participant.claims).unwrap());

        // a request, its duplicate, and its decision
        assert!(store.add_request(&request("i-1", "h-1")).unwrap());
        assert!(
            !store.add_request(&request("i-2", "h-1")).unwrap(),
            "same holderPid"
        );
        let mut other_holder = request("i-3", "h-1");
        other_holder.holder_did = "did:web:other.example".to_owned();
        assert!(store.add_request(&other_holder).unwrap());
        assert_eq!(store.received_requests().unwrap(), ["i-1", "i-3"]);
        assert!(store.reject("i-3").unwrap());
        assert!(!store.reject("i-3").unwrap(), "decided already");
        let rejected = store.request("i-3").unwrap().unwrap();
        assert_eq!(rejected.status, RequestStatus::Rejected);
        assert_eq!(rejected.access_token, None);

        let vc11 = [planned("membership-vc11", Profile::Vc11)];
        let (outcome, given) = issue_as(store, "i-1", &vc11, RULES);
        assert_eq!(outcome, IssueOutcome::Issued);
        let position = given[0];
        assert!(position < STATUS_LIST_ENTRIES);
        let again = store.reserve_issue("i-1", &vc11, RULES, &lease("t-2", 130));
        assert_eq!(again.unwrap(), Reservation::NotReceived);
        let id = store.issued(None).unwrap()[0].credential.id.clone();
        assert_eq!(
            store.request("i-1").unwrap().unwrap().status,
            RequestStatus::Issued
        );

        check_outbox(store);
        assert_eq!(store.request("i-1").unwrap().unwrap().access_token, None);

        // listing and revocation
        assert_eq!(store.issued(None).unwrap().len(), 1);
        assert!(
            store
                .issued(Some("did:web:other.example"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store.issued(Some(HOLDER)).unwrap()[0].delivery,
            DeliveryState::Delivered
        );
        assert_eq!(
            store.revoke(&id, 150).unwrap(),
            Revocation::Revoked(Profile::Vc11)
        );
        assert!(store_list(store, Profile::Vc11, "k-1"));
        assert_eq!(
            store.revoke(&id, 160).unwrap(),
            Revocation::AlreadyRevoked(Profile::Vc11)
        );
        assert_eq!(store.revoke("c-x", 160).unwrap(), Revocation::NotFound);
        assert_eq!(store.revoked_indexes(Profile::Vc11).unwrap(), [position]);
        let list = store.status_list(Profile::Vc11).unwrap().unwrap();
        assert_eq!(list.credential, format!("vc11-sl2021/jwt:[{position}]"));
        assert_eq!(list.kid, "k-1");
        assert_eq!(list.revoked_count, 1);
        assert_eq!(store.status_list(Profile::Vc20).unwrap(), None);
        assert!(store.revoked_indexes(Profile::Vc20).unwrap().is_empty());
        assert_eq!(
            store.issued(None).unwrap()[0].credential.revoked_at,
            Some(150)
        );

        // deleting a participant keeps what it was issued
        assert!(store.delete_participant(HOLDER).unwrap());
        assert!(!store.delete_participant(HOLDER).unwrap());
        assert_eq!(store.issued(None).unwrap().len(), 1);
        position
    }

    #[test]
    fn on_every_database() {
        for store in stores() {
            check(&store);
        }
    }

    /// The PostgreSQL schema is the one the `SQLite` migrations end
    /// with: tables, columns, types, NOT NULL, primary keys and unique
    /// indexes.
    #[test]
    fn both_schemas_have_the_same_tables_and_columns() {
        let Some(postgres) = databases::fresh_postgres(&MIGRATIONS) else {
            return;
        };
        let sqlite = Database::in_memory(&MIGRATIONS).unwrap();
        assert_eq!(schema::tables(&postgres), schema::tables(&sqlite));
    }

    /// The file of `path` as the database setting.
    fn file(path: &Path) -> DatabaseSetting {
        DatabaseSetting::SqliteFile(path.to_owned())
    }

    #[test]
    fn in_a_file_that_is_opened_again() {
        let dir = std::env::temp_dir().join(format!(
            "portitor-issuer-store-{}",
            new_id().trim_start_matches("urn:uuid:")
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("issuer.db");
        let position = check(&DatabaseStore::open(&file(&path)).unwrap());
        let again = DatabaseStore::open(&file(&path)).unwrap();
        assert_eq!(again.revoked_indexes(Profile::Vc11).unwrap(), [position]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The migrations of 1.2 (the last release before PostgreSQL).
    const MIGRATIONS_OF_1_2: usize = 1;

    /// A file written by 1.2, with a participant, an issued request whose
    /// delivery waits in the outbox, and a revoked credential, opens with
    /// 1.3: the rows read back; the outbox row, which has no lease
    /// columns in 1.2 (NULL now), is claimed; the status list, which 1.2
    /// did not store, is signed at start with the revocation.
    #[test]
    fn a_file_of_1_2_opens_and_works() {
        let dir = portitor_runtime::testing::TempDir::new("issuer-file-of-1-2");
        let path = dir.path().join("issuer.db");
        let conn =
            portitor_runtime::sqlite::open(Some(&path), &SQLITE_MIGRATIONS[..MIGRATIONS_OF_1_2])
                .unwrap();
        conn.execute_batch(
            "INSERT INTO participant (did, claims, registered_at)
                 VALUES ('did:web:holder.example', '{\"memberOf\":\"ds\"}', 50);
             INSERT INTO credential_request (issuer_pid, holder_did, holder_pid,
                 credential_ids, access_token, status, delivery, received_at)
                 VALUES ('i-1', 'did:web:holder.example', 'h-1', '[\"membership-vc11\"]',
                     'token', 'ISSUED', 'PENDING', 100);
             INSERT INTO issued_credential (id, issuer_pid, holder_did, definition_id,
                 credential_type, profile, status_index, issued_at, expires_at, revoked_at)
                 VALUES ('urn:uuid:c-1', 'i-1', 'did:web:holder.example', 'membership-vc11',
                     'MembershipCredential', 'vc11-sl2021/jwt', 7, 100, 200, 150);
             INSERT INTO outbox (issuer_pid, message, attempts, next_attempt_at)
                 VALUES ('i-1', '{}', 2, 120);",
        )
        .unwrap();
        drop(conn);

        let store = DatabaseStore::open(&file(&path)).unwrap();
        let participant = store.participant(HOLDER).unwrap().unwrap();
        assert_eq!(participant.registered_at, 50);
        let request = store.request("i-1").unwrap().unwrap();
        assert_eq!(request.status, RequestStatus::Issued);
        assert_eq!(request.access_token.as_deref(), Some("token"));
        let issued = store.issued(Some(HOLDER)).unwrap();
        assert_eq!(issued.len(), 1);
        assert_eq!(issued[0].credential.revoked_at, Some(150));
        assert_eq!(issued[0].delivery, DeliveryState::Pending);
        assert_eq!(store.revoked_indexes(Profile::Vc11).unwrap(), [7]);
        // the outbox row of 1.2 is due and free
        assert_eq!(store.next_delivery_at().unwrap(), Some(120));
        let claimed = store.claim_due_delivery(130, lease("p-1", 160)).unwrap();
        let claimed = claimed.unwrap();
        assert_eq!((claimed.issuer_pid.as_str(), claimed.attempts), ("i-1", 2));
        assert!(
            store
                .end_delivery("i-1", "p-1", DeliveryState::Delivered)
                .unwrap()
        );
        // 1.2 stored no status list: signed at start, with the revocation
        assert_eq!(store.status_list(Profile::Vc11).unwrap(), None);
        assert!(store_list(&store, Profile::Vc11, "k-1"));
        let list = store.status_list(Profile::Vc11).unwrap().unwrap();
        assert_eq!(list.credential, "vc11-sl2021/jwt:[7]");
    }

    /// The migrations of 1.5 (the last release before signing outside
    /// transactions).
    const MIGRATIONS_OF_1_5: usize = 2;

    /// The rows of a database written by 1.5: a request still RECEIVED,
    /// an issued and revoked credential, and the list stored with that
    /// revocation (built from one revoked credential).
    const ROWS_OF_1_5: &str = "INSERT INTO participant (did, claims, registered_at)
             VALUES ('did:web:holder.example', '{}', 50);
         INSERT INTO credential_request (issuer_pid, holder_did, holder_pid,
             credential_ids, access_token, status, delivery, received_at)
             VALUES ('i-1', 'did:web:holder.example', 'h-1', '[\"membership-vc11\"]',
                 NULL, 'ISSUED', 'DELIVERED', 100);
         INSERT INTO credential_request (issuer_pid, holder_did, holder_pid,
             credential_ids, access_token, status, received_at)
             VALUES ('i-2', 'did:web:holder.example', 'h-2', '[\"membership-vc11\"]',
                 'token', 'RECEIVED', 110);
         INSERT INTO issued_credential (id, issuer_pid, holder_did, definition_id,
             credential_type, profile, status_index, issued_at, expires_at, revoked_at)
             VALUES ('urn:uuid:c-1', 'i-1', 'did:web:holder.example', 'membership-vc11',
                 'MembershipCredential', 'vc11-sl2021/jwt', 7, 100, 200, 150);
         INSERT INTO status_list (profile, credential, kid)
             VALUES ('vc11-sl2021/jwt', 'vc11-sl2021/jwt:[7]', 'k-1');";

    /// What a database of 1.5 holds after the migrations of 1.6, and that
    /// it works: the stored list counts its revocation (so a list built
    /// from none does not replace it), and the waiting request is issued
    /// in three steps.
    fn check_database_of_1_5(store: &DatabaseStore) {
        let list = store.status_list(Profile::Vc11).unwrap().unwrap();
        assert_eq!(list.revoked_count, 1);
        assert!(
            !store
                .store_status_list(Profile::Vc11, &list_of(Profile::Vc11, "k-0", &[]))
                .unwrap()
        );
        assert_eq!(store.received_requests().unwrap(), ["i-2"]);
        let vc11 = [planned("membership-vc11", Profile::Vc11)];
        let (outcome, positions) = issue_as(store, "i-2", &vc11, RULES);
        assert_eq!(outcome, IssueOutcome::Issued);
        assert_ne!(positions, [7]);
        assert_eq!(store.issued(None).unwrap().len(), 2);
    }

    #[test]
    fn a_file_of_1_5_opens_and_works() {
        let dir = portitor_runtime::testing::TempDir::new("issuer-file-of-1-5");
        let path = dir.path().join("issuer.db");
        let conn =
            portitor_runtime::sqlite::open(Some(&path), &SQLITE_MIGRATIONS[..MIGRATIONS_OF_1_5])
                .unwrap();
        conn.execute_batch(ROWS_OF_1_5).unwrap();
        drop(conn);
        check_database_of_1_5(&DatabaseStore::open(&file(&path)).unwrap());
    }

    /// The same on PostgreSQL: a schema of 1.5 (its one migration) with
    /// its rows, then the migrations of 1.6.
    #[test]
    fn a_postgres_database_of_1_5_opens_and_works() {
        let Some(url) = databases::postgres_url() else {
            return;
        };
        let settings = databases::fresh_postgres_settings(&url);
        let of_1_5 = Migrations {
            component: MIGRATIONS.component,
            sqlite: &SQLITE_MIGRATIONS[..MIGRATIONS_OF_1_5],
            postgres: &POSTGRES_MIGRATIONS[..1],
        };
        let setting = DatabaseSetting::Postgres(Box::new(settings));
        let old = Database::open(&setting, &of_1_5).unwrap();
        old.transaction(|tx| -> Result<_, StoreError> {
            for statement in ROWS_OF_1_5.split(';') {
                if !statement.trim().is_empty() {
                    tx.execute(statement, values![])?;
                }
            }
            Ok(())
        })
        .unwrap();
        drop(old);
        check_database_of_1_5(&DatabaseStore::open(&setting).unwrap());
    }

    /// Issuing in three steps: a reservation holds the request and its
    /// positions; another try neither reserves nor completes it while it
    /// lasts; a failed signing (a released reservation) writes nothing;
    /// a reservation whose process stopped ends at its time, and the next
    /// try takes the request, with new positions, and frees the old ones.
    #[test]
    fn a_reservation_holds_a_request_until_it_ends() {
        for store in stores() {
            a_reservation_holds_a_request_until_it_ends_on(&store);
        }
    }

    fn a_reservation_holds_a_request_until_it_ends_on(store: &DatabaseStore) {
        let vc11 = [planned("membership-vc11", Profile::Vc11)];
        store.add_request(&request("i-1", "h-1")).unwrap();
        let first = store
            .reserve_issue("i-1", &vc11, RULES, &lease("t-1", 130))
            .unwrap();
        let Reservation::Reserved(held) = first else {
            panic!("{first:?}");
        };
        // another try, before the reservation ends: refused
        let at_129 = IssueRules { now: 129, ..RULES };
        let second = store.reserve_issue("i-1", &vc11, at_129, &lease("t-2", 159));
        assert_eq!(second.unwrap(), Reservation::NotReceived);
        // a try that does not hold it cannot complete it
        let other = signed("i-1", &vc11, &held);
        let outcome = store.complete_issue("i-1", "t-2", &vc11, RULES, &other);
        assert_eq!(outcome.unwrap(), IssueOutcome::NotReceived);
        assert!(store.issued(None).unwrap().is_empty());
        // the held position goes to no other request
        let rows = store
            .db()
            .query("SELECT status_index FROM reserved_position", values![])
            .unwrap();
        assert_eq!(rows.len(), 1);
        store
            .db()
            .transaction(|tx| -> Result<_, StoreError> {
                assert!(is_recorded(tx, Profile::Vc11, held[0])?);
                Ok(())
            })
            .unwrap();

        // signing failed: released, nothing written, positions free
        assert!(store.release_issue("i-1", "t-1").unwrap());
        assert!(!store.release_issue("i-1", "t-1").unwrap());
        assert_eq!(store.received_requests().unwrap(), ["i-1"]);
        assert_eq!(reserved_count(store), 0);

        // t-3 reserves and stops; at 160 its reservation has ended
        let third = store
            .reserve_issue("i-1", &vc11, RULES, &lease("t-3", 130))
            .unwrap();
        assert!(matches!(third, Reservation::Reserved(_)), "{third:?}");
        let at_160 = IssueRules { now: 160, ..RULES };
        let fourth = store
            .reserve_issue("i-1", &vc11, at_160, &lease("t-4", 190))
            .unwrap();
        let Reservation::Reserved(positions) = fourth else {
            panic!("{fourth:?}");
        };
        // the positions of t-3 were freed: only t-4's are held
        assert_eq!(reserved_count(store), 1);
        // t-3 comes back late: it holds the request no more
        let late = signed("i-1", &vc11, &positions);
        let outcome = store.complete_issue("i-1", "t-3", &vc11, at_160, &late);
        assert_eq!(outcome.unwrap(), IssueOutcome::NotReceived);
        assert!(!store.release_issue("i-1", "t-3").unwrap());
        // t-4 completes: issued, positions no longer reserved but taken
        let records = signed("i-1", &vc11, &positions);
        let outcome = store.complete_issue("i-1", "t-4", &vc11, at_160, &records);
        assert_eq!(outcome.unwrap(), IssueOutcome::Issued);
        assert_eq!(reserved_count(store), 0);
        assert_eq!(
            store.request("i-1").unwrap().unwrap().status,
            RequestStatus::Issued
        );
        assert_eq!(
            store.issued(None).unwrap()[0].credential.status_index,
            positions[0]
        );
        // a rejected request frees what it held
        store.add_request(&request("i-2", "h-2")).unwrap();
        store
            .reserve_issue("i-2", &vc11, RULES, &lease("t-5", 130))
            .unwrap();
        assert!(store.reject("i-2").unwrap());
        assert_eq!(reserved_count(store), 0);
    }

    /// How many status list positions reservations hold.
    fn reserved_count(store: &DatabaseStore) -> usize {
        store
            .db()
            .query("SELECT status_index FROM reserved_position", values![])
            .unwrap()
            .len()
    }

    /// The limit is checked again when a request is completed: two
    /// requests reserved at once, with room for one more credential, end
    /// with one issued.
    #[test]
    fn the_limit_holds_for_requests_reserved_at_once() {
        for store in stores() {
            let rules = IssueRules {
                max_active_per_holder: 1,
                now: 100,
            };
            let vc11 = [planned("membership-vc11", Profile::Vc11)];
            let mut held = Vec::new();
            for pid in ["i-1", "i-2"] {
                store.add_request(&request(pid, pid)).unwrap();
                let reserved = store
                    .reserve_issue(pid, &vc11, rules, &lease(pid, 130))
                    .unwrap();
                let Reservation::Reserved(positions) = reserved else {
                    panic!("{reserved:?}");
                };
                held.push(positions);
            }
            let first =
                store.complete_issue("i-1", "i-1", &vc11, rules, &signed("i-1", &vc11, &held[0]));
            assert_eq!(first.unwrap(), IssueOutcome::Issued);
            let second =
                store.complete_issue("i-2", "i-2", &vc11, rules, &signed("i-2", &vc11, &held[1]));
            assert_eq!(
                second.unwrap(),
                IssueOutcome::LimitReached("membership-vc11".to_owned())
            );
            assert_eq!(store.issued(None).unwrap().len(), 1);
        }
    }

    #[test]
    fn the_limit_counts_active_credentials_of_one_definition() {
        for store in stores() {
            the_limit_counts_active_credentials_of_one_definition_on(&store);
        }
    }

    fn the_limit_counts_active_credentials_of_one_definition_on(store: &DatabaseStore) {
        let rules = IssueRules {
            max_active_per_holder: 2,
            now: 100,
        };
        let vc11 = [planned("membership-vc11", Profile::Vc11)];
        for (pid, expected) in [
            ("i-1", IssueOutcome::Issued),
            ("i-2", IssueOutcome::Issued),
            (
                "i-3",
                IssueOutcome::LimitReached("membership-vc11".to_owned()),
            ),
        ] {
            store.add_request(&request(pid, pid)).unwrap();
            assert_eq!(issue_as(store, pid, &vc11, rules).0, expected, "{pid}");
        }
        // nothing was written for i-3: it is still RECEIVED
        assert_eq!(store.received_requests().unwrap(), ["i-3"]);
        // another definition has its own count
        let vc20 = [planned("membership-vc20", Profile::Vc20)];
        store.add_request(&request("i-4", "i-4")).unwrap();
        assert_eq!(issue_as(store, "i-4", &vc20, rules).0, IssueOutcome::Issued);
        // a revoked credential, and an expired one, no longer count
        let first = store.issued(None).unwrap();
        let revoked = first
            .iter()
            .find(|record| record.credential.issuer_pid == "i-1")
            .unwrap();
        store.revoke(&revoked.credential.id, 100).unwrap();
        assert_eq!(issue_as(store, "i-3", &vc11, rules).0, IssueOutcome::Issued);
        store.add_request(&request("i-5", "i-5")).unwrap();
        let later = IssueRules {
            max_active_per_holder: 2,
            now: 200,
        };
        assert_eq!(issue_as(store, "i-5", &vc11, later).0, IssueOutcome::Issued);
    }

    #[test]
    fn positions_are_random_distinct_and_never_wasted() {
        for store in stores() {
            positions_are_random_distinct_and_never_wasted_on(&store);
        }
    }

    fn positions_are_random_distinct_and_never_wasted_on(store: &DatabaseStore) {
        // two definitions in one list get two positions
        let both = [
            planned("membership-a", Profile::Vc11),
            planned("membership-b", Profile::Vc11),
        ];
        store.add_request(&request("i-1", "h-1")).unwrap();
        let (outcome, positions) = issue_as(store, "i-1", &both, RULES);
        assert_eq!(outcome, IssueOutcome::Issued);
        assert_ne!(positions[0], positions[1]);
        // random: forty credentials are not at 0..40
        let rules = IssueRules {
            max_active_per_holder: 100,
            now: 100,
        };
        let mut seen = BTreeSet::new();
        for n in 0..20 {
            let pid = format!("r-{n}");
            store.add_request(&request(&pid, &pid)).unwrap();
            let (_, given) = issue_as(store, &pid, &both, rules);
            seen.extend(given);
        }
        assert_eq!(seen.len(), 40, "never the same position twice");
        assert!(seen.iter().any(|position| *position >= 40));
        // a failed signing (the reservation released) writes nothing
        store.add_request(&request("i-2", "h-2")).unwrap();
        let reserved = store
            .reserve_issue("i-2", &both, rules, &lease("t-1", 130))
            .unwrap();
        assert!(matches!(reserved, Reservation::Reserved(_)));
        assert!(store.release_issue("i-2", "t-1").unwrap());
        assert_eq!(store.received_requests().unwrap(), ["i-2"]);
        assert_eq!(store.issued(None).unwrap().len(), 42);
        assert_eq!(reserved_count(store), 0);
    }

    #[test]
    fn a_full_list_gives_no_position() {
        for store in stores() {
            store.add_request(&request("i-1", "h-1")).unwrap();
            store
                .db()
                .transaction(|tx| -> Result<_, StoreError> {
                    for position in [0, 1, 3] {
                        insert_issued(tx, &credential(&new_id(), "i-1", position))?;
                    }
                    // a list of 4 with 0, 1 and 3 taken: only 2 is free,
                    // then none
                    for _ in 0..5 {
                        assert_eq!(free_position(tx, Profile::Vc11, &[], 4)?, Some(2));
                    }
                    assert_eq!(free_position(tx, Profile::Vc11, &[2], 4)?, None);
                    // the other profile's list is empty
                    assert!(free_position(tx, Profile::Vc20, &[], 4)?.is_some());
                    Ok(())
                })
                .unwrap();
        }
    }

    /// A delivery is sent by one process at a time: the one that claimed
    /// it holds it until its lease ends, then another may take it over.
    #[test]
    fn a_delivery_is_held_by_one_process_until_its_lease_ends() {
        for store in stores() {
            store.add_request(&request("i-1", "h-1")).unwrap();
            let vc11 = [planned("membership-vc11", Profile::Vc11)];
            issue_as(&store, "i-1", &vc11, RULES);
            let first = store.claim_due_delivery(100, lease("p-1", 130)).unwrap();
            assert_eq!(first.unwrap().issuer_pid, "i-1");
            // p-2 finds nothing free, and waits for the lease to end
            assert_eq!(
                store.claim_due_delivery(100, lease("p-2", 130)).unwrap(),
                None
            );
            assert_eq!(
                store.claim_due_delivery(129, lease("p-2", 159)).unwrap(),
                None
            );
            assert_eq!(store.next_delivery_at().unwrap(), Some(130));
            // p-1 stopped: at 130 its lease has ended, and p-2 takes over
            let taken = store.claim_due_delivery(130, lease("p-2", 160)).unwrap();
            assert_eq!(taken.unwrap().issuer_pid, "i-1");
            // p-1 comes back late: it holds the delivery no more, so it
            // changes nothing
            assert!(!store.retry_later("i-1", "p-1", 1, 200).unwrap());
            assert!(
                !store
                    .end_delivery("i-1", "p-1", DeliveryState::Failed)
                    .unwrap()
            );
            assert_eq!(store.due_deliveries(130).unwrap()[0].attempts, 0);
            // p-2 records its try; the lease ends with it
            assert!(store.retry_later("i-1", "p-2", 1, 140).unwrap());
            assert_eq!(store.next_delivery_at().unwrap(), Some(140));
            let again = store.claim_due_delivery(140, lease("p-1", 170)).unwrap();
            assert_eq!(again.unwrap().attempts, 1);
            assert!(
                store
                    .end_delivery("i-1", "p-1", DeliveryState::Delivered)
                    .unwrap()
            );
            assert_eq!(store.next_delivery_at().unwrap(), None);
            let listed = store.issued(None).unwrap();
            assert_eq!(listed[0].delivery, DeliveryState::Delivered);
        }
    }

    /// A list built from fewer revocations never replaces one built from
    /// more: two revocations signed at once, stored in either order, end
    /// with the list that has both. The same revocations signed by a new
    /// key replace the list.
    #[test]
    fn a_status_list_never_goes_back() {
        for store in stores() {
            assert!(store_list(&store, Profile::Vc11, "k-1"));
            let first = store.status_list(Profile::Vc11).unwrap().unwrap();
            assert_eq!(first.credential, "vc11-sl2021/jwt:[]");
            assert_eq!(first.revoked_count, 0);
            store.add_request(&request("i-1", "h-1")).unwrap();
            let both = [
                planned("membership-a", Profile::Vc11),
                planned("membership-b", Profile::Vc11),
            ];
            let (_, positions) = issue_as(&store, "i-1", &both, RULES);
            let ids: Vec<String> = store
                .issued(None)
                .unwrap()
                .into_iter()
                .map(|record| record.credential.id)
                .collect();
            // revoked, not signed yet (signing failed): the list stays
            store.revoke(&ids[0], 150).unwrap();
            let after_one = store.revoked_indexes(Profile::Vc11).unwrap();
            assert_eq!(store.status_list(Profile::Vc11).unwrap().unwrap(), first);
            // the second revocation's list is stored first; the first's,
            // built from fewer, comes too late and is not stored
            store.revoke(&ids[1], 150).unwrap();
            assert!(store_list(&store, Profile::Vc11, "k-1"));
            let late = list_of(Profile::Vc11, "k-1", &after_one);
            assert!(!store.store_status_list(Profile::Vc11, &late).unwrap());
            let mut sorted = positions.clone();
            sorted.sort_unstable();
            let list = store.status_list(Profile::Vc11).unwrap().unwrap();
            assert_eq!(list.credential, format!("vc11-sl2021/jwt:{sorted:?}"));
            assert_eq!(list.revoked_count, 2);
            // a new key: the same revocations, signed again, replace it
            assert!(store_list(&store, Profile::Vc11, "k-2"));
            let list = store.status_list(Profile::Vc11).unwrap().unwrap();
            assert_eq!(list.kid, "k-2");
            assert_eq!(list.credential, format!("vc11-sl2021/jwt:{sorted:?}"));
        }
    }

    /// R-44: never two deliveries to one holder DID at once. A second
    /// delivery to the holder is not claimed while the first is held, and
    /// is due when that lease ends; a delivery to another holder is.
    #[test]
    fn one_holder_gets_one_delivery_at_a_time() {
        for store in stores() {
            one_holder_gets_one_delivery_at_a_time_on(&store);
        }
    }

    fn one_holder_gets_one_delivery_at_a_time_on(store: &DatabaseStore) {
        let vc11 = [planned("membership-vc11", Profile::Vc11)];
        let rules = IssueRules {
            max_active_per_holder: 100,
            now: 100,
        };
        for pid in ["i-1", "i-2"] {
            store.add_request(&request(pid, pid)).unwrap();
            issue_as(store, pid, &vc11, rules);
        }
        let mut other = request("i-3", "i-3");
        other.holder_did = "did:web:other.example".to_owned();
        store.add_request(&other).unwrap();
        issue_as(store, "i-3", &vc11, rules);

        let first = store.claim_due_delivery(100, lease("p-1", 130)).unwrap();
        assert_eq!(first.unwrap().issuer_pid, "i-1");
        // i-2 goes to the same holder: skipped, by this replica or another
        let second = store.claim_due_delivery(100, lease("p-2", 130)).unwrap();
        assert_eq!(second.unwrap().issuer_pid, "i-3");
        assert_eq!(
            store.claim_due_delivery(100, lease("p-1", 130)).unwrap(),
            None
        );
        // i-2 is due when the lease on i-1 ends (i-3's lease too)
        assert_eq!(store.next_delivery_at().unwrap(), Some(130));
        // i-1 recorded: i-2 can go
        assert!(store.retry_later("i-1", "p-1", 1, 200).unwrap());
        let third = store.claim_due_delivery(100, lease("p-2", 130)).unwrap();
        assert_eq!(third.unwrap().issuer_pid, "i-2");
        // a lease that ended does not hold the holder back: p-3 stops
        // while it holds i-2, and at 110 p-4 takes i-2 over
        assert!(store.retry_later("i-2", "p-2", 1, 100).unwrap());
        assert!(
            store
                .end_delivery("i-3", "p-2", DeliveryState::Delivered)
                .unwrap()
        );
        let taken = store.claim_due_delivery(100, lease("p-3", 110)).unwrap();
        assert_eq!(taken.unwrap().issuer_pid, "i-2");
        let taken_over = store.claim_due_delivery(110, lease("p-4", 140)).unwrap();
        assert_eq!(taken_over.unwrap().issuer_pid, "i-2");
        assert_eq!(
            store.claim_due_delivery(110, lease("p-5", 140)).unwrap(),
            None
        );
    }

    /// Two processes ("replicas") on one PostgreSQL database.
    #[test]
    fn two_replicas_share_the_outbox_and_the_status_lists() {
        let Some(url) = databases::postgres_url() else {
            return;
        };
        let setting = DatabaseSetting::Postgres(Box::new(databases::fresh_postgres_settings(&url)));
        let a = Arc::new(DatabaseStore::open(&setting).unwrap());
        let b = Arc::new(DatabaseStore::open(&setting).unwrap());
        // both start at once: each stores a list, the same one
        let starts: Vec<_> = [Arc::clone(&a), Arc::clone(&b)]
            .into_iter()
            .map(|store| {
                std::thread::spawn(move || store_list(store.as_ref(), Profile::Vc11, "k-1"))
            })
            .collect();
        for start in starts {
            start.join().unwrap();
        }
        let list = b.status_list(Profile::Vc11).unwrap().unwrap();
        assert_eq!(list.credential, "vc11-sl2021/jwt:[]");

        // twenty deliveries, each to its own holder, claimed by both at
        // once: each by one
        let vc11 = [planned("membership-vc11", Profile::Vc11)];
        let rules = IssueRules {
            max_active_per_holder: 100,
            now: 100,
        };
        for n in 0..20 {
            let pid = format!("i-{n}");
            let mut one = request(&pid, &pid);
            one.holder_did = format!("did:web:holder-{n}.example");
            a.add_request(&one).unwrap();
            issue_as(a.as_ref(), &pid, &vc11, rules);
        }
        let claims: Vec<_> = [("p-a", Arc::clone(&a)), ("p-b", Arc::clone(&b))]
            .into_iter()
            .map(|(owner, store)| {
                std::thread::spawn(move || {
                    let mut claimed = Vec::new();
                    while let Some(delivery) =
                        store.claim_due_delivery(100, lease(owner, 130)).unwrap()
                    {
                        claimed.push(delivery.issuer_pid);
                    }
                    claimed
                })
            })
            .collect();
        let mut all: Vec<String> = claims.into_iter().flat_map(|t| t.join().unwrap()).collect();
        assert_eq!(all.len(), 20, "{all:?}");
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 20, "a delivery claimed twice");

        // a revocation on one is served by the other at once
        let issued = a.issued(None).unwrap();
        a.revoke(&issued[0].credential.id, 150).unwrap();
        assert!(store_list(a.as_ref(), Profile::Vc11, "k-1"));
        let position = issued[0].credential.status_index;
        let listed = b.status_list(Profile::Vc11).unwrap().unwrap();
        assert_eq!(listed.credential, format!("vc11-sl2021/jwt:[{position}]"));
        // a token id used on one is refused by the other
        assert!(a.use_token_id("j-1", 200, 100).unwrap());
        assert!(!b.use_token_id("j-1", 200, 100).unwrap());
    }

    /// Two replicas reserve many different requests at once on one
    /// PostgreSQL database: every reservation gets its own status list
    /// positions, never one another reservation holds.
    #[test]
    fn two_replicas_reserving_at_once_never_share_a_position() {
        let Some(url) = databases::postgres_url() else {
            return;
        };
        let setting = DatabaseSetting::Postgres(Box::new(databases::fresh_postgres_settings(&url)));
        let a = Arc::new(DatabaseStore::open(&setting).unwrap());
        let b = Arc::new(DatabaseStore::open(&setting).unwrap());
        let per_replica = 40;
        for n in 0..2 * per_replica {
            let pid = format!("i-{n}");
            let mut one = request(&pid, &pid);
            one.holder_did = format!("did:web:holder-{n}.example");
            a.add_request(&one).unwrap();
        }
        let reserving: Vec<_> = [(Arc::clone(&a), 0), (Arc::clone(&b), per_replica)]
            .into_iter()
            .map(|(store, first)| {
                std::thread::spawn(move || {
                    // two credentials of one profile per request
                    let planned = [
                        planned("membership-vc11", Profile::Vc11),
                        planned("other-vc11", Profile::Vc11),
                    ];
                    let rules = IssueRules {
                        max_active_per_holder: 100,
                        now: 100,
                    };
                    let mut positions = Vec::new();
                    for n in first..first + per_replica {
                        let pid = format!("i-{n}");
                        let reservation = lease(&format!("try-{n}"), 130);
                        match store
                            .reserve_issue(&pid, &planned, rules, &reservation)
                            .unwrap()
                        {
                            Reservation::Reserved(held) => positions.extend(held),
                            other => panic!("{pid}: {other:?}"),
                        }
                    }
                    positions
                })
            })
            .collect();
        let mut all: Vec<u64> = reserving
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(all.len(), 2 * 2 * per_replica);
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 2 * 2 * per_replica, "a position reserved twice");
    }

    /// Two replicas race on one PostgreSQL database: two revocations at
    /// once end in a stored list with both; one request issued by both at
    /// once is issued once; deliveries to one holder are never held by
    /// both at once (R-44).
    #[test]
    fn two_replicas_race_on_lists_requests_and_holders() {
        let Some(url) = databases::postgres_url() else {
            return;
        };
        let setting = DatabaseSetting::Postgres(Box::new(databases::fresh_postgres_settings(&url)));
        let a = Arc::new(DatabaseStore::open(&setting).unwrap());
        let b = Arc::new(DatabaseStore::open(&setting).unwrap());
        let vc11 = [planned("membership-vc11", Profile::Vc11)];
        let rules = IssueRules {
            max_active_per_holder: 100,
            now: 100,
        };
        for n in 0..3 {
            let pid = format!("i-{n}");
            let mut one = request(&pid, &pid);
            one.holder_did = format!("did:web:holder-{n}.example");
            a.add_request(&one).unwrap();
            issue_as(a.as_ref(), &pid, &vc11, rules);
            a.claim_due_delivery(100, lease("p-x", 130))
                .unwrap()
                .unwrap();
        }
        let issued = a.issued(None).unwrap();
        a.revoke(&issued[0].credential.id, 150).unwrap();
        assert!(store_list(a.as_ref(), Profile::Vc11, "k-1"));
        // two revocations at once, one on each: the list stored has both,
        // whichever stored last
        let revoking: Vec<_> = [(Arc::clone(&a), 1), (Arc::clone(&b), 2)]
            .into_iter()
            .map(|(store, n)| {
                let id = issued[n].credential.id.clone();
                std::thread::spawn(move || {
                    store.revoke(&id, 160).unwrap();
                    store_list(store.as_ref(), Profile::Vc11, "k-1");
                })
            })
            .collect();
        for revoke in revoking {
            revoke.join().unwrap();
        }
        let mut three: Vec<u64> = issued[..3]
            .iter()
            .map(|record| record.credential.status_index)
            .collect();
        three.sort_unstable();
        let listed = a.status_list(Profile::Vc11).unwrap().unwrap();
        assert_eq!(listed.credential, format!("vc11-sl2021/jwt:{three:?}"));

        // the same request issued by both at once: one wins, the other
        // finds it reserved or issued, and nothing is issued twice
        let mut both = request("i-race", "i-race");
        both.holder_did = "did:web:race.example".to_owned();
        a.add_request(&both).unwrap();
        let racing: Vec<_> = [Arc::clone(&a), Arc::clone(&b)]
            .into_iter()
            .map(|store| {
                std::thread::spawn(move || {
                    let vc11 = [planned("membership-vc11", Profile::Vc11)];
                    issue_as(store.as_ref(), "i-race", &vc11, rules).0
                })
            })
            .collect();
        let outcomes: Vec<IssueOutcome> = racing.into_iter().map(|t| t.join().unwrap()).collect();
        let won = outcomes
            .iter()
            .filter(|outcome| **outcome == IssueOutcome::Issued)
            .count();
        assert_eq!(won, 1, "{outcomes:?}");
        let race = a.issued(None).unwrap();
        let race_count = race
            .iter()
            .filter(|record| record.credential.issuer_pid == "i-race")
            .count();
        assert_eq!(race_count, 1);

        // twenty deliveries to one holder, claimed by both at once: never
        // two held at the same time (R-44)
        for n in 0..20 {
            let pid = format!("same-{n}");
            let mut one = request(&pid, &pid);
            one.holder_did = "did:web:busy.example".to_owned();
            a.add_request(&one).unwrap();
            issue_as(a.as_ref(), &pid, &vc11, rules);
        }
        // (the delivery of i-race, to another holder, is out of the way)
        a.claim_due_delivery(100, lease("p-x", 130))
            .unwrap()
            .unwrap();
        // five rounds: both claim at once; the one claimed is then tried
        // and left due again, for the next round
        for round in 0..5 {
            let claims: Vec<_> = [("p-a", Arc::clone(&a)), ("p-b", Arc::clone(&b))]
                .into_iter()
                .map(|(owner, store)| {
                    std::thread::spawn(move || {
                        let mut claimed = Vec::new();
                        while let Some(delivery) =
                            store.claim_due_delivery(100, lease(owner, 130)).unwrap()
                        {
                            claimed.push((owner, delivery.issuer_pid));
                        }
                        claimed
                    })
                })
                .collect();
            let claimed: Vec<(&str, String)> =
                claims.into_iter().flat_map(|t| t.join().unwrap()).collect();
            assert_eq!(claimed.len(), 1, "round {round}: {claimed:?}");
            let (owner, pid) = &claimed[0];
            assert!(pid.starts_with("same-"), "{pid}");
            assert!(a.retry_later(pid, owner, 1, 100).unwrap());
        }
    }

    #[test]
    fn the_nth_free_position_skips_taken_ones() {
        let taken: BTreeSet<u64> = [0, 2, 3].into_iter().collect();
        assert_eq!(nth_free(&taken, 6, 0), Some(1));
        assert_eq!(nth_free(&taken, 6, 1), Some(4));
        assert_eq!(nth_free(&taken, 6, 2), Some(5));
        assert_eq!(nth_free(&taken, 6, 3), None);
    }
}
