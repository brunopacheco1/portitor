// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The PostgreSQL settings ([`Settings`]): what
//! `PORTITOR_DATABASE_URL` and `PORTITOR_DATABASE_PASSWORD_FILE` say,
//! read as libpq reads a connection URI, with Portitor's timeouts and
//! TLS rules.

use std::sync::Arc;
use std::time::Duration;

use tokio_postgres::Config;

#[cfg(any(test, feature = "test-support"))]
use super::Pool;

/// How long connecting may take, unless the URL says otherwise
/// (`connect_timeout`, in seconds, as libpq reads it).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long one statement may run on the server, unless the URL's
/// `options` set `statement_timeout`: as long as a lease
/// ([`crate::leases::LEASE_SECONDS`]), since a call that takes longer has
/// lost its lease anyway.
const STATEMENT_TIMEOUT: &str = "30s";

/// How long sent data may stay unacknowledged before the connection is
/// closed, unless the URL says otherwise (`tcp_user_timeout`, in
/// milliseconds, as libpq reads it): a lease's length.
const TCP_USER_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a connection stays idle before TCP checks that the server is
/// still there, and how often it checks then, unless the URL says
/// otherwise (`keepalives_idle`, `keepalives_interval`, in seconds, as
/// libpq reads them). With [`TCP_USER_TIMEOUT`], a pooled connection to
/// a server that went away is closed within about 30 seconds, instead of
/// the system's two hours.
const KEEPALIVES_IDLE: Duration = Duration::from_secs(15);
const KEEPALIVES_INTERVAL: Duration = Duration::from_secs(5);

/// What `PORTITOR_DATABASE_URL` and `PORTITOR_DATABASE_PASSWORD_FILE` say.
#[derive(Clone)]
pub struct Settings {
    pub(super) config: Config,
    pub(super) tls: Option<Arc<rustls::ClientConfig>>,
    /// The URL without its password, for logs and errors.
    pub(super) shown: String,
    /// A test database, dropped once the last copy of these settings is
    /// gone ([`Settings::dropping_the_database`]).
    #[cfg(any(test, feature = "test-support"))]
    test_database: Option<Arc<TestDatabase>>,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("url", &self.shown)
            .finish_non_exhaustive()
    }
}

/// Equal when they connect the same way: the same connection settings,
/// URL, and TLS on or off.
impl PartialEq for Settings {
    fn eq(&self, other: &Self) -> bool {
        self.config == other.config
            && self.shown == other.shown
            && self.tls.is_some() == other.tls.is_some()
    }
}

impl Eq for Settings {}

