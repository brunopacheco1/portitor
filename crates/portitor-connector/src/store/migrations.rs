// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The connector's schema: its migrations, for `SQLite` and for
//! PostgreSQL ([`MIGRATIONS`]).

use portitor_runtime::database::Migrations;

/// The connector's schema, for each database. A database of another
/// component (identity, issuer) is refused.
pub const MIGRATIONS: Migrations = Migrations {
    component: "portitor-connector",
    sqlite: SQLITE_MIGRATIONS,
    postgres: POSTGRES_MIGRATIONS,
};

/// Schema migrations of the `SQLite` file, applied in order. The schema
/// version is the number of migrations applied (`PRAGMA user_version`).
/// Never edit a migration that has been released; add a new one, here and
/// in [`POSTGRES_MIGRATIONS`].
pub(super) const SQLITE_MIGRATIONS: &[&str] = &[
    // 0.3: negotiations as provider
    "CREATE TABLE negotiation (
        provider_pid     TEXT PRIMARY KEY,
        consumer_pid     TEXT NOT NULL,
        state            TEXT NOT NULL,
        callback_address TEXT NOT NULL,
        counter_party    TEXT NOT NULL,
        offer            TEXT NOT NULL,
        agreement        TEXT
    )",
    // 0.3: negotiations as consumer
    "CREATE TABLE consumer_negotiation (
        consumer_pid     TEXT PRIMARY KEY,
        provider_pid     TEXT,
        state            TEXT NOT NULL,
        provider_address TEXT NOT NULL,
        provider_id      TEXT NOT NULL,
        offer            TEXT NOT NULL,
        agreement        TEXT
    )",
    // 0.3: the message on its way (outbox) and a version for
    // compare-and-update (ADR 0007)
    "ALTER TABLE negotiation ADD COLUMN pending TEXT;
     ALTER TABLE negotiation ADD COLUMN version INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE consumer_negotiation ADD COLUMN pending TEXT;
     ALTER TABLE consumer_negotiation ADD COLUMN version INTEGER NOT NULL DEFAULT 0",
    // 0.4: transfers as provider (ADR 0013), with the same outbox and
    // version as negotiations
    "CREATE TABLE transfer (
        provider_pid     TEXT PRIMARY KEY,
        consumer_pid     TEXT NOT NULL,
        state            TEXT NOT NULL,
        callback_address TEXT NOT NULL,
        counter_party    TEXT NOT NULL,
        agreement_id     TEXT NOT NULL,
        dataset_id       TEXT NOT NULL,
        format           TEXT NOT NULL,
        pending          TEXT,
        version          INTEGER NOT NULL DEFAULT 0
    )",
    // 0.4: the built-in data plane's flows (ADR 0013); the token is kept
    // only as its SHA-256 hash
    "CREATE TABLE data_flow (
        id         TEXT PRIMARY KEY,
        state      TEXT NOT NULL,
        dataset_id TEXT NOT NULL,
        token_hash TEXT NOT NULL,
        expires_at INTEGER NOT NULL
    )",
    // 0.4: transfers as consumer (ADR 0014); `data_address` holds the
    // provider's data address with its access token, only while the
    // transfer can still be used
    "CREATE TABLE consumer_transfer (
        consumer_pid     TEXT PRIMARY KEY,
        provider_pid     TEXT,
        state            TEXT NOT NULL,
        provider_address TEXT NOT NULL,
        provider_id      TEXT NOT NULL,
        agreement_id     TEXT NOT NULL,
        format           TEXT NOT NULL,
        data_address     TEXT,
        pending          TEXT,
        version          INTEGER NOT NULL DEFAULT 0
    )",
    // 0.7: the read copy of harvested datasets, the harvest jobs with
    // their entry errors, and the rules version and snapshot hash of the
    // last run (ADR 0020); `entry` is the dataset as the source gave it,
    // checked again when the rules change; `content` is what the catalog
    // shows; times are seconds since 1970
    "CREATE TABLE dataset (
        id             TEXT PRIMARY KEY,
        entry          TEXT NOT NULL,
        content        TEXT NOT NULL,
        upstream       TEXT,
        content_sha256 TEXT NOT NULL,
        state          TEXT NOT NULL,
        conforms_to    TEXT,
        first_seen     INTEGER NOT NULL,
        last_changed   INTEGER NOT NULL,
        last_job       INTEGER NOT NULL
    );
    CREATE TABLE harvest_job (
        id              INTEGER PRIMARY KEY,
        started_at      INTEGER NOT NULL,
        finished_at     INTEGER NOT NULL,
        run_trigger     TEXT NOT NULL,
        source          TEXT NOT NULL,
        snapshot_sha256 TEXT,
        outcome         TEXT NOT NULL,
        seen            INTEGER NOT NULL,
        added           INTEGER NOT NULL,
        updated         INTEGER NOT NULL,
        unchanged       INTEGER NOT NULL,
        withdrawn       INTEGER NOT NULL,
        rejected        INTEGER NOT NULL,
        summary         TEXT NOT NULL
    );
    CREATE TABLE harvest_error (
        job_id         INTEGER NOT NULL,
        seq            INTEGER NOT NULL,
        entry_position INTEGER,
        dataset_id     TEXT,
        kind           TEXT NOT NULL,
        message        TEXT NOT NULL,
        report         TEXT,
        PRIMARY KEY (job_id, seq)
    );
    CREATE TABLE harvest_state (
        id              INTEGER PRIMARY KEY,
        rules_version   TEXT,
        snapshot_sha256 TEXT
    );
    INSERT INTO harvest_state (id, rules_version, snapshot_sha256) VALUES (1, NULL, NULL)",
    // 0.7: the job log also holds the bundle harvester's runs (ADR 0005);
    // every earlier job harvested datasets
    "ALTER TABLE harvest_job ADD COLUMN kind TEXT NOT NULL DEFAULT 'datasets';",
    // 0.12: a repeated transfer request is found by its consumer and
    // consumer pid (DSP 2025-1, "Transfer Request Message": idempotent
    // on `consumerPid`; TD-34). A plain index, not a UNIQUE one: a file
    // from before 0.12 may hold a second transfer for a repeated request,
    // and must still open. `store/transfers.rs` (`insert`) keeps new rows
    // unique.
    "CREATE INDEX transfer_request ON transfer (counter_party, consumer_pid)",
    // 0.12: a transfer request names its agreement, and the provider looks
    // the negotiation up by it (`store/transfers.rs`, `finalized`). Without
    // an index every stored negotiation was read: 8 ms on an empty file,
    // 38 ms with 10,000 negotiations (docs/BENCHMARKS.md). The expression
    // must stay exactly the one of that query, or SQLite does not use the
    // index.
    "CREATE INDEX negotiation_agreement
        ON negotiation (json_extract(agreement, '$.\"@id\"'))",
    // 0.12: the same lookup on the consumer's side, when it starts a
    // transfer under an agreement it holds (`store/consumer_transfers.rs`)
    "CREATE INDEX consumer_negotiation_agreement
        ON consumer_negotiation (json_extract(agreement, '$.\"@id\"'))",
    // 1.1: the consumer's memberships, kept with each data flow, so the
    // data plane can check them again on every request (ADR 0027, section
    // 7.2; `store/data_flows.rs`). `memberships` is their JSON list. Every
    // flow of 1.0 gets a row with NULL: it started before memberships
    // were kept, and is served until its token expires.
    "CREATE TABLE flow_membership (
        flow_id     TEXT PRIMARY KEY,
        memberships TEXT
    );
    INSERT INTO flow_membership (flow_id, memberships) SELECT id, NULL FROM data_flow",
    // 1.1: push transfers (ADR 0027). As provider, the consumer's data
    // address with its token, kept with the transfer and with its data
    // flow until they end (the columns are emptied then). As consumer, the
    // hash of the token our receiving route takes, and the key of the
    // object the data went into once it arrived
    "ALTER TABLE transfer ADD COLUMN data_address TEXT;
     ALTER TABLE data_flow ADD COLUMN push_address TEXT;
     CREATE TABLE push_receipt (
        consumer_pid TEXT PRIMARY KEY,
        token_hash   TEXT NOT NULL,
        expires_at   INTEGER NOT NULL,
        object_key   TEXT
     )",
    // 1.2: each data flow keeps its dataset's source, which the start
    // message names from now on (ADR 0028, step 1; `store/data_flows.rs`).
    // A flow of 1.1 gets the source its dataset has in the harvest's read
    // copy (the `dataset` table of this file) now; a flow whose dataset
    // has none there keeps NULL and is not served, as 1.1 did not serve it
    "ALTER TABLE data_flow ADD COLUMN source TEXT;
     UPDATE data_flow
        SET source = (SELECT upstream FROM dataset WHERE dataset.id = data_flow.dataset_id)",
    // 1.2: each data flow keeps the agreement and the consumer its start
    // message names, for the audit line (ADR 0028, step 1). A flow of 1.1
    // gets them from its transfer as provider (the flow id is the
    // transfer's provider pid) now; a flow without a transfer keeps empty
    // texts, which the audit line of 1.1 wrote for it too
    "ALTER TABLE data_flow ADD COLUMN agreement_id TEXT NOT NULL DEFAULT '';
     ALTER TABLE data_flow ADD COLUMN counter_party_id TEXT NOT NULL DEFAULT '';
     UPDATE data_flow
        SET agreement_id = COALESCE(
                (SELECT transfer.agreement_id FROM transfer
                  WHERE transfer.provider_pid = data_flow.id), ''),
            counter_party_id = COALESCE(
                (SELECT transfer.counter_party FROM transfer
                  WHERE transfer.provider_pid = data_flow.id), '')",
    // 1.2: the data plane step a provider's transfer write decided, run
    // after that write and then emptied (ADR 0028, decision 6; TD-48;
    // `portitor-dsp`, `transfer::provider::flow_steps`). NULL: none waits
    "ALTER TABLE transfer ADD COLUMN flow_step TEXT",
    // 1.2: the lease on a provider's transfer while its data plane step
    // runs, and its state before the write that recorded the step, so any
    // process that shares this file can run the step and report the
    // change (TD-48; `portitor-dsp`, `transfer::provider::flow_steps`).
    // `lease_holder`: the id of the process that holds it; `lease_until`:
    // when it ends, in seconds since 1970 (as `expires_at`). NULL: none.
    // The partial index serves the sweep, which looks for recorded steps
    // every few seconds (`TransferStore::recorded_steps`)
    "ALTER TABLE transfer ADD COLUMN state_before_step TEXT;
     ALTER TABLE transfer ADD COLUMN lease_holder TEXT;
     ALTER TABLE transfer ADD COLUMN lease_until INTEGER;
     CREATE INDEX transfer_recorded_step ON transfer (provider_pid) WHERE flow_step IS NOT NULL",
    // 1.3: the token ids used by callers, until their token expires, so
    // that a token is taken once by every process of the connector
    // (TD-09; `store/used_tokens.rs`, `portitor_runtime::used_tokens`)
    "CREATE TABLE used_token (
        token_id   TEXT PRIMARY KEY,
        expires_at INTEGER NOT NULL
     );
     CREATE INDEX used_token_expires_at ON used_token (expires_at)",
    // 1.3 (catalog): the bundle version the connector uses, which every
    // process moves to (TD-55; `store/bundle_in_use.rs`). One row, id 1;
    // `issued` is the manifest's issue date. A file of 1.2 has none: the
    // cache folder's `.in-use.json` says which version was in use
    "CREATE TABLE bundle_in_use (
        id      INTEGER PRIMARY KEY CHECK (id = 1),
        version TEXT NOT NULL,
        issued  TEXT NOT NULL
     )",
    // 1.3 (loops): the leases of work that one process at a time does:
    // sending a process's pending DSP message, a running push, a
    // consumer's upload, a scheduled job (ADR 0029, decision 6; TD-53,
    // TD-54, TD-56; `portitor_runtime::leases`). `lease_holder`: the id
    // of the process that holds it; `lease_until`: when it ends, in
    // seconds since 1970
    "CREATE TABLE lease (
        kind         TEXT NOT NULL,
        id           TEXT NOT NULL,
        lease_holder TEXT NOT NULL,
        lease_until  INTEGER NOT NULL,
        PRIMARY KEY (kind, id)
     )",
    // 1.3 (leases): the harvest status counts the runs written, so that
    // a run planned from a copy that another process changed meanwhile
    // is not written (`store/harvest.rs`, `write_run`); and the lease
    // ends are indexed for the loop that deletes the old ones every
    // second (`LeaseStore::forget_ended`)
    "ALTER TABLE harvest_state ADD COLUMN version INTEGER NOT NULL DEFAULT 0;
     CREATE INDEX lease_until ON lease (lease_until)",
    // 1.4 (policy): a dataset's access policy, as JSON, NULL for none
    // (`portitor:accessPolicy`; ADR 0019, amendment in 1.4; TD-13). Its
    // datasets are checked again at start after the upgrade (ADR 0020),
    // which fills it from their stored entries
    "ALTER TABLE dataset ADD COLUMN access_policy TEXT",
    // 1.4: a repeated first contract request is found by its consumer and
    // consumer pid, as a repeated transfer request is (TD-60, TD-34). A
    // plain index, not a UNIQUE one: a file from before 1.4 may hold a
    // second negotiation for a repeated request, and must still open.
    // `NegotiationStore::insert` keeps new rows unique
    "CREATE INDEX negotiation_request ON negotiation (counter_party, consumer_pid)",
    // 1.5: why and when, for each negotiation on both sides (TD-62).
    // `termination_by` (`provider` or `consumer`), `termination_code` and
    // `termination_reason` (a JSON list of texts): the termination that
    // ended it, sent or received; NULL while it has not ended that way. A
    // negotiation that ended before 1.5 keeps NULL: its reason was only
    // logged. `created_at` and `updated_at`: seconds since 1970, set by
    // `store.rs` on every write. A negotiation from before 1.5 gets the
    // time of this upgrade in both: no older time is known, and a later
    // one is never shown, so a removal by age never takes a row too early
    "ALTER TABLE negotiation ADD COLUMN termination_by TEXT;
     ALTER TABLE negotiation ADD COLUMN termination_code TEXT;
     ALTER TABLE negotiation ADD COLUMN termination_reason TEXT;
     ALTER TABLE negotiation ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE negotiation ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;
     UPDATE negotiation
        SET created_at = CAST(strftime('%s', 'now') AS INTEGER),
            updated_at = CAST(strftime('%s', 'now') AS INTEGER);
     ALTER TABLE consumer_negotiation ADD COLUMN termination_by TEXT;
     ALTER TABLE consumer_negotiation ADD COLUMN termination_code TEXT;
     ALTER TABLE consumer_negotiation ADD COLUMN termination_reason TEXT;
     ALTER TABLE consumer_negotiation ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE consumer_negotiation ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;
     UPDATE consumer_negotiation
        SET created_at = CAST(strftime('%s', 'now') AS INTEGER),
            updated_at = CAST(strftime('%s', 'now') AS INTEGER)",
    // 1.6: why and when, for each transfer on both sides (TD-81), the
    // same columns as the negotiations' of 1.5 (TD-62): the termination
    // that ended it, sent or received, NULL while it has not ended that
    // way (a transfer that ended before 1.6 keeps NULL: its reason was
    // only logged); `created_at` and `updated_at`, set by the store on
    // every write. A transfer from before 1.6 gets the time of this
    // upgrade in both
    "ALTER TABLE transfer ADD COLUMN termination_by TEXT;
     ALTER TABLE transfer ADD COLUMN termination_code TEXT;
     ALTER TABLE transfer ADD COLUMN termination_reason TEXT;
     ALTER TABLE transfer ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE transfer ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;
     UPDATE transfer
        SET created_at = CAST(strftime('%s', 'now') AS INTEGER),
            updated_at = CAST(strftime('%s', 'now') AS INTEGER);
     ALTER TABLE consumer_transfer ADD COLUMN termination_by TEXT;
     ALTER TABLE consumer_transfer ADD COLUMN termination_code TEXT;
     ALTER TABLE consumer_transfer ADD COLUMN termination_reason TEXT;
     ALTER TABLE consumer_transfer ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE consumer_transfer ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;
     UPDATE consumer_transfer
        SET created_at = CAST(strftime('%s', 'now') AS INTEGER),
            updated_at = CAST(strftime('%s', 'now') AS INTEGER)",
    // 1.8: what the connector knows about the bundle version in use (ADR
    // 0043, decision 10): the SHA-256 of its `manifest.json`, the
    // thumbprint of the authority's key that verified it, and, while it is
    // not trusted, the thumbprint of the newer key that did not sign it.
    // All NULL for a version recorded before 1.8
    "ALTER TABLE bundle_in_use ADD COLUMN manifest_sha256 TEXT;
     ALTER TABLE bundle_in_use ADD COLUMN key_thumbprint TEXT;
     ALTER TABLE bundle_in_use ADD COLUMN refused_by_key TEXT",
    // 1.8: the last signed pointer to the newest bundle version that the
    // connector took (ADR 0043, decision 5), and the thumbprint of the key
    // that signed it. One row, id 1; none when the authority uses no
    // pointer
    "CREATE TABLE bundle_pointer (
        id              INTEGER PRIMARY KEY CHECK (id = 1),
        version         TEXT NOT NULL,
        manifest_sha256 TEXT NOT NULL,
        issued          TEXT NOT NULL,
        expires         TEXT NOT NULL,
        key_thumbprint  TEXT NOT NULL
     )",
];

