// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! PostgreSQL behind the synchronous store ports (ADR 0029).
//!
//! The store ports are plain functions, called from request handlers
//! that run on tokio. `tokio-postgres` is asynchronous, so this module
//! bridges the two:
//!
//! - each connection's socket is driven by a task on a small runtime of
//!   its own, on its own thread (the "database thread");
//! - a store's call waits for its answer on the calling thread
//!   ([`block_on`]), the way it waited for the `SQLite` lock before.
//!
//! A client's query only passes messages to its connection task, so
//! waiting for it needs no tokio runtime on the calling thread.
//!
//! The calling thread is usually one of tokio's worker threads: a
//! request handler or a background loop calls a store port, which is a
//! plain function. The worker is then parked for the database's round
//! trip, and for the short pause before a transaction that collided runs
//! again ([`pause_after_collision`]); other tasks wait for another worker
//! meanwhile.
//! Besides requests, two loops call the database from async code this
//! way: the connector's outbox loop (`take_up`, every second) and each
//! running download's or push's state watchdog in the data plane
//! (`flows.get`, every 5 seconds). The cost is measured and accepted for
//! now (TD-40; asynchronous store ports are planned for 1.12).
//!
//! Why not tokio's own ways to wait: `Handle::block_on` panics when
//! called from async code, which runs on a worker; `spawn_blocking` (or `block_in_place`) would need every caller
//! up to the request handler to be async, or to know that it is on a
//! worker, and the store ports are synchronous (TD-40). [`block_on`]
//! here only parks the calling thread until the database thread wakes it.

use std::cell::Cell;
use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;
use std::time::{Duration, Instant};

use tokio_postgres::Client;
use tokio_postgres::types::{IsNull, ToSql, Type, to_sql_checked};

use super::{DbError, Executor, Migrations, Row, Value};

mod settings;

pub use settings::Settings;

/// How long, in all, a transaction is run again while PostgreSQL keeps
/// answering that it collided with another one. A try that would start
/// later gives up with the database's error.
pub const COLLISION_BUDGET: Duration = Duration::from_secs(5);

/// How many times a transaction runs at most, whatever time is left in
/// [`COLLISION_BUDGET`].
pub const MAX_TRIES: u32 = 50;

/// The longest pause after the first collision, in milliseconds; it
/// doubles after each further one, up to [`LONGEST_PAUSE_MS`].
const FIRST_PAUSE_MS: u64 = 5;

/// The longest pause after any collision, in milliseconds.
const LONGEST_PAUSE_MS: u64 = 200;

/// Connections a process keeps open at most.
const POOL_SIZE: usize = 10;

/// How long a call waits for a free connection before it fails, as the
/// `SQLite` busy timeout did.
const WAIT_FOR_A_CONNECTION: Duration = Duration::from_secs(5);

/// How long a call waits for the server's answer before it gives up and
/// drops the connection: the statement timeout and 10 seconds for the
/// network, so a slow statement ends with the server's own error first.
/// It ends the wait on a connection that died without closing (a
/// failover, a network cut), which would otherwise block the calling
/// thread for good.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(40);

/// The lock every Portitor process takes while it migrates, so that
/// replicas that start together migrate one after the other: the text
/// "portitor" as a number.
const MIGRATION_LOCK: i64 = 0x706f_7274_6974_6f72;

/// A pool of PostgreSQL connections, for one process.
pub struct Pool {
    // dropped in this order: the connections, the database thread, then
    // the settings (which may drop a test database)
    idle: Mutex<Idle>,
    returned: Condvar,
    /// The database thread's runtime, which drives the connections.
    runtime: tokio::runtime::Handle,
    /// Dropped with the pool: ends the database thread.
    _stop: tokio::sync::oneshot::Sender<()>,
    settings: Settings,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool")
            .field("database", &self.settings.shown)
            .finish_non_exhaustive()
    }
}

/// The connections not in use, and how many exist in all.
struct Idle {
    clients: Vec<Client>,
    open: usize,
}

