// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Transfers as consumer, and the agreements the consumer holds, in the
//! same database as the negotiations (ADR 0014).

use portitor_dsp::negotiation::{Agreement, NegotiationState};
use portitor_dsp::transfer::consumer::{
    AgreementProvider, ConsumerTransfer, ConsumerTransferStore, HeldAgreements, Outgoing,
};
use portitor_dsp::transfer::{TransferState, Transition};
use portitor_runtime::database::Row;
use portitor_runtime::values;

use super::transfers::{parsed_transfer_state, transfer_state_text};
use super::{
    ConnectorStore, StoreError, StoredMessage, col, json, now_seconds, parsed, parsed_version,
    state_text, termination_from_row, termination_values, times_from_row, version,
};

const COLUMNS: &str = "consumer_pid, provider_pid, state, provider_address, provider_id, \
     agreement_id, format, data_address, pending, version, \
     termination_by, termination_code, termination_reason, created_at, updated_at";

/// The pending message as stored in the `pending` column.
fn pending_text(o: Option<&Outgoing>) -> Result<Option<String>, StoreError> {
    let Some(o) = o else { return Ok(None) };
    let (url, status_url, transition) = (&o.url, &o.status_url, o.transition.name());
    let stored = StoredMessage::new(url, status_url, &o.body, transition, o.to, o.initial);
    json(&stored).map(Some)
}

/// The pending message read back from the `pending` column; it goes to
/// the transfer's provider, `provider_id`.
fn pending_message(
    consumer_pid: &str,
    provider_id: &str,
    text: &str,
) -> Result<Outgoing, StoreError> {
    let m: StoredMessage<TransferState> = parsed("pending message", text)?;
    let transition = Transition::from_name(&m.transition)
        .ok_or_else(|| StoreError(format!("stored transition {}", m.transition)))?;
    Ok(Outgoing {
        consumer_pid: consumer_pid.to_owned(),
        url: m.url,
        body: m.body,
        transition,
        to: m.to,
        status_url: m.status_url,
        initial: m.initial,
        counter_party: provider_id.to_owned(),
    })
}

fn consumer_transfer_from_row(row: &Row) -> Result<ConsumerTransfer, StoreError> {
    let consumer_pid: String = col(row, 0)?;
    let provider_id: String = col(row, 4)?;
    let pending = col::<Option<String>>(row, 8)?
        .map(|text| pending_message(&consumer_pid, &provider_id, &text))
        .transpose()?;
    Ok(ConsumerTransfer {
        provider_pid: col(row, 1)?,
        state: parsed_transfer_state(col(row, 2)?)?,
        provider_address: col(row, 3)?,
        provider_id,
        agreement_id: col(row, 5)?,
        format: col(row, 6)?,
        data_address: col::<Option<String>>(row, 7)?
            .map(|a| parsed("data address", &a))
            .transpose()?,
        pending,
        version: parsed_version(col(row, 9)?)?,
        termination: termination_from_row(row, 10)?,
        times: times_from_row(row, 13)?,
        consumer_pid,
    })
}

impl ConsumerTransferStore for ConnectorStore {
    fn get(&self, consumer_pid: &str) -> Result<Option<ConsumerTransfer>, StoreError> {
        let sql = format!("SELECT {COLUMNS} FROM consumer_transfer WHERE consumer_pid = $1");
        self.query_first(&sql, values![consumer_pid], consumer_transfer_from_row)
    }

