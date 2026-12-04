// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The management port, the same in the three binaries (ADR 0023): its
//! settings ([`ManagementConfig`]) and what it serves
//! ([`management_port`]): always the health checks, without a key, and
//! the component's management API when a key file is set, access tokens
//! are accepted (ADR 0034), or both. The API key is deprecated and goes
//! in 2.0 (ADR 0039): [`API_KEY_DEPRECATED`] is logged at start when it
//! is set.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use tokio::net::TcpListener;

use crate::access::{ManagementAccess, OAuth2Settings, TokenCheck};
use crate::api_key::ApiKey;
use crate::health::{HealthChecks, management_app};
use crate::http::HttpSender;
use crate::serve::bind_management;

/// The warning a component logs once at start when
/// `PORTITOR_MANAGEMENT_API_KEY_FILE` is set (ADR 0039).
pub const API_KEY_DEPRECATED: &str = "the management API key (PORTITOR_MANAGEMENT_API_KEY_FILE) is \
     deprecated and is removed in 2.0; use access tokens of your identity provider instead \
     (PORTITOR_OAUTH2_ISSUER, ADR 0034; DEPLOYING, \"Users and roles\")";

/// Where the management port listens, and the API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagementConfig {
    /// Address to listen on (`PORTITOR_MANAGEMENT_BIND`). The port always
    /// serves the health checks (ADR 0023).
    pub bind: String,
    /// The file that holds the API key
    /// (`PORTITOR_MANAGEMENT_API_KEY_FILE`). Without it and without
    /// `oauth2`, the management API is off and the port serves the health
    /// checks only.
    pub api_key_file: Option<PathBuf>,
    /// The `PORTITOR_OAUTH2_*` settings: access tokens of the
    /// participant's identity provider (ADR 0034). Checked when the port
    /// is opened.
    pub oauth2: OAuth2Settings,
}

impl ManagementConfig {
    /// Health checks only, on `bind`.
    #[must_use]
    pub fn health_only(bind: &str) -> Self {
        Self {
            bind: bind.to_owned(),
            api_key_file: None,
            oauth2: OAuth2Settings::default(),
        }
    }

    /// Reads `PORTITOR_MANAGEMENT_BIND` (default `default_bind`, each
    /// component has its own), `PORTITOR_MANAGEMENT_API_KEY_FILE` and the
    /// `PORTITOR_OAUTH2_*` settings with `var` (the environment, or a map
    /// in tests). Values are trimmed; an empty value counts as not set,
    /// so an empty key file setting leaves the key off. Never fails: the
    /// `health` subcommand reads only this; [`management_port`] checks the
    /// OAuth 2.0 settings.
    pub fn from_vars(default_bind: &str, var: impl Fn(&str) -> Option<OsString>) -> Self {
        let text = |name: &str| crate::settings::text(&var, name);
        Self {
            bind: text("PORTITOR_MANAGEMENT_BIND").unwrap_or_else(|| default_bind.to_owned()),
            api_key_file: text("PORTITOR_MANAGEMENT_API_KEY_FILE").map(PathBuf::from),
            oauth2: OAuth2Settings::from_vars(&var),
        }
    }

    /// Like [`ManagementConfig::from_vars`], from the environment.
    #[must_use]
    pub fn from_env(default_bind: &str) -> Self {
        Self::from_vars(default_bind, |name| std::env::var_os(name))
    }
}