impl Pool {
    /// Starts the database thread, connects, and brings the schema up to
    /// date under a lock that replicas share.
    ///
    /// # Errors
    /// The database cannot be reached, a migration fails, the schema is
    /// newer than this Portitor, or it belongs to another component.
    pub fn open(settings: &Settings, migrations: &Migrations) -> Result<Self, DbError> {
        let pool = Self::start(settings)?;
        pool.migrate(migrations)?;
        Ok(pool)
    }

    /// Starts the database thread; connections are opened when needed.
    fn start(settings: &Settings) -> Result<Self, DbError> {
        let (runtime, stop) = start_database_thread()?;
        Ok(Self {
            settings: settings.clone(),
            runtime,
            _stop: stop,
            idle: Mutex::new(Idle {
                clients: Vec::new(),
                open: 0,
            }),
            returned: Condvar::new(),
        })
    }

    /// Runs one statement and returns its rows.
    ///
    /// # Errors
    /// The database refused it or could not be reached.
    pub fn query(&self, sql: &str, values: &[Value]) -> Result<Vec<Row>, DbError> {
        let mut taken = self.take()?;
        let (client, timed_out) = taken.parts()?;
        PgRunner { client, timed_out }.query(sql, values)
    }

    /// Runs one statement and returns how many rows it changed.
    ///
    /// # Errors
    /// The database refused it or could not be reached.
    pub fn execute(&self, sql: &str, values: &[Value]) -> Result<u64, DbError> {
        let mut taken = self.take()?;
        let (client, timed_out) = taken.parts()?;
        PgRunner { client, timed_out }.execute(sql, values)
    }

    /// [`super::Database::transaction`] on PostgreSQL.
    pub(super) fn transaction<T, E: From<DbError>>(
        &self,
        work: &mut dyn FnMut(&dyn Executor) -> Result<T, E>,
    ) -> Result<T, E> {
        let started = Instant::now();
        let mut tries: u32 = 0;
        loop {
            tries += 1;
            let outcome = {
                let mut taken = self.take()?;
                let (client, timed_out) = taken.parts()?;
                run_once(client, timed_out, work)
                // `taken` is dropped here: the connection goes back to the
                // pool before the pause, so the transaction that won can
                // use it meanwhile
            };
            match outcome {
                TryOutcome::Finished(result) => return result,
                TryOutcome::Collided(error) => {
                    // another transaction won; ours rolled back: run it
                    // again after a random pause, unless the tries or the
                    // time are used up
                    let pause = pause_after_collision(tries);
                    if tries >= MAX_TRIES || started.elapsed() + pause > COLLISION_BUDGET {
                        return Err(error);
                    }
                    std::thread::sleep(pause);
                }
            }
        }
    }

    /// Applies the migrations not applied yet, in one transaction, while
    /// holding [`MIGRATION_LOCK`]: a replica that starts at the same time
    /// waits, then finds them applied.
    fn migrate(&self, migrations: &Migrations) -> Result<(), DbError> {
        let mut taken = self.take()?;
        let (client, _) = taken.parts()?;
        block_on(async {
            let tx = client.transaction().await.map_err(pg_error)?;
            take_migration_lock(&tx).await?;
            let applied = applied_version(&tx, migrations).await?;
            apply_migrations(&tx, migrations, applied).await?;
            tx.commit().await.map_err(pg_error)
        })
    }
}

/// Step 1 of [`Pool::migrate`]: waits for [`MIGRATION_LOCK`], which the
/// transaction `tx` holds until it ends, and creates the table of schema
/// versions if it is not there. No time limit: waiting for another
/// replica's migrations, or migrating a large database, may take longer
/// than a statement may.
async fn take_migration_lock(tx: &tokio_postgres::Transaction<'_>) -> Result<(), DbError> {
    tx.batch_execute("SET LOCAL statement_timeout = 0")
        .await
        .map_err(pg_error)?;
    tx.execute("SELECT pg_advisory_xact_lock($1)", &[&MIGRATION_LOCK])
        .await
        .map_err(pg_error)?;
    tx.batch_execute(
        "CREATE TABLE IF NOT EXISTS portitor_schema (
            component TEXT NOT NULL,
            version   BIGINT NOT NULL
         )",
    )
    .await
    .map_err(pg_error)?;
    Ok(())
}

