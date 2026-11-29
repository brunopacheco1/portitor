// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The database layer on a real PostgreSQL server
//! (`PORTITOR_TEST_DATABASE_URL`; without it these tests do nothing,
//! unless `PORTITOR_TEST_REQUIRE_POSTGRES` is `true`, as in CI).
#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use portitor_runtime::database::{Database, DatabaseSetting, DbError, Executor, Migrations};
use portitor_runtime::testing::databases;
use portitor_runtime::values;

const COUNTER: Migrations = Migrations {
    component: "portitor-test",
    sqlite: &["CREATE TABLE counter (id TEXT PRIMARY KEY, n INTEGER NOT NULL)"],
    postgres: &[
        "CREATE TABLE counter (id TEXT PRIMARY KEY, n BIGINT NOT NULL)",
        "CREATE TABLE note (text TEXT, data BYTEA, flag BOOLEAN)",
    ],
};

fn open(
    settings: &portitor_runtime::database::postgres::Settings,
    m: &Migrations,
) -> Result<Database, DbError> {
    Database::open(&DatabaseSetting::Postgres(Box::new(settings.clone())), m)
}

#[test]
fn values_go_in_and_come_back_unchanged() {
    let Some(db) = databases::fresh_postgres(&COUNTER) else {
        return;
    };
    db.execute(
        "INSERT INTO note (text, data, flag) VALUES ($1, $2, $3)",
        values!["é ✓", vec![0_u8, 255], true],
    )
    .unwrap();
    db.execute(
        "INSERT INTO note (text, data, flag) VALUES ($1, $2, $3)",
        values![None::<String>, None::<Vec<u8>>, None::<bool>],
    )
    .unwrap();
    let rows = db
        .query(
            "SELECT text, data, flag FROM note ORDER BY text NULLS LAST",
            values![],
        )
        .unwrap();
    assert_eq!(rows[0].get::<String>(0).unwrap(), "é ✓");
    assert_eq!(rows[0].get::<Vec<u8>>(1).unwrap(), vec![0, 255]);
    assert!(rows[0].get::<bool>(2).unwrap());
    assert_eq!(rows[1].get::<Option<String>>(0).unwrap(), None);
    assert_eq!(rows[1].get::<Option<bool>>(2).unwrap(), None);
}