impl Settings {
    /// Reads a PostgreSQL connection URI
    /// (`postgresql://user@host:5432/database?sslmode=verify-full`, the
    /// form libpq reads) and the password from its file.
    ///
    /// TLS: `sslmode` may be `verify-full` (the default when it is
    /// missing), `verify-ca` or `require`, which all mean the same here:
    /// TLS, with the server's certificate and host name checked. The
    /// certificate must chain to a CA of `sslrootcert`, as in libpq: a PEM
    /// file, whose CAs are then the only ones trusted, or `system`, the
    /// system's CA certificates. Without `sslrootcert` the system's CA
    /// certificates are used (libpq would read `~/.postgresql/root.crt`;
    /// a container has none). `disable` turns TLS off. `prefer` and
    /// `allow` are refused: they fall back to an unencrypted connection
    /// without saying so.
    ///
    /// Timeouts, each as libpq reads it from the URL, with Portitor's
    /// default when the URL does not set it: `connect_timeout` (seconds,
    /// default 10), `tcp_user_timeout` (milliseconds, default 30000),
    /// `keepalives_idle` and `keepalives_interval` (seconds, defaults 15
    /// and 5), and `statement_timeout` in `options`
    /// (`options=-c%20statement_timeout%3D60s`, default 30 s).
    ///
    /// # Errors
    /// The URL is not a `postgresql://` URI, holds a password (it goes in
    /// `PORTITOR_DATABASE_PASSWORD_FILE`), has an `sslmode` named above as
    /// refused, names no user, host or database, or `sslrootcert` cannot
    /// be read.
    pub fn from_url(url: &str, password: Option<String>) -> Result<Self, String> {
        let (base, own) = split_own_options(url)?;
        let mut config: Config = base
            .parse()
            .map_err(|e| format!("PORTITOR_DATABASE_URL: {e}"))?;
        if config.get_password().is_some() {
            return Err("PORTITOR_DATABASE_URL holds a password; put it in \
                 PORTITOR_DATABASE_PASSWORD_FILE"
                .to_owned());
        }
        if config.get_user().is_none() || config.get_dbname().is_none() {
            return Err("PORTITOR_DATABASE_URL must name a user and a database".to_owned());
        }
        if config.get_hosts().is_empty() {
            return Err("PORTITOR_DATABASE_URL must name a host".to_owned());
        }
        if let Some(password) = password {
            config.password(password);
        }
        config.application_name("portitor");
        set_timeouts(&mut config, &base, own.tcp_user_timeout);
        let tls = if own.disable {
            config.ssl_mode(tokio_postgres::config::SslMode::Disable);
            None
        } else {
            config.ssl_mode(tokio_postgres::config::SslMode::Require);
            Some(crate::database::postgres_tls::client_config(
                own.ca_file.as_deref(),
            )?)
        };
        Ok(Self {
            config,
            tls,
            shown: base_without_query(url),
            #[cfg(any(test, feature = "test-support"))]
            test_database: None,
        })
    }

    /// The URL without its query, for logs.
    #[must_use]
    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// The password, for the settings tests of the binaries (it is not in
    /// the `Debug` text, so they cannot see otherwise that a new password
    /// file was read).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn password(&self) -> Option<&[u8]> {
        self.config.get_password()
    }

    /// These settings, which drop the test database `name` from the
    /// server of `admin` once the last copy of them (and every pool
    /// opened with them) is gone, so test runs leave no databases behind.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn dropping_the_database(mut self, admin: &Self, name: &str) -> Self {
        self.test_database = Some(Arc::new(TestDatabase {
            admin: admin.clone(),
            name: name.to_owned(),
        }));
        self
    }
}

/// A test database, dropped with the last settings that name it.
#[cfg(any(test, feature = "test-support"))]
struct TestDatabase {
    admin: Settings,
    name: String,
}

#[cfg(any(test, feature = "test-support"))]
impl Drop for TestDatabase {
    fn drop(&mut self) {
        // FORCE (PostgreSQL 13 and later): also when a connection of a
        // test is still open
        let sql = format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.name);
        let dropped = Pool::start(&self.admin).and_then(|pool| pool.execute(&sql, &[]));
        if let Err(e) = dropped {
            eprintln!("cannot drop the test database {}: {e}", self.name);
        }
    }
}

/// Sets each timeout the URL `base` does not set to Portitor's default.
/// `tcp_user_timeout` is what the URL said, read here in milliseconds as
/// libpq does (`tokio-postgres` would read seconds).
fn set_timeouts(config: &mut Config, base: &str, tcp_user_timeout: Option<Duration>) {
    if !has_parameter(base, "connect_timeout") {
        config.connect_timeout(CONNECT_TIMEOUT);
    }
    // 0 means "the system's default", as in libpq
    match tcp_user_timeout {
        None => {
            config.tcp_user_timeout(TCP_USER_TIMEOUT);
        }
        Some(t) if t.is_zero() => {}
        Some(t) => {
            config.tcp_user_timeout(t);
        }
    }
    if !has_parameter(base, "keepalives_idle") {
        config.keepalives_idle(KEEPALIVES_IDLE);
    }
    if !has_parameter(base, "keepalives_interval") {
        config.keepalives_interval(KEEPALIVES_INTERVAL);
    }
    let options = config.get_options().unwrap_or("").to_owned();
    if !options.contains("statement_timeout") {
        let ours = format!("-c statement_timeout={STATEMENT_TIMEOUT}");
        config.options(format!("{options} {ours}").trim());
    }
}