/// Step 2 of [`Pool::migrate`]: how many migrations the database has
/// applied; 0 for a new database, which is marked as this component's.
/// A database of another component is refused.
async fn applied_version(
    tx: &tokio_postgres::Transaction<'_>,
    migrations: &Migrations,
) -> Result<i64, DbError> {
    let stored = tx
        .query("SELECT component, version FROM portitor_schema", &[])
        .await
        .map_err(pg_error)?;
    match stored.as_slice() {
        [] => {
            tx.execute(
                "INSERT INTO portitor_schema (component, version) VALUES ($1, 0)",
                &[&migrations.component],
            )
            .await
            .map_err(pg_error)?;
            Ok(0)
        }
        [row] => {
            let component: String = row.get(0);
            if component != migrations.component {
                return Err(DbError::new(format!(
                    "this database holds the schema of {component}; give {} a \
                     database of its own",
                    migrations.component
                )));
            }
            Ok(row.get::<_, i64>(1))
        }
        _ => Err(DbError::new("portitor_schema has more than one row")),
    }
}

/// Step 3 of [`Pool::migrate`]: applies the migrations after the first
/// `applied`, and records the new version. A schema newer than this
/// Portitor is refused.
async fn apply_migrations(
    tx: &tokio_postgres::Transaction<'_>,
    migrations: &Migrations,
    applied: i64,
) -> Result<(), DbError> {
    let known = i64::try_from(migrations.postgres.len()).unwrap_or(i64::MAX);
    if applied > known {
        return Err(DbError::new(format!(
            "database schema version {applied} is newer than this Portitor ({known})"
        )));
    }
    let from = usize::try_from(applied)
        .map_err(|_| DbError::new(format!("invalid schema version {applied}")))?;
    for sql in &migrations.postgres[from..] {
        tx.batch_execute(sql).await.map_err(pg_error)?;
    }
    tx.execute("UPDATE portitor_schema SET version = $1", &[&known])
        .await
        .map_err(pg_error)?;
    Ok(())
}