    fn insert(&self, transfer: &ConsumerTransfer) -> Result<(), StoreError> {
        // both times are the time of this write (TD-81)
        let sql = format!(
            "INSERT INTO consumer_transfer ({COLUMNS})
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)"
        );
        let [by, code, reason] = termination_values(transfer.termination.as_ref())?;
        let now = now_seconds();
        self.execute(
            &sql,
            values![
                &transfer.consumer_pid,
                transfer.provider_pid.as_deref(),
                transfer_state_text(transfer.state)?,
                &transfer.provider_address,
                &transfer.provider_id,
                &transfer.agreement_id,
                &transfer.format,
                transfer.data_address.as_ref().map(json).transpose()?,
                pending_text(transfer.pending.as_ref())?,
                version(transfer.version)?,
                by,
                code,
                reason,
                now,
                now,
            ],
        )?;
        Ok(())
    }

    fn replace_if(&self, transfer: &ConsumerTransfer, expected: u64) -> Result<bool, StoreError> {
        // compare-and-update in one statement: a concurrent change makes
        // the WHERE clause miss and nothing is written. Only the fields a
        // transfer step changes are written. `updated_at` is the time of
        // this write; `created_at` stays (TD-81)
        let [by, code, reason] = termination_values(transfer.termination.as_ref())?;
        let changed = self.execute(
            "UPDATE consumer_transfer
             SET provider_pid = $2, state = $3, data_address = $4, pending = $5, version = $6,
                 termination_by = $8, termination_code = $9, termination_reason = $10,
                 updated_at = $11
             WHERE consumer_pid = $1 AND version = $7",
            values![
                &transfer.consumer_pid,
                transfer.provider_pid.as_deref(),
                transfer_state_text(transfer.state)?,
                transfer.data_address.as_ref().map(json).transpose()?,
                pending_text(transfer.pending.as_ref())?,
                version(transfer.version)?,
                version(expected)?,
                by,
                code,
                reason,
                now_seconds(),
            ],
        )?;
        Ok(changed == 1)
    }

    fn pending(&self) -> Result<Vec<ConsumerTransfer>, StoreError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM consumer_transfer WHERE pending IS NOT NULL
             ORDER BY consumer_pid"
        );
        self.query(&sql, values![], consumer_transfer_from_row)
    }

    fn list(&self, after: Option<&str>, limit: usize) -> Result<Vec<ConsumerTransfer>, StoreError> {
        // no `after`: from the first. The CAST gives PostgreSQL the type of
        // $1, which it cannot tell from `$1 IS NULL`
        let sql = format!(
            "SELECT {COLUMNS} FROM consumer_transfer
             WHERE CAST($1 AS TEXT) IS NULL OR consumer_pid > $1
             ORDER BY consumer_pid LIMIT $2"
        );
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.query(&sql, values![after, limit], consumer_transfer_from_row)
    }
}

fn provider_from_row(row: &Row) -> Result<AgreementProvider, StoreError> {
    Ok(AgreementProvider {
        address: col(row, 0)?,
        id: col(row, 1)?,
    })
}

fn agreement_from_row(row: &Row) -> Result<Agreement, StoreError> {
    let text: String = col(row, 0)?;
    parsed("agreement", &text)
}

impl HeldAgreements for ConnectorStore {
    fn provider_of(&self, agreement_id: &str) -> Result<Option<AgreementProvider>, StoreError> {
        // `json_extract`, as for the provider's agreements: the
        // expression of the index `consumer_negotiation_agreement`
        // (migration 11)
        let sql = "SELECT provider_address, provider_id FROM consumer_negotiation
                   WHERE state = $1 AND json_extract(agreement, '$.\"@id\"') = $2";
        let finalized = state_text(NegotiationState::Finalized)?;
        self.query_first(sql, values![finalized, agreement_id], provider_from_row)
    }

