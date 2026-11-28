// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The identity component's schema: its migrations, for `SQLite` and for
//! PostgreSQL ([`MIGRATIONS`]).

use portitor_runtime::database::Migrations;

/// The `SQLite` schema migrations, applied in order (see
/// `portitor_runtime::sqlite`). Never edit one; add a new one, and the
/// same change to [`POSTGRES_MIGRATIONS`].
pub(super) const SQLITE_MIGRATIONS: &[&str] = &[
    // 0.5: credential requests, credentials and offers (ADR 0015)
    "CREATE TABLE credential_request (
        holder_pid TEXT PRIMARY KEY,
        issuer_did TEXT NOT NULL,
        status     TEXT NOT NULL
    );
    CREATE TABLE credential (
        id         TEXT PRIMARY KEY,
        issuer     TEXT NOT NULL,
        types      TEXT NOT NULL,
        profile    TEXT NOT NULL,
        expires_at INTEGER,
        holder_pid TEXT NOT NULL,
        jwt        TEXT NOT NULL
    );
    CREATE TABLE credential_offer (
        issuer        TEXT NOT NULL,
        credential_id TEXT NOT NULL,
        credential    TEXT NOT NULL,
        received_at   INTEGER NOT NULL,
        PRIMARY KEY (issuer, credential_id)
    )",
    // 0.6: requests sent to the issuer by this component (DCP 6.4): what
    // was asked, where the status is, the access token sent (ADR 0018)
    "ALTER TABLE credential_request ADD COLUMN credential_ids TEXT NOT NULL DEFAULT '[]';
    ALTER TABLE credential_request ADD COLUMN status_url TEXT;
    ALTER TABLE credential_request ADD COLUMN access_token_id TEXT;
    ALTER TABLE credential_request ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE credential_request ADD COLUMN issuer_pid TEXT;
    ALTER TABLE credential_request ADD COLUMN send_error TEXT",
    // 0.8: Gaia-X compliance runs (ADR 0021)
    "CREATE TABLE gaiax_run (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        started_at  INTEGER NOT NULL,
        finished_at INTEGER,
        outcome     TEXT NOT NULL,
        error       TEXT
    )",
    // 1.3: the token ids used by callers, until their token expires
    // (TD-09, `portitor_runtime::used_tokens`)
    "CREATE TABLE used_token (
        token_id   TEXT PRIMARY KEY,
        expires_at INTEGER NOT NULL
    );
    CREATE INDEX used_token_expires_at ON used_token (expires_at)",
    // 1.3 (loops): the leases of work one process at a time does: the
    // Gaia-X compliance run (ADR 0029, decision 6; TD-56;
    // `portitor_runtime::leases`). `lease_holder`: the id of the process
    // that holds it; `lease_until`: when it ends, in seconds since 1970
    "CREATE TABLE lease (
        kind         TEXT NOT NULL,
        id           TEXT NOT NULL,
        lease_holder TEXT NOT NULL,
        lease_until  INTEGER NOT NULL,
        PRIMARY KEY (kind, id)
    )",
    // 1.4: what the last status check of a held credential found (TD-20):
    // `VALID`, `REVOKED`, `SUSPENDED` or `UNCHECKABLE` (`HeldStatus`), and
    // when, in seconds since 1970; NULL until a check found an answer
    "ALTER TABLE credential ADD COLUMN status_state TEXT;
    ALTER TABLE credential ADD COLUMN status_checked_at INTEGER",
];

/// The PostgreSQL schema migrations, since 1.3. The first one is the
/// schema of 1.3 as a whole: the `SQLite` migrations above, with
/// `BIGINT` for whole numbers and an identity column where `SQLite`
/// counted the rows. Never edit one; add a new one, and the same change
/// to [`SQLITE_MIGRATIONS`].
pub(super) const POSTGRES_MIGRATIONS: &[&str] = &[
    // 1.3: the schema as a whole
    "CREATE TABLE credential_request (
        holder_pid      TEXT PRIMARY KEY,
        issuer_did      TEXT NOT NULL,
        status          TEXT NOT NULL,
        credential_ids  TEXT NOT NULL DEFAULT '[]',
        status_url      TEXT,
        access_token_id TEXT,
        created_at      BIGINT NOT NULL DEFAULT 0,
        issuer_pid      TEXT,
        send_error      TEXT
    );
    CREATE TABLE credential (
        id         TEXT PRIMARY KEY,
        issuer     TEXT NOT NULL,
        types      TEXT NOT NULL,
        profile    TEXT NOT NULL,
        expires_at BIGINT,
        holder_pid TEXT NOT NULL,
        jwt        TEXT NOT NULL
    );
    CREATE TABLE credential_offer (
        issuer        TEXT NOT NULL,
        credential_id TEXT NOT NULL,
        credential    TEXT NOT NULL,
        received_at   BIGINT NOT NULL,
        PRIMARY KEY (issuer, credential_id)
    );
    CREATE TABLE gaiax_run (
        id          BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        started_at  BIGINT NOT NULL,
        finished_at BIGINT,
        outcome     TEXT NOT NULL,
        error       TEXT
    );
    CREATE TABLE used_token (
        token_id   TEXT PRIMARY KEY,
        expires_at BIGINT NOT NULL
    );
    CREATE INDEX used_token_expires_at ON used_token (expires_at)",
    // 1.3 (loops): the leases of work one process at a time does, as the
    // SQLite migration of the same name
    "CREATE TABLE lease (
        kind         TEXT NOT NULL,
        id           TEXT NOT NULL,
        lease_holder TEXT NOT NULL,
        lease_until  BIGINT NOT NULL,
        PRIMARY KEY (kind, id)
    )",
    // 1.4: the credential's last status check, as the SQLite migration of
    // the same name (TD-20)
    "ALTER TABLE credential ADD COLUMN status_state TEXT;
    ALTER TABLE credential ADD COLUMN status_checked_at BIGINT",
];

/// The identity component's schema, for both databases.
pub const MIGRATIONS: Migrations = Migrations {
    component: "portitor-identity",
    sqlite: SQLITE_MIGRATIONS,
    postgres: POSTGRES_MIGRATIONS,
};