/// The PostgreSQL schema (since 1.3), applied in order as the `SQLite`
/// migrations are. The first one is the schema of all the `SQLite`
/// migrations above at once, with the same tables and columns (checked by
/// `the_two_schemas_have_the_same_tables_and_columns`): `BIGINT` for whole
/// numbers, `TEXT` for text. Never edit a migration that has been
/// released; add a new one, here and in [`SQLITE_MIGRATIONS`].
///
/// Two differences, because a PostgreSQL database starts empty and has no
/// old rows to keep:
///
/// - `transfer_request` is a UNIQUE index: one transfer for each repeated
///   request, which `SQLite` files from before 0.12 cannot promise (see
///   migration 9 above);
/// - PostgreSQL has no `json_extract`: the schema defines one, with the
///   meaning `SQLite` gives it for the paths the connector uses
///   (`'$."@id"'`), so the agreement lookups and their indexes are the same
///   SQL on both databases.
///
/// The keys the stores list in order and page by (`provider_pid >
/// $1 ORDER BY provider_pid`) are `COLLATE "C"`: they sort by their
/// bytes, as in `SQLite`, not by the server's language rules (`en_US` on
/// many servers, which sorts `b` before `C`). On the column, not in each
/// query, so that the primary key's index still serves the order.
pub(super) const POSTGRES_MIGRATIONS: &[&str] = &[
    // 1.3: the schema of 1.2 (the 17 SQLite migrations)
    r#"CREATE FUNCTION json_extract(document TEXT, path TEXT) RETURNS TEXT
        LANGUAGE SQL IMMUTABLE STRICT PARALLEL SAFE
        AS $$ SELECT jsonb_path_query_first(document::jsonb, path::jsonpath) #>> '{}' $$;
    CREATE TABLE negotiation (
        provider_pid     TEXT COLLATE "C" PRIMARY KEY,
        consumer_pid     TEXT NOT NULL,
        state            TEXT NOT NULL,
        callback_address TEXT NOT NULL,
        counter_party    TEXT NOT NULL,
        offer            TEXT NOT NULL,
        agreement        TEXT,
        pending          TEXT,
        version          BIGINT NOT NULL DEFAULT 0
    );
    CREATE INDEX negotiation_agreement
        ON negotiation (json_extract(agreement, '$."@id"'));
    CREATE TABLE consumer_negotiation (
        consumer_pid     TEXT COLLATE "C" PRIMARY KEY,
        provider_pid     TEXT,
        state            TEXT NOT NULL,
        provider_address TEXT NOT NULL,
        provider_id      TEXT NOT NULL,
        offer            TEXT NOT NULL,
        agreement        TEXT,
        pending          TEXT,
        version          BIGINT NOT NULL DEFAULT 0
    );
    CREATE INDEX consumer_negotiation_agreement
        ON consumer_negotiation (json_extract(agreement, '$."@id"'));
    CREATE TABLE transfer (
        provider_pid      TEXT COLLATE "C" PRIMARY KEY,
        consumer_pid      TEXT NOT NULL,
        state             TEXT NOT NULL,
        callback_address  TEXT NOT NULL,
        counter_party     TEXT NOT NULL,
        agreement_id      TEXT NOT NULL,
        dataset_id        TEXT NOT NULL,
        format            TEXT NOT NULL,
        pending           TEXT,
        version           BIGINT NOT NULL DEFAULT 0,
        data_address      TEXT,
        flow_step         TEXT,
        state_before_step TEXT,
        lease_holder      TEXT,
        lease_until       BIGINT
    );
    CREATE UNIQUE INDEX transfer_request ON transfer (counter_party, consumer_pid);
    CREATE INDEX transfer_recorded_step ON transfer (provider_pid) WHERE flow_step IS NOT NULL;
    CREATE TABLE data_flow (
        id               TEXT COLLATE "C" PRIMARY KEY,
        state            TEXT NOT NULL,
        dataset_id       TEXT NOT NULL,
        token_hash       TEXT NOT NULL,
        expires_at       BIGINT NOT NULL,
        push_address     TEXT,
        source           TEXT,
        agreement_id     TEXT NOT NULL DEFAULT '',
        counter_party_id TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE flow_membership (
        flow_id     TEXT PRIMARY KEY,
        memberships TEXT
    );
    CREATE TABLE consumer_transfer (
        consumer_pid     TEXT COLLATE "C" PRIMARY KEY,
        provider_pid     TEXT,
        state            TEXT NOT NULL,
        provider_address TEXT NOT NULL,
        provider_id      TEXT NOT NULL,
        agreement_id     TEXT NOT NULL,
        format           TEXT NOT NULL,
        data_address     TEXT,
        pending          TEXT,
        version          BIGINT NOT NULL DEFAULT 0
    );
    CREATE TABLE push_receipt (
        consumer_pid TEXT PRIMARY KEY,
        token_hash   TEXT NOT NULL,
        expires_at   BIGINT NOT NULL,
        object_key   TEXT
    );
    CREATE TABLE dataset (
        id             TEXT PRIMARY KEY,
        entry          TEXT NOT NULL,
        content        TEXT NOT NULL,
        upstream       TEXT,
        content_sha256 TEXT NOT NULL,
        state          TEXT NOT NULL,
        conforms_to    TEXT,
        first_seen     BIGINT NOT NULL,
        last_changed   BIGINT NOT NULL,
        last_job       BIGINT NOT NULL
    );
    CREATE TABLE harvest_job (
        id              BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
        started_at      BIGINT NOT NULL,
        finished_at     BIGINT NOT NULL,
        run_trigger     TEXT NOT NULL,
        source          TEXT NOT NULL,
        snapshot_sha256 TEXT,
        outcome         TEXT NOT NULL,
        seen            BIGINT NOT NULL,
        added           BIGINT NOT NULL,
        updated         BIGINT NOT NULL,
        unchanged       BIGINT NOT NULL,
        withdrawn       BIGINT NOT NULL,
        rejected        BIGINT NOT NULL,
        summary         TEXT NOT NULL,
        kind            TEXT NOT NULL DEFAULT 'datasets'
    );
    CREATE TABLE harvest_error (
        job_id         BIGINT NOT NULL,
        seq            BIGINT NOT NULL,
        entry_position BIGINT,
        dataset_id     TEXT,
        kind           TEXT NOT NULL,
        message        TEXT NOT NULL,
        report         TEXT,
        PRIMARY KEY (job_id, seq)
    );
    CREATE TABLE harvest_state (
        id              BIGINT PRIMARY KEY,
        rules_version   TEXT,
        snapshot_sha256 TEXT
    );
    INSERT INTO harvest_state (id, rules_version, snapshot_sha256) VALUES (1, NULL, NULL)"#,
    // 1.3: the token ids used by callers (TD-09), as SQLite migration 18
    "CREATE TABLE used_token (
        token_id   TEXT PRIMARY KEY,
        expires_at BIGINT NOT NULL
     );
     CREATE INDEX used_token_expires_at ON used_token (expires_at)",
    // 1.3 (catalog): the bundle version the connector uses (TD-55), as
    // the SQLite migration of the same name
    "CREATE TABLE bundle_in_use (
        id      BIGINT PRIMARY KEY CHECK (id = 1),
        version TEXT NOT NULL,
        issued  TEXT NOT NULL
     )",
    // 1.3 (loops): the leases of work that one process at a time does,
    // as the SQLite migration of the same name
    "CREATE TABLE lease (
        kind         TEXT NOT NULL,
        id           TEXT NOT NULL,
        lease_holder TEXT NOT NULL,
        lease_until  BIGINT NOT NULL,
        PRIMARY KEY (kind, id)
     )",
    // 1.3 (leases): the runs written, and the index of lease ends, as
    // the SQLite migration of the same name
    "ALTER TABLE harvest_state ADD COLUMN version BIGINT NOT NULL DEFAULT 0;
     CREATE INDEX lease_until ON lease (lease_until)",
    // 1.4 (policy): a dataset's access policy, as the SQLite migration of
    // the same name
    "ALTER TABLE dataset ADD COLUMN access_policy TEXT",
    // 1.4: as the SQLite migration of the same name; not UNIQUE either, as
    // a 1.3 database may hold repeated requests (TD-60)
    "CREATE INDEX negotiation_request ON negotiation (counter_party, consumer_pid)",
    // 1.5: why and when, for each negotiation (TD-62), as the SQLite
    // migration of the same name; old rows get the time of this upgrade
    "ALTER TABLE negotiation ADD COLUMN termination_by TEXT;
     ALTER TABLE negotiation ADD COLUMN termination_code TEXT;
     ALTER TABLE negotiation ADD COLUMN termination_reason TEXT;
     ALTER TABLE negotiation ADD COLUMN created_at BIGINT NOT NULL DEFAULT 0;
     ALTER TABLE negotiation ADD COLUMN updated_at BIGINT NOT NULL DEFAULT 0;
     UPDATE negotiation
        SET created_at = CAST(EXTRACT(EPOCH FROM now()) AS BIGINT),
            updated_at = CAST(EXTRACT(EPOCH FROM now()) AS BIGINT);
     ALTER TABLE consumer_negotiation ADD COLUMN termination_by TEXT;
     ALTER TABLE consumer_negotiation ADD COLUMN termination_code TEXT;
     ALTER TABLE consumer_negotiation ADD COLUMN termination_reason TEXT;
     ALTER TABLE consumer_negotiation ADD COLUMN created_at BIGINT NOT NULL DEFAULT 0;
     ALTER TABLE consumer_negotiation ADD COLUMN updated_at BIGINT NOT NULL DEFAULT 0;
     UPDATE consumer_negotiation
        SET created_at = CAST(EXTRACT(EPOCH FROM now()) AS BIGINT),
            updated_at = CAST(EXTRACT(EPOCH FROM now()) AS BIGINT)",
    // 1.6: why and when, for each transfer (TD-81), as the SQLite
    // migration of the same name; old rows get the time of this upgrade
    "ALTER TABLE transfer ADD COLUMN termination_by TEXT;
     ALTER TABLE transfer ADD COLUMN termination_code TEXT;
     ALTER TABLE transfer ADD COLUMN termination_reason TEXT;
     ALTER TABLE transfer ADD COLUMN created_at BIGINT NOT NULL DEFAULT 0;
     ALTER TABLE transfer ADD COLUMN updated_at BIGINT NOT NULL DEFAULT 0;
     UPDATE transfer
        SET created_at = CAST(EXTRACT(EPOCH FROM now()) AS BIGINT),
            updated_at = CAST(EXTRACT(EPOCH FROM now()) AS BIGINT);
     ALTER TABLE consumer_transfer ADD COLUMN termination_by TEXT;
     ALTER TABLE consumer_transfer ADD COLUMN termination_code TEXT;
     ALTER TABLE consumer_transfer ADD COLUMN termination_reason TEXT;
     ALTER TABLE consumer_transfer ADD COLUMN created_at BIGINT NOT NULL DEFAULT 0;
     ALTER TABLE consumer_transfer ADD COLUMN updated_at BIGINT NOT NULL DEFAULT 0;
     UPDATE consumer_transfer
        SET created_at = CAST(EXTRACT(EPOCH FROM now()) AS BIGINT),
            updated_at = CAST(EXTRACT(EPOCH FROM now()) AS BIGINT)",
    // 1.8: what the connector knows about the bundle version in use (ADR
    // 0043), as the SQLite migration of the same name
    "ALTER TABLE bundle_in_use ADD COLUMN manifest_sha256 TEXT;
     ALTER TABLE bundle_in_use ADD COLUMN key_thumbprint TEXT;
     ALTER TABLE bundle_in_use ADD COLUMN refused_by_key TEXT",
    // 1.8: the last signed pointer to the newest bundle version (ADR 0043),
    // as the SQLite migration of the same name
    "CREATE TABLE bundle_pointer (
        id              BIGINT PRIMARY KEY CHECK (id = 1),
        version         TEXT NOT NULL,
        manifest_sha256 TEXT NOT NULL,
        issued          TEXT NOT NULL,
        expires         TEXT NOT NULL,
        key_thumbprint  TEXT NOT NULL
     )",
];