impl Pool {
    /// A connection: an idle one, a new one when fewer than
    /// [`POOL_SIZE`] are open, or the next one given back.
    fn take(&self) -> Result<Taken<'_>, DbError> {
        let deadline = Instant::now() + WAIT_FOR_A_CONNECTION;
        let mut idle = self.lock_idle();
        loop {
            while let Some(client) = idle.clients.pop() {
                if client.is_closed() {
                    // the server or the network closed it: forget it
                    idle.open -= 1;
                } else {
                    return Ok(Taken::new(self, client));
                }
            }
            if idle.open < POOL_SIZE {
                idle.open += 1;
                drop(idle);
                return match self.connect() {
                    Ok(client) => Ok(Taken::new(self, client)),
                    Err(e) => {
                        self.lock_idle().open -= 1;
                        Err(e)
                    }
                };
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(DbError::new(format!(
                    "all {POOL_SIZE} database connections stayed busy for {}s",
                    WAIT_FOR_A_CONNECTION.as_secs()
                )));
            }
            idle = self
                .returned
                .wait_timeout(idle, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn lock_idle(&self) -> MutexGuard<'_, Idle> {
        // the list stays valid whatever a panicking holder was doing
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens a connection; its socket is driven on the database thread.
    fn connect(&self) -> Result<Client, DbError> {
        let config = self.settings.config.clone();
        let tls = self.settings.tls.clone();
        let shown = self.settings.shown.clone();
        let connecting = self.runtime.spawn(async move {
            // two branches that look the same: `config.connect` is generic
            // over the TLS type, and `connection` has a different type in
            // each, so they cannot share one `let`
            let client = if let Some(tls) = tls {
                let tls = super::postgres_tls::MakeRustlsConnect::new(tls);
                let (client, connection) = config.connect(tls).await?;
                tokio::spawn(drive(connection, shown));
                client
            } else {
                let (client, connection) = config.connect(tokio_postgres::NoTls).await?;
                tokio::spawn(drive(connection, shown));
                client
            };
            Ok::<_, tokio_postgres::Error>(client)
        });
        match block_on(connecting) {
            Ok(Ok(client)) => Ok(client),
            Ok(Err(e)) => Err(DbError::new(format!(
                "cannot connect to {}: {}",
                self.settings.shown,
                pg_error(e)
            ))),
            Err(e) => Err(DbError::new(format!("database thread: {e}"))),
        }
    }
}

/// Creates the empty database `name` on the server of `admin`, for
/// tests. `name` must be a plain identifier (letters, digits, `_`).
///
/// # Errors
/// `name` is not a plain identifier, or the server refused.
#[cfg(any(test, feature = "test-support"))]
pub fn create_database(admin: &Settings, name: &str) -> Result<(), DbError> {
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(DbError::new(format!("not a plain database name: {name}")));
    }
    let pool = Pool::start(admin)?;
    // CREATE DATABASE takes no parameters and cannot run in a transaction
    pool.execute(&format!("CREATE DATABASE {name}"), &[])
        .map(|_| ())
}

/// Whether the database `name` exists on the server of `admin`, for
/// tests.
///
/// # Errors
/// The server cannot be reached.
#[cfg(any(test, feature = "test-support"))]
pub fn database_exists(admin: &Settings, name: &str) -> Result<bool, DbError> {
    let pool = Pool::start(admin)?;
    let rows = pool.query(
        "SELECT 1 FROM pg_database WHERE datname = $1",
        &[Value::from(name)],
    )?;
    Ok(!rows.is_empty())
}

/// Drives one connection's socket until it closes.
async fn drive<F>(connection: F, shown: String)
where
    F: Future<Output = Result<(), tokio_postgres::Error>>,
{
    if let Err(e) = connection.await {
        tracing::warn!(database = %shown, error = %e, "database connection closed");
    }
}

/// A connection taken from the pool; given back when dropped, unless
/// the server did not answer it in time.
struct Taken<'p> {
    pool: &'p Pool,
    /// Always `Some` until `drop` gives it back.
    client: Option<Client>,
    /// Set when a call on it waited longer than [`ANSWER_TIMEOUT`]: the
    /// connection may be dead, or still busy with that call, so it is
    /// closed instead of given back.
    timed_out: Cell<bool>,
}

impl<'p> Taken<'p> {
    fn new(pool: &'p Pool, client: Client) -> Self {
        Self {
            pool,
            client: Some(client),
            timed_out: Cell::new(false),
        }
    }

    /// The connection, and the flag its calls set when they time out.
    fn parts(&mut self) -> Result<(&mut Client, &Cell<bool>), DbError> {
        match self.client.as_mut() {
            Some(client) => Ok((client, &self.timed_out)),
            None => Err(DbError::new("database connection already given back")),
        }
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        let Some(client) = self.client.take() else {
            return;
        };
        let mut idle = self.pool.lock_idle();
        if self.timed_out.get() {
            // dropping the client closes the connection; a new one is
            // opened in its place when needed
            idle.open -= 1;
            drop(client);
        } else {
            idle.clients.push(client);
        }
        drop(idle);
        self.pool.returned.notify_one();
    }
}

/// Waits for the server's answer to one call, at most
/// [`ANSWER_TIMEOUT`]; on timeout sets `timed_out`, so the connection is
/// not used again.
fn answer<T>(
    call: impl Future<Output = Result<T, tokio_postgres::Error>>,
    timed_out: &Cell<bool>,
) -> Result<T, DbError> {
    answer_within(call, ANSWER_TIMEOUT, timed_out)
}

/// [`answer`], with the time to wait given (for its test).
fn answer_within<T>(
    call: impl Future<Output = Result<T, tokio_postgres::Error>>,
    wait: Duration,
    timed_out: &Cell<bool>,
) -> Result<T, DbError> {
    if let Some(result) = block_on_until(call, Instant::now() + wait) {
        return result.map_err(pg_error);
    }
    timed_out.set(true);
    Err(DbError::new(format!(
        "the database did not answer within {}s",
        wait.as_secs()
    )))
}

