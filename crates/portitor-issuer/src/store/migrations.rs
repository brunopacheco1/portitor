// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The issuer's schema: its migrations, for `SQLite` and for PostgreSQL
//! ([`MIGRATIONS`]).

use portitor_runtime::database::Migrations;

/// The `SQLite` schema migrations, applied in order (see
/// `portitor_runtime::sqlite`). Never edit one; add a new one, and the
/// same change to [`POSTGRES_MIGRATIONS`].
pub(super) const SQLITE_MIGRATIONS: &[&str] = &[
    // 0.6: the issuer (ADR 0018)
    "CREATE TABLE participant (
        did           TEXT PRIMARY KEY,
        claims        TEXT NOT NULL,
        registered_at INTEGER NOT NULL
    );
    CREATE TABLE credential_request (
        issuer_pid     TEXT PRIMARY KEY,
        holder_did     TEXT NOT NULL,
        holder_pid     TEXT NOT NULL,
        credential_ids TEXT NOT NULL,
        access_token   TEXT,
        status         TEXT NOT NULL,
        delivery       TEXT,
        received_at    INTEGER NOT NULL,
        UNIQUE (holder_did, holder_pid)
    );
    CREATE TABLE issued_credential (
        id              TEXT PRIMARY KEY,
        issuer_pid      TEXT NOT NULL REFERENCES credential_request (issuer_pid),
        holder_did      TEXT NOT NULL,
        definition_id   TEXT NOT NULL,
        credential_type TEXT NOT NULL,
        profile         TEXT NOT NULL,
        status_index    INTEGER NOT NULL,
        issued_at       INTEGER NOT NULL,
        expires_at      INTEGER NOT NULL,
        revoked_at      INTEGER,
        UNIQUE (profile, status_index)
    );
    CREATE INDEX issued_credential_holder ON issued_credential (holder_did);
    CREATE TABLE outbox (
        issuer_pid      TEXT PRIMARY KEY REFERENCES credential_request (issuer_pid),
        message         TEXT NOT NULL,
        attempts        INTEGER NOT NULL,
        next_attempt_at INTEGER NOT NULL
    )",
    // 1.3: several processes on one database.
    // `used_token`: the token ids used by callers, until their token
    // expires (TD-09, `portitor_runtime::used_tokens`).
    // `status_list`: the signed status list credential of each profile,
    // stored with each revocation, and `kid`, the key that signed it
    // (TD-51).
    // The lease on a delivery while a process sends it (TD-57):
    // `lease_holder`, the id of that process; `lease_until`, when the
    // lease ends, in seconds since 1970. NULL: none.
    "CREATE TABLE used_token (
        token_id   TEXT PRIMARY KEY,
        expires_at INTEGER NOT NULL
    );
    CREATE INDEX used_token_expires_at ON used_token (expires_at);
    CREATE TABLE status_list (
        profile    TEXT PRIMARY KEY,
        credential TEXT NOT NULL,
        kid        TEXT NOT NULL
    );
    ALTER TABLE outbox ADD COLUMN lease_holder TEXT;
    ALTER TABLE outbox ADD COLUMN lease_until INTEGER",
    // 1.6: signing outside transactions (a key store answers slowly).
    // `reserved_by`, `reserved_until`: the reservation of a request
    // while its credentials are signed: who holds it (one try of one
    // process) and when it ends, seconds since 1970. NULL: none.
    // `reserved_position`: the status list positions a reservation
    // holds; no other request gets them.
    // `status_list.revoked_count`: how many revoked credentials the
    // stored list was built from. Revocations only add, so a list built
    // from more is newer (compare-and-swap). A list of 1.5 was stored
    // with every revocation, so it was built from all of them.
    "ALTER TABLE credential_request ADD COLUMN reserved_by TEXT;
    ALTER TABLE credential_request ADD COLUMN reserved_until INTEGER;
    CREATE TABLE reserved_position (
        profile      TEXT NOT NULL,
        status_index INTEGER NOT NULL,
        issuer_pid   TEXT NOT NULL REFERENCES credential_request (issuer_pid),
        PRIMARY KEY (profile, status_index)
    );
    CREATE INDEX reserved_position_request ON reserved_position (issuer_pid);
    ALTER TABLE status_list ADD COLUMN revoked_count INTEGER NOT NULL DEFAULT 0;
    UPDATE status_list SET revoked_count = (SELECT COUNT(*) FROM issued_credential c
        WHERE c.profile = status_list.profile AND c.revoked_at IS NOT NULL)",
];