    fn agreement(&self, agreement_id: &str) -> Result<Option<Agreement>, StoreError> {
        let sql = "SELECT agreement FROM consumer_negotiation
                   WHERE state = $1 AND json_extract(agreement, '$.\"@id\"') = $2";
        let finalized = state_text(NegotiationState::Finalized)?;
        self.query_first(sql, values![finalized, agreement_id], agreement_from_row)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use portitor_dsp::negotiation::consumer::{ConsumerNegotiation, ConsumerStore};
    use portitor_dsp::transfer::{DataAddress, DataAddressType, EndpointProperty};
    use serde_json::json;

    use super::*;
    use crate::store::on_every_database;
    use crate::store::tests::WithoutTimes as _;

    fn request() -> Outgoing {
        Outgoing {
            consumer_pid: "urn:uuid:c".to_owned(),
            url: "https://p.example/dsp/transfers/request".to_owned(),
            body: json!({"@type": "TransferRequestMessage"}),
            transition: Transition::Request,
            to: TransferState::Requested,
            status_url: String::new(),
            initial: true,
            counter_party: "did:web:p.example".to_owned(),
        }
    }

    fn stored_transfer() -> ConsumerTransfer {
        ConsumerTransfer {
            consumer_pid: "urn:uuid:c".to_owned(),
            provider_pid: None,
            state: TransferState::Requested,
            provider_address: "https://p.example/dsp".to_owned(),
            provider_id: "did:web:p.example".to_owned(),
            agreement_id: "urn:uuid:a".to_owned(),
            format: "HttpData-PULL".to_owned(),
            data_address: None,
            pending: Some(request()),
            version: 0,
            termination: None,
            times: None,
        }
    }

    #[test]
    fn consumer_transfers_round_trip_with_their_address_and_pending_message() {
        on_every_database(consumer_transfers_round_trip_with_their_address_and_pending_message_on);
    }

    fn consumer_transfers_round_trip_with_their_address_and_pending_message_on(
        file: &ConnectorStore,
    ) {
        let db: &dyn ConsumerTransferStore = file;
        let t = stored_transfer();
        db.insert(&t).unwrap();
        assert_eq!(
            db.get("urn:uuid:c").unwrap().without_times(),
            Some(t.clone())
        );
        assert_eq!(
            db.pending().unwrap().without_times(),
            std::slice::from_ref(&t)
        );
        assert!(db.insert(&t).is_err(), "the id is taken");

        let mut started = t.clone();
        started.provider_pid = Some("urn:uuid:p".to_owned());
        started.state = TransferState::Started;
        started.data_address = Some(DataAddress {
            kind: DataAddressType,
            endpoint_type: "https://w3id.org/idsa/v4.1/HTTP".to_owned(),
            endpoint: Some("https://p.example/data/x".to_owned()),
            endpoint_properties: vec![EndpointProperty::new("authorization", "t0ken")],
        });
        started.pending = None;
        started.version = 1;
        assert!(db.replace_if(&started, 0).unwrap());
        assert!(!db.replace_if(&started, 0).unwrap(), "version 0 is gone");
        assert_eq!(
            db.get("urn:uuid:c").unwrap().without_times(),
            Some(started.clone())
        );
        assert!(db.pending().unwrap().without_times().is_empty());

        let mut other = stored_transfer();
        other.consumer_pid = "urn:uuid:d".to_owned();
        other.pending = None;
        db.insert(&other).unwrap();
        assert_eq!(db.list(None, 10).unwrap().without_times().len(), 2);
        assert_eq!(
            db.list(Some("urn:uuid:c"), 10).unwrap().without_times(),
            vec![other]
        );
        assert_eq!(db.list(None, 1).unwrap().without_times(), vec![started]);
    }

    #[test]
    fn only_finalized_negotiations_hold_agreements() {
        on_every_database(only_finalized_negotiations_hold_agreements_on);
    }

    fn only_finalized_negotiations_hold_agreements_on(db: &ConnectorStore) {
        let negotiations: &dyn ConsumerStore = db;
        let mut n = ConsumerNegotiation {
            consumer_pid: "urn:uuid:n".to_owned(),
            provider_pid: Some("urn:uuid:pn".to_owned()),
            state: NegotiationState::Agreed,
            provider_address: "https://p.example/dsp".to_owned(),
            provider_id: "did:web:p.example".to_owned(),
            offer: serde_json::from_value(json!({
                "@id": "o", "@type": "Offer", "target": "d", "permission": [{"action": "use"}]
            }))
            .unwrap(),
            agreement: Some(
                serde_json::from_value(json!({
                    "@id": "urn:uuid:a", "@type": "Agreement", "target": "d",
                    "assigner": "did:web:p.example", "assignee": "did:web:c.example",
                    "timestamp": "2026-11-13T00:00:00Z", "permission": [{"action": "use"}]
                }))
                .unwrap(),
            ),
            pending: None,
            version: 0,
            termination: None,
            times: None,
        };
        negotiations.insert(&n).unwrap();
        assert_eq!(db.provider_of("urn:uuid:a").unwrap(), None, "only agreed");
        assert_eq!(db.agreement("urn:uuid:a").unwrap(), None, "only agreed");

        n.state = NegotiationState::Finalized;
        n.version = 1;
        assert!(negotiations.replace_if(&n, 0).unwrap());
        let held = AgreementProvider {
            address: "https://p.example/dsp".to_owned(),
            id: "did:web:p.example".to_owned(),
        };
        assert_eq!(db.provider_of("urn:uuid:a").unwrap(), Some(held));
        assert_eq!(db.provider_of("urn:uuid:other").unwrap(), None);
        assert_eq!(db.agreement("urn:uuid:a").unwrap(), n.agreement);
        assert_eq!(db.agreement("urn:uuid:other").unwrap(), None);
    }
}