/// Statements on one PostgreSQL client, outside a transaction.
///
/// [`PgTx`] below is the same code for a transaction. `Client` and
/// `Transaction` have the same `query` and `execute` methods; their
/// common trait in `tokio-postgres`, `GenericClient`, could only be used
/// as a generic parameter (its methods are generic). For two methods of
/// two lines each, writing them twice reads more easily than one generic
/// struct with its bounds.
struct PgRunner<'c> {
    client: &'c Client,
    timed_out: &'c Cell<bool>,
}

impl Executor for PgRunner<'_> {
    fn query(&self, sql: &str, values: &[Value]) -> Result<Vec<Row>, DbError> {
        let params = params(values);
        let rows = answer(self.client.query(sql, &params), self.timed_out)?;
        rows.iter().map(row_from_pg).collect()
    }

    fn execute(&self, sql: &str, values: &[Value]) -> Result<u64, DbError> {
        let params = params(values);
        answer(self.client.execute(sql, &params), self.timed_out)
    }
}

/// Statements inside one PostgreSQL transaction.
///
/// It also notes when the database answers one of them that the
/// transaction collided with another one: the store's `work` may turn
/// that error into its own error type, without the SQLSTATE code, and
/// the transaction must still run again (TD-72).
struct PgTx<'t, 'c> {
    tx: &'t tokio_postgres::Transaction<'c>,
    timed_out: &'t Cell<bool>,
    /// The first collision a statement met, if one did.
    collision: &'t Cell<Option<DbError>>,
}

impl PgTx<'_, '_> {
    /// `result`, after noting the collision in it, if it is one.
    fn noting_collision<R>(&self, result: Result<R, DbError>) -> Result<R, DbError> {
        if let Err(e) = &result
            && is_collision(e)
        {
            // keeps the first one: a statement after a collision fails
            // with "current transaction is aborted", which says less
            let first = self.collision.take().unwrap_or_else(|| e.clone());
            self.collision.set(Some(first));
        }
        result
    }
}

impl Executor for PgTx<'_, '_> {
    fn query(&self, sql: &str, values: &[Value]) -> Result<Vec<Row>, DbError> {
        let params = params(values);
        let rows = self.noting_collision(answer(self.tx.query(sql, &params), self.timed_out))?;
        rows.iter().map(row_from_pg).collect()
    }

    fn execute(&self, sql: &str, values: &[Value]) -> Result<u64, DbError> {
        let params = params(values);
        self.noting_collision(answer(self.tx.execute(sql, &params), self.timed_out))
    }
}

/// How one try of a transaction ended.
enum TryOutcome<T, E> {
    /// Committed, or failed for a reason that running it again does not
    /// change.
    Finished(Result<T, E>),
    /// PostgreSQL said it collided with another transaction: rolled back,
    /// and it may succeed when run again. The error is what the
    /// transaction returns when no try is left.
    Collided(E),
}

/// One try of a transaction. Rolled back when `work` fails: the
/// transaction is dropped without `commit`.
fn run_once<T, E: From<DbError>>(
    client: &mut Client,
    timed_out: &Cell<bool>,
    work: &mut dyn FnMut(&dyn Executor) -> Result<T, E>,
) -> TryOutcome<T, E> {
    let starting = client
        .build_transaction()
        .isolation_level(tokio_postgres::IsolationLevel::Serializable)
        .start();
    let tx = match answer(starting, timed_out) {
        Ok(tx) => tx,
        Err(e) => return database_failed(e),
    };
    let collision = Cell::new(None);
    let worked = work(&PgTx {
        tx: &tx,
        timed_out,
        collision: &collision,
    });
    if let Some(collided) = collision.take() {
        // whatever `work` made of it, the transaction is aborted on the
        // server and runs again. `work`'s own error, when it returned
        // one, is the error it gives when no try is left
        return match worked {
            Err(e) => TryOutcome::Collided(e),
            Ok(_) => TryOutcome::Collided(E::from(collided)),
        };
    }
    let out = match worked {
        Ok(out) => out,
        Err(e) => return TryOutcome::Finished(Err(e)),
    };
    match answer(tx.commit(), timed_out) {
        Ok(()) => TryOutcome::Finished(Ok(out)),
        Err(e) => database_failed(e),
    }
}