/// A store's own error type, as the identity's and the issuer's
/// `StoreError`: it keeps the text of a database error, not its SQLSTATE
/// code.
#[derive(Debug)]
struct TextOnly(#[allow(dead_code)] String);

impl From<DbError> for TextOnly {
    fn from(e: DbError) -> Self {
        Self(e.message)
    }
}

/// Two threads add 1 to the same counter 50 times each, every addition
/// a read then a write in one transaction: with SERIALIZABLE and the
/// tries again, no addition is lost. The transaction returns an error
/// type without the SQLSTATE code, and still sees the collisions
/// (TD-72).
#[test]
fn colliding_transactions_are_tried_again_and_lose_nothing() {
    let Some(url) = databases::postgres_url() else {
        return;
    };
    let settings = databases::fresh_postgres_settings(&url);
    // two pools: two "replicas" of one component
    let a = Arc::new(open(&settings, &COUNTER).unwrap());
    let b = Arc::new(open(&settings, &COUNTER).unwrap());
    a.execute("INSERT INTO counter (id, n) VALUES ('c', 0)", values![])
        .unwrap();
    // how often the transactions' work ran, tries again included
    let runs = Arc::new(AtomicUsize::new(0));
    let add = |db: Arc<Database>, runs: Arc<AtomicUsize>| {
        std::thread::spawn(move || {
            for _ in 0..50 {
                db.transaction(|tx| -> Result<(), TextOnly> {
                    runs.fetch_add(1, Ordering::SeqCst);
                    let n: i64 = tx
                        .query_one("SELECT n FROM counter WHERE id = 'c'", values![])?
                        .unwrap()
                        .get(0)?;
                    // a pause between the read and the write, so the two
                    // threads surely collide
                    std::thread::sleep(Duration::from_millis(1));
                    tx.execute("UPDATE counter SET n = $1 WHERE id = 'c'", values![n + 1])?;
                    Ok(())
                })
                .unwrap();
            }
        })
    };
    let ta = add(Arc::clone(&a), Arc::clone(&runs));
    let tb = add(Arc::clone(&b), Arc::clone(&runs));
    ta.join().unwrap();
    tb.join().unwrap();
    assert_eq!(counter(&a), 100);
    // some work ran again: collisions really happened
    let runs = runs.load(Ordering::SeqCst);
    assert!(runs > 100, "{runs} runs for 100 additions: no collision");
}

/// The counter's value.
fn counter(db: &Database) -> i64 {
    db.query_one("SELECT n FROM counter WHERE id = 'c'", values![])
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap()
}

/// Any other error of the database, such as a duplicate key (SQLSTATE
/// `23505`), turned into the store's own error type, ends the
/// transaction at once: its work runs once.
#[test]
fn another_failure_is_not_tried_again() {
    let Some(db) = databases::fresh_postgres(&COUNTER) else {
        return;
    };
    db.execute("INSERT INTO counter (id, n) VALUES ('c', 0)", values![])
        .unwrap();
    let mut runs = 0;
    let result = db.transaction(|tx| -> Result<(), TextOnly> {
        runs += 1;
        tx.execute("INSERT INTO counter (id, n) VALUES ('c', 1)", values![])?;
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(runs, 1);
    assert_eq!(counter(&db), 0);
}

/// Work that drops the error of a collision and returns `Ok` still runs
/// again: the transaction is aborted on the server whatever the work
/// says (TD-72), and the second run's result is the one kept.
#[test]
fn a_collision_the_work_drops_is_still_tried_again() {
    let Some(url) = databases::postgres_url() else {
        return;
    };
    let settings = databases::fresh_postgres_settings(&url);
    let a = open(&settings, &COUNTER).unwrap();
    let b = open(&settings, &COUNTER).unwrap();
    a.execute("INSERT INTO counter (id, n) VALUES ('c', 0)", values![])
        .unwrap();
    let mut runs = 0;
    a.transaction(|tx| -> Result<(), TextOnly> {
        runs += 1;
        // the read takes the transaction's snapshot
        tx.query_one("SELECT n FROM counter WHERE id = 'c'", values![])?;
        if runs == 1 {
            // another replica changes the row after that snapshot
            b.execute("UPDATE counter SET n = n + 10 WHERE id = 'c'", values![])
                .unwrap();
        }
        // in the first run this collides (SQLSTATE 40001); the work
        // drops the error
        let _ = tx.execute("UPDATE counter SET n = n + 1 WHERE id = 'c'", values![]);
        Ok(())
    })
    .unwrap();
    assert_eq!(runs, 2);
    assert_eq!(counter(&a), 11);
}

#[test]
fn replicas_that_start_together_migrate_once() {
    let Some(url) = databases::postgres_url() else {
        return;
    };
    let settings = Arc::new(databases::fresh_postgres_settings(&url));
    let starts: Vec<_> = (0..4)
        .map(|_| {
            let settings = Arc::clone(&settings);
            std::thread::spawn(move || open(&settings, &COUNTER).map(|_| ()))
        })
        .collect();
    for start in starts {
        start.join().unwrap().unwrap();
    }
    let db = open(&settings, &COUNTER).unwrap();
    let version: i64 = db
        .query_one("SELECT version FROM portitor_schema", values![])
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(version, 2);
}

#[test]
fn another_component_and_a_newer_schema_are_refused() {
    let Some(url) = databases::postgres_url() else {
        return;
    };
    let settings = databases::fresh_postgres_settings(&url);
    drop(open(&settings, &COUNTER).unwrap());
    let other = Migrations {
        component: "portitor-other",
        ..COUNTER
    };
    let err = open(&settings, &other).unwrap_err();
    assert!(err.message.contains("schema of portitor-test"), "{err}");
    let older = Migrations {
        postgres: &COUNTER.postgres[..1],
        ..COUNTER
    };
    let err = open(&settings, &older).unwrap_err();
    assert!(err.message.contains("newer"), "{err}");
}

#[test]
fn a_failed_transaction_keeps_nothing_and_the_error_has_its_code() {
    let Some(db) = databases::fresh_postgres(&COUNTER) else {
        return;
    };
    let result: Result<(), DbError> = db.transaction(|tx| {
        tx.execute("INSERT INTO counter (id, n) VALUES ('x', 1)", values![])?;
        tx.execute("INSERT INTO counter (id, n) VALUES ('x', 2)", values![])?;
        Ok(())
    });
    assert_eq!(result.unwrap_err().code.as_deref(), Some("23505"));
    assert!(
        db.query("SELECT id FROM counter", values![])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn every_test_database_runs_the_same_sql() {
    for db in databases::all(&COUNTER) {
        db.execute(
            "INSERT INTO counter (id, n) VALUES ($1, $2) ON CONFLICT (id) DO NOTHING",
            values!["a", 1_i64],
        )
        .unwrap();
        let changed = db
            .execute(
                "INSERT INTO counter (id, n) VALUES ($1, $2) ON CONFLICT (id) DO NOTHING",
                values!["a", 2_i64],
            )
            .unwrap();
        assert_eq!(changed, 0, "{db:?}");
        let rows = db.query(
            "SELECT id, n FROM counter WHERE id = $1 RETURNING",
            values!["a"],
        );
        assert!(rows.is_err(), "bad SQL is an error, not a panic");
    }
}

/// Store calls come from request handlers, on tokio's threads; waiting
/// for the database there must work, also on a one-thread runtime.
#[tokio::test(flavor = "current_thread")]
async fn calls_from_inside_a_tokio_runtime_work() {
    let Some(db) = databases::fresh_postgres(&COUNTER) else {
        return;
    };
    db.execute("INSERT INTO counter (id, n) VALUES ('t', 1)", values![])
        .unwrap();
    let n: i64 = db
        .query_one("SELECT n FROM counter", values![])
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(n, 1);
}

/// With `PORTITOR_TEST_DATABASE_TLS_URL` (a server with TLS, its
/// certificate from a test CA for `localhost`, that CA in `sslrootcert`;
/// CI sets it), the connection is encrypted and the certificate checked:
/// a wrong host name is refused, and so are the system's CAs
/// (`sslrootcert=system`), which do not hold the test CA.
#[test]
fn tls_connections_check_the_server() {
    let Some(url) = portitor_runtime::settings::text_from_env("PORTITOR_TEST_DATABASE_TLS_URL")
    else {
        return;
    };
    let settings = databases::fresh_postgres_settings(&url);
    let db = open(&settings, &COUNTER).unwrap();
    let ssl: bool = db
        .query_one(
            "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
            values![],
        )
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert!(ssl, "the connection is encrypted");
    let wrong_host = url.replacen("localhost", "127.0.0.1", 1);
    let settings =
        portitor_runtime::database::postgres::Settings::from_url(&wrong_host, None).unwrap();
    let err = open(&settings, &COUNTER).unwrap_err();
    assert!(err.message.contains("cannot connect"), "{err}");
    let (base, _) = url.split_once('?').unwrap();
    let system = format!("{base}?sslrootcert=system");
    let settings = portitor_runtime::database::postgres::Settings::from_url(&system, None).unwrap();
    let err = open(&settings, &COUNTER).unwrap_err();
    assert!(err.message.contains("certificate"), "{err}");
}

/// A statement may run 30 seconds unless the URL says otherwise.
#[test]
fn statements_have_a_time_limit() {
    let Some(db) = databases::fresh_postgres(&COUNTER) else {
        return;
    };
    let limit: String = db
        .query_one("SHOW statement_timeout", values![])
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(limit, "30s");
    let err = db
        .transaction(|tx| {
            tx.execute("SET LOCAL statement_timeout = 50", values![])?;
            tx.query("SELECT pg_sleep(1)", values![])
        })
        .unwrap_err();
    assert_eq!(err.code.as_deref(), Some("57014"), "{err}");
}

/// A test database is dropped from the server once its settings and the
/// databases opened with them are gone, so test runs leave none behind.
#[test]
fn a_test_database_is_dropped_after_its_test() {
    let Some(url) = databases::postgres_url() else {
        return;
    };
    let settings = databases::fresh_postgres_settings(&url);
    let db = open(&settings, &COUNTER).unwrap();
    let name: String = db
        .query_one("SELECT current_database()::text", values![])
        .unwrap()
        .unwrap()
        .get(0)
        .unwrap();
    assert!(name.starts_with("portitor_test_"), "{name}");
    drop(settings);
    // still open: the database stays
    db.query("SELECT 1", values![]).unwrap();
    drop(db);
    let password = portitor_runtime::settings::text_from_env("PORTITOR_TEST_DATABASE_PASSWORD");
    let admin = portitor_runtime::database::postgres::Settings::from_url(&url, password).unwrap();
    let left = portitor_runtime::database::postgres::database_exists(&admin, &name).unwrap();
    assert!(!left, "{name} is still there");
}