/// Binds the management port of `config` and returns it with what it
/// serves: the health `checks`, and the management API that `api` makes
/// from the ways in ([`ManagementAccess`]: the key, access tokens, or
/// both) when at least one is set. Logs when the API is off, and warns
/// that the key is deprecated when it is set ([`API_KEY_DEPRECATED`]). The
/// identity provider's keys are read over `https://` (`http://` with
/// `allow_http`, `PORTITOR_ALLOW_HTTP`).
///
/// # Errors
/// The key file cannot be read or holds no valid key (the text starts
/// with `PORTITOR_MANAGEMENT_API_KEY_FILE`), the `PORTITOR_OAUTH2_*`
/// settings do not fit together, or the address is invalid or taken.
pub async fn management_port(
    config: &ManagementConfig,
    checks: Arc<HealthChecks>,
    allow_http: bool,
    api: impl FnOnce(ManagementAccess) -> Router,
) -> Result<(TcpListener, Router), Box<dyn std::error::Error>> {
    let key = match &config.api_key_file {
        Some(key_file) => Some(
            ApiKey::read(key_file).map_err(|e| format!("PORTITOR_MANAGEMENT_API_KEY_FILE: {e}"))?,
        ),
        None => None,
    };
    if key.is_some() {
        tracing::warn!("{API_KEY_DEPRECATED}");
    }
    let tokens = match config.oauth2.check(allow_http)? {
        Some(oauth2) => {
            tracing::info!(
                issuer = %oauth2.issuer,
                audience = %oauth2.audience,
                "management API accepts access tokens (PORTITOR_OAUTH2_ISSUER)"
            );
            // the identity provider is the operator's choice: the block on
            // internal addresses does not apply
            let sender = HttpSender::for_operator_urls(allow_http)?;
            Some(TokenCheck::new(oauth2, Arc::new(sender)))
        }
        None => None,
    };
    let api = if key.is_none() && tokens.is_none() {
        tracing::info!(
            "management API off (neither PORTITOR_MANAGEMENT_API_KEY_FILE nor PORTITOR_OAUTH2_ISSUER set); the management port serves the health checks only"
        );
        None
    } else {
        Some(api(ManagementAccess { key, tokens }))
    };
    let listener = bind_management(&config.bind).await?;
    Ok((listener, management_app(checks, api)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(pairs: &'static [(&'static str, &'static str)]) -> ManagementConfig {
        ManagementConfig::from_vars("127.0.0.1:9", crate::testing::vars(pairs))
    }

    #[test]
    fn values_are_trimmed_and_empty_ones_unset() {
        assert_eq!(read(&[]), ManagementConfig::health_only("127.0.0.1:9"));
        // empty: the management API stays off, the default bind is used
        assert_eq!(
            read(&[
                ("PORTITOR_MANAGEMENT_API_KEY_FILE", "  "),
                ("PORTITOR_MANAGEMENT_BIND", "")
            ]),
            ManagementConfig::health_only("127.0.0.1:9")
        );
        assert_eq!(
            read(&[
                ("PORTITOR_MANAGEMENT_API_KEY_FILE", " /run/key "),
                ("PORTITOR_MANAGEMENT_BIND", " 0.0.0.0:9000 ")
            ]),
            ManagementConfig {
                bind: "0.0.0.0:9000".to_owned(),
                api_key_file: Some(PathBuf::from("/run/key")),
                oauth2: OAuth2Settings::default(),
            }
        );
    }

    #[test]
    fn the_deprecation_warning_names_the_replacement_and_the_release() {
        assert!(API_KEY_DEPRECATED.contains("PORTITOR_MANAGEMENT_API_KEY_FILE"));
        assert!(API_KEY_DEPRECATED.contains("removed in 2.0"));
        assert!(API_KEY_DEPRECATED.contains("PORTITOR_OAUTH2_ISSUER"));
    }

    /// Log lines written by a test's subscriber, kept in memory.
    #[derive(Clone, Default)]
    struct CapturedLog(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for CapturedLog {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_key_file_serves_the_api_and_warns_that_the_key_is_deprecated() {
        let dir = crate::testing::TempDir::new("management-key");
        let key_file = dir.write("key", &"k".repeat(crate::api_key::MIN_KEY_LEN));
        let config = ManagementConfig {
            bind: "127.0.0.1:0".to_owned(),
            api_key_file: Some(key_file),
            oauth2: OAuth2Settings::default(),
        };
        let log = CapturedLog::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        // the subscriber applies to this thread until the guard is dropped;
        // a #[tokio::test] runs on one thread
        let _guard = tracing::subscriber::set_default(subscriber);

        let mut api_made_with_key = false;
        let checks = Arc::new(HealthChecks::new());
        let (_listener, _app) = management_port(&config, checks, false, |access| {
            api_made_with_key = access.key.is_some();
            Router::new()
        })
        .await
        .unwrap();

        assert!(api_made_with_key);
        let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        assert!(text.contains("WARN"), "{text}");
        assert!(text.contains(API_KEY_DEPRECATED), "{text}");
    }

    #[tokio::test]
    async fn a_bad_key_file_names_the_setting() {
        let config = ManagementConfig {
            bind: "127.0.0.1:0".to_owned(),
            api_key_file: Some(PathBuf::from("/nonexistent/portitor-test-key")),
            oauth2: OAuth2Settings::default(),
        };
        let checks = Arc::new(HealthChecks::new());
        let error = management_port(&config, checks, false, |_| Router::new())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("PORTITOR_MANAGEMENT_API_KEY_FILE: "),
            "{error}"
        );
    }
}