/// How a try ends when the database itself answered `e`: a collision
/// may run again, anything else is final.
fn database_failed<T, E: From<DbError>>(e: DbError) -> TryOutcome<T, E> {
    if is_collision(&e) {
        TryOutcome::Collided(E::from(e))
    } else {
        TryOutcome::Finished(Err(E::from(e)))
    }
}

/// Whether PostgreSQL said the transaction collided with another one and
/// may succeed when tried again.
fn is_collision(e: &DbError) -> bool {
    matches!(e.code.as_deref(), Some("40001" | "40P01"))
}

/// The pause before a transaction that collided runs again, after its
/// try number `tries` (1 for the first): "exponential backoff with full
/// jitter", a random time from 0 up to [`FIRST_PAUSE_MS`] times
/// 2^(tries - 1), at most [`LONGEST_PAUSE_MS`].
///
/// Random, so two transactions that collided do not both wake at the
/// same moment and collide again; growing, so many that collide spread
/// out over a longer time.
fn pause_after_collision(tries: u32) -> Duration {
    let doublings = tries.saturating_sub(1).min(16);
    let longest = FIRST_PAUSE_MS
        .saturating_mul(1 << doublings)
        .min(LONGEST_PAUSE_MS);
    Duration::from_millis(random_below(longest + 1))
}

/// A random number from 0 to `bound - 1` (`bound` must be at least 1),
/// from the system's random source (ring). The small bias of `%` does not
/// matter for a pause. When the random source fails, the middle.
fn random_below(bound: u64) -> u64 {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 8];
    match ring::rand::SystemRandom::new().fill(&mut bytes) {
        Ok(()) => u64::from_le_bytes(bytes) % bound.max(1),
        Err(_) => bound / 2,
    }
}

fn params(values: &[Value]) -> Vec<&(dyn ToSql + Sync)> {
    values.iter().map(|v| v as &(dyn ToSql + Sync)).collect()
}

#[allow(clippy::needless_pass_by_value)] // so it can be written map_err(pg_error)
fn pg_error(e: tokio_postgres::Error) -> DbError {
    let code = e.code().map(|c| c.code().to_owned());
    // the server's own message, when there is one, says more than the
    // client's "db error"
    let message = match e.as_db_error() {
        Some(db) => db.message().to_owned(),
        None => with_causes(&e),
    };
    DbError { message, code }
}

/// An error and the errors that caused it: "error performing TLS
/// handshake: invalid peer certificate: `NotValidForName`".
fn with_causes(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        text.push_str(": ");
        text.push_str(&c.to_string());
        cause = c.source();
    }
    text
}

impl ToSql for Value {
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut tokio_postgres::types::private::BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        match self {
            Self::Null => Ok(IsNull::Yes),
            Self::Int(v) => match *ty {
                Type::INT2 => i16::try_from(*v)?.to_sql(ty, out),
                Type::INT4 => i32::try_from(*v)?.to_sql(ty, out),
                Type::BOOL => (*v != 0).to_sql(ty, out),
                _ => v.to_sql(ty, out),
            },
            Self::Text(v) => v.to_sql(ty, out),
            Self::Bytes(v) => v.to_sql(ty, out),
        }
    }

    fn accepts(ty: &Type) -> bool {
        <i64 as ToSql>::accepts(ty)
            || <i32 as ToSql>::accepts(ty)
            || <i16 as ToSql>::accepts(ty)
            || <bool as ToSql>::accepts(ty)
            || <String as ToSql>::accepts(ty)
            || <Vec<u8> as ToSql>::accepts(ty)
    }

    to_sql_checked!();
}