/// The PostgreSQL schema migrations, since 1.3. The first one is the
/// schema of 1.3 as a whole: the `SQLite` migrations above, with
/// `BIGINT` for whole numbers. Never edit one; add a new one, and the
/// same change to [`SQLITE_MIGRATIONS`].
pub(super) const POSTGRES_MIGRATIONS: &[&str] = &[
    // 1.3: the schema as a whole
    "CREATE TABLE participant (
        did           TEXT PRIMARY KEY,
        claims        TEXT NOT NULL,
        registered_at BIGINT NOT NULL
    );
    CREATE TABLE credential_request (
        issuer_pid     TEXT PRIMARY KEY,
        holder_did     TEXT NOT NULL,
        holder_pid     TEXT NOT NULL,
        credential_ids TEXT NOT NULL,
        access_token   TEXT,
        status         TEXT NOT NULL,
        delivery       TEXT,
        received_at    BIGINT NOT NULL,
        UNIQUE (holder_did, holder_pid)
    );
    CREATE TABLE issued_credential (
        id              TEXT PRIMARY KEY,
        issuer_pid      TEXT NOT NULL REFERENCES credential_request (issuer_pid),
        holder_did      TEXT NOT NULL,
        definition_id   TEXT NOT NULL,
        credential_type TEXT NOT NULL,
        profile         TEXT NOT NULL,
        status_index    BIGINT NOT NULL,
        issued_at       BIGINT NOT NULL,
        expires_at      BIGINT NOT NULL,
        revoked_at      BIGINT,
        UNIQUE (profile, status_index)
    );
    CREATE INDEX issued_credential_holder ON issued_credential (holder_did);
    CREATE TABLE outbox (
        issuer_pid      TEXT PRIMARY KEY REFERENCES credential_request (issuer_pid),
        message         TEXT NOT NULL,
        attempts        BIGINT NOT NULL,
        next_attempt_at BIGINT NOT NULL,
        lease_holder    TEXT,
        lease_until     BIGINT
    );
    CREATE TABLE used_token (
        token_id   TEXT PRIMARY KEY,
        expires_at BIGINT NOT NULL
    );
    CREATE INDEX used_token_expires_at ON used_token (expires_at);
    CREATE TABLE status_list (
        profile    TEXT PRIMARY KEY,
        credential TEXT NOT NULL,
        kid        TEXT NOT NULL
    )",
    // 1.6: as the third `SQLite` migration
    "ALTER TABLE credential_request ADD COLUMN reserved_by TEXT;
    ALTER TABLE credential_request ADD COLUMN reserved_until BIGINT;
    CREATE TABLE reserved_position (
        profile      TEXT NOT NULL,
        status_index BIGINT NOT NULL,
        issuer_pid   TEXT NOT NULL REFERENCES credential_request (issuer_pid),
        PRIMARY KEY (profile, status_index)
    );
    CREATE INDEX reserved_position_request ON reserved_position (issuer_pid);
    ALTER TABLE status_list ADD COLUMN revoked_count BIGINT NOT NULL DEFAULT 0;
    UPDATE status_list SET revoked_count = (SELECT COUNT(*) FROM issued_credential c
        WHERE c.profile = status_list.profile AND c.revoked_at IS NOT NULL)",
];

/// The issuer's schema, for both databases.
pub const MIGRATIONS: Migrations = Migrations {
    component: "portitor-issuer",
    sqlite: SQLITE_MIGRATIONS,
    postgres: POSTGRES_MIGRATIONS,
};