/// Whether the query of `url` has the parameter `name`.
fn has_parameter(url: &str, name: &str) -> bool {
    let query = url.split_once('?').map_or("", |(_, q)| q);
    query
        .split('&')
        .any(|pair| pair.split_once('=').map_or(pair, |(key, _)| key) == name)
}

/// The URL options this module reads itself: `tokio-postgres` knows only
/// the `sslmode`s `disable`, `prefer` and `require`, no `sslrootcert`,
/// and reads `tcp_user_timeout` in seconds where libpq reads
/// milliseconds.
struct OwnOptions {
    disable: bool,
    /// A PEM file, or `system`.
    ca_file: Option<String>,
    tcp_user_timeout: Option<Duration>,
}

/// The URL without `sslmode`, `sslrootcert` and `tcp_user_timeout`, and
/// what they said.
fn split_own_options(url: &str) -> Result<(String, OwnOptions), String> {
    if !(url.starts_with("postgresql://") || url.starts_with("postgres://")) {
        return Err("PORTITOR_DATABASE_URL must start with postgresql://".to_owned());
    }
    let mut options = OwnOptions {
        disable: false,
        ca_file: None,
        tcp_user_timeout: None,
    };
    let Some((base, query)) = url.split_once('?') else {
        return Ok((url.to_owned(), options));
    };
    let mut kept = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key {
            "sslmode" => match value {
                "verify-full" | "verify-ca" | "require" => {}
                "disable" => options.disable = true,
                other => {
                    return Err(format!(
                        "PORTITOR_DATABASE_URL: sslmode={other} is refused; use verify-full \
                         (or disable, only on a private network)"
                    ));
                }
            },
            "sslrootcert" => options.ca_file = Some(percent_decoded(value)?),
            "tcp_user_timeout" => {
                let millis: u64 = value.parse().map_err(|_| {
                    format!("PORTITOR_DATABASE_URL: tcp_user_timeout={value} is not milliseconds")
                })?;
                options.tcp_user_timeout = Some(Duration::from_millis(millis));
            }
            _ => kept.push(pair),
        }
    }
    let base = if kept.is_empty() {
        base.to_owned()
    } else {
        format!("{base}?{}", kept.join("&"))
    };
    Ok((base, options))
}

fn percent_decoded(value: &str) -> Result<String, String> {
    percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|e| format!("PORTITOR_DATABASE_URL: {e}"))
}