/// A PostgreSQL row as [`Value`]s, by the type of each column.
///
/// A column of any other type (`TEXT`, `VARCHAR`, `NAME`, ...) is read as
/// text. That is safe: Portitor's schemas use only `BIGINT`, `INTEGER`,
/// `SMALLINT`, `BOOLEAN`, `BYTEA` and text columns, and `try_get` checks
/// the type itself: a column that cannot be read as text (a `NUMERIC` or
/// a `TIMESTAMP`, say) gives an error, never a wrong value.
fn row_from_pg(row: &tokio_postgres::Row) -> Result<Row, DbError> {
    let mut cells = Vec::with_capacity(row.len());
    for (i, column) in row.columns().iter().enumerate() {
        let read =
            |e: tokio_postgres::Error| DbError::new(format!("column {}: {e}", column.name()));
        let cell = match *column.type_() {
            Type::INT8 => row
                .try_get::<_, Option<i64>>(i)
                .map_err(read)?
                .map(Value::Int),
            Type::INT4 => row
                .try_get::<_, Option<i32>>(i)
                .map_err(read)?
                .map(|v| Value::Int(i64::from(v))),
            Type::INT2 => row
                .try_get::<_, Option<i16>>(i)
                .map_err(read)?
                .map(|v| Value::Int(i64::from(v))),
            Type::BOOL => row
                .try_get::<_, Option<bool>>(i)
                .map_err(read)?
                .map(|v| Value::Int(i64::from(v))),
            Type::BYTEA => row
                .try_get::<_, Option<Vec<u8>>>(i)
                .map_err(read)?
                .map(Value::Bytes),
            _ => row
                .try_get::<_, Option<String>>(i)
                .map_err(read)?
                .map(Value::Text),
        };
        cells.push(cell.unwrap_or(Value::Null));
    }
    Ok(Row(cells))
}

/// Starts the thread whose runtime drives the connections' sockets. It
/// ends when the returned sender is dropped.
fn start_database_thread()
-> Result<(tokio::runtime::Handle, tokio::sync::oneshot::Sender<()>), DbError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|e| DbError::new(format!("database thread: {e}")))?;
    let handle = runtime.handle().clone();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("portitor-database".to_owned())
        .spawn(move || {
            // a dropped sender also ends the wait
            let _ = runtime.block_on(stopped);
        })
        .map_err(|e| DbError::new(format!("database thread: {e}")))?;
    Ok((handle, stop))
}

/// Runs `future` to its end on the calling thread, which sleeps while the
/// future waits. The futures given here only wait for messages from the
/// database thread, so no tokio runtime is needed on this thread. The
/// calling thread is often a tokio worker, parked meanwhile (module doc,
/// TD-40).
pub(super) fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut context) {
            return out;
        }
        std::thread::park();
    }
}

/// [`block_on`], but gives up at `deadline`: `None` then.
fn block_on_until<F: Future>(future: F, deadline: Instant) -> Option<F::Output> {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut context) {
            return Some(out);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        std::thread::park_timeout(left);
    }
}

/// Wakes the thread that waits in [`block_on`].
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_pause_after_a_collision_grows_and_stays_under_its_ceiling() {
        // the ceiling doubles from 5 ms and stops at 200 ms
        let ceilings = [
            (1, 5),
            (2, 10),
            (3, 20),
            (4, 40),
            (5, 80),
            (6, 160),
            (7, 200),
        ];
        for (tries, ceiling) in ceilings {
            for _ in 0..200 {
                let pause = pause_after_collision(tries);
                assert!(
                    pause <= Duration::from_millis(ceiling),
                    "{tries}: {pause:?}"
                );
            }
        }
        for _ in 0..200 {
            assert!(pause_after_collision(u32::MAX) <= Duration::from_millis(LONGEST_PAUSE_MS));
        }
    }

    #[test]
    fn the_pause_after_a_collision_is_random() {
        // 200 draws from 0..=200 ms: all equal has odds of about 201^-199
        let pauses: std::collections::BTreeSet<Duration> =
            (0..200).map(|_| pause_after_collision(10)).collect();
        assert!(pauses.len() > 1, "{pauses:?}");
    }

    /// A call the server does not answer ends, and marks its connection
    /// so it is not given back to the pool.
    #[test]
    fn a_call_without_an_answer_times_out() {
        let timed_out = Cell::new(false);
        let never = std::future::pending::<Result<(), tokio_postgres::Error>>();
        let err = answer_within(never, Duration::from_millis(20), &timed_out).unwrap_err();
        assert!(err.message.contains("did not answer"), "{err}");
        assert!(timed_out.get());
    }
}