fn base_without_query(url: &str) -> String {
    url.split_once('?').map_or(url, |(base, _)| base).to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(url: &str) -> Result<Settings, String> {
        Settings::from_url(url, None)
    }

    /// A URL with `sslrootcert` naming a file with a test CA; the file
    /// lives as long as the returned directory.
    fn with_root_cert(url: &str) -> (crate::testing::TempDir, String) {
        let dir = crate::testing::TempDir::new("postgres-settings");
        let path = dir.path().join("ca.pem");
        std::fs::write(&path, crate::database::postgres_tls::TEST_CA).unwrap();
        let url = format!("{url}&sslrootcert={}", path.display());
        (dir, url)
    }

    #[test]
    fn a_password_in_the_url_is_refused() {
        let err = read("postgresql://u:secret@h/db?sslmode=disable").unwrap_err();
        assert!(err.contains("holds a password"), "{err}");
        let err = read("postgresql://u@h/db?sslmode=disable&password=secret").unwrap_err();
        assert!(err.contains("holds a password"), "{err}");
    }

    #[test]
    fn user_host_and_database_are_required() {
        let err = read("postgresql://h/db?sslmode=disable").unwrap_err();
        assert!(err.contains("user and a database"), "{err}");
        let err = read("postgresql://u@h?sslmode=disable").unwrap_err();
        assert!(err.contains("user and a database"), "{err}");
        let err = read("mysql://u@h/db").unwrap_err();
        assert!(err.contains("postgresql://"), "{err}");
    }

    /// `prefer` and `allow` fall back to plain text without saying so.
    #[test]
    fn sslmodes_that_fall_back_to_plain_text_are_refused() {
        for mode in ["prefer", "allow"] {
            let err = read(&format!("postgresql://u@h/db?sslmode={mode}")).unwrap_err();
            assert!(err.contains(&format!("sslmode={mode} is refused")), "{err}");
        }
    }

    /// No `sslmode` means `verify-full`; `require` and `verify-ca` check
    /// as much as `verify-full`; `disable` turns TLS off.
    #[test]
    fn tls_is_on_and_checked_unless_disabled() {
        let (_dir, url) = with_root_cert("postgresql://u@h/db?application_name=x");
        let missing = read(&url).unwrap();
        assert!(missing.tls.is_some());
        for mode in ["verify-full", "verify-ca", "require"] {
            let given = read(&format!("{url}&sslmode={mode}")).unwrap();
            assert_eq!(given, missing, "{mode}");
        }
        let disabled = read("postgresql://u@h/db?sslmode=disable").unwrap();
        assert!(disabled.tls.is_none());
        assert_eq!(
            disabled.config.get_ssl_mode(),
            tokio_postgres::config::SslMode::Disable
        );
    }

    #[test]
    fn sslrootcert_is_a_readable_file_or_system() {
        let (_dir, url) = with_root_cert("postgresql://u@h/db?sslmode=verify-full");
        assert!(read(&url).unwrap().tls.is_some());
        let err = read("postgresql://u@h/db?sslrootcert=/nowhere/ca.pem").unwrap_err();
        assert!(err.contains("sslrootcert /nowhere/ca.pem"), "{err}");
        // the system's CAs, by name, as without sslrootcert
        let system = read("postgresql://u@h/db?sslrootcert=system").unwrap();
        assert!(system.tls.is_some());
        // the query is not shown in logs
        assert_eq!(system.shown(), "postgresql://u@h/db");
    }

    #[test]
    fn timeouts_have_defaults() {
        let settings = read("postgresql://u@h/db?sslmode=disable").unwrap();
        let config = &settings.config;
        assert_eq!(config.get_connect_timeout(), Some(&CONNECT_TIMEOUT));
        assert_eq!(config.get_tcp_user_timeout(), Some(&TCP_USER_TIMEOUT));
        assert!(config.get_keepalives());
        assert_eq!(config.get_keepalives_idle(), KEEPALIVES_IDLE);
        assert_eq!(config.get_keepalives_interval(), Some(KEEPALIVES_INTERVAL));
        assert_eq!(config.get_options(), Some("-c statement_timeout=30s"));
    }

    /// As libpq reads them: seconds, but milliseconds for
    /// `tcp_user_timeout`; `connect_timeout=0` waits without limit.
    #[test]
    fn timeouts_in_the_url_are_kept() {
        let settings = read(
            "postgresql://u@h/db?sslmode=disable&connect_timeout=0&tcp_user_timeout=2500\
             &keepalives_idle=60&keepalives_interval=7\
             &options=-c%20statement_timeout%3D5s",
        )
        .unwrap();
        let config = &settings.config;
        assert_eq!(config.get_connect_timeout(), None);
        assert_eq!(
            config.get_tcp_user_timeout(),
            Some(&Duration::from_millis(2500))
        );
        assert_eq!(config.get_keepalives_idle(), Duration::from_secs(60));
        assert_eq!(
            config.get_keepalives_interval(),
            Some(Duration::from_secs(7))
        );
        assert_eq!(config.get_options(), Some("-c statement_timeout=5s"));
        // other options are kept, and the statement timeout added
        let settings =
            read("postgresql://u@h/db?sslmode=disable&options=-c%20work_mem%3D8MB").unwrap();
        assert_eq!(
            settings.config.get_options(),
            Some("-c work_mem=8MB -c statement_timeout=30s")
        );
        let err = read("postgresql://u@h/db?sslmode=disable&tcp_user_timeout=soon").unwrap_err();
        assert!(err.contains("tcp_user_timeout=soon"), "{err}");
    }
}
