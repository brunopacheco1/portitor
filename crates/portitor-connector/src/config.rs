// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The connector's settings ([`Config`]), read from the environment, and
//! their defaults.

use std::ffi::OsString;
use std::path::PathBuf;

use portitor_dsp::policy::CredentialTypes;
use portitor_runtime::database::{self, DatabaseSetting};
use portitor_runtime::settings::{self, RemovedSetting};

use crate::{auth, harvest};

/// Static configuration of one connector.
#[derive(Debug, Clone)]
pub struct Config {
    /// The participant id (a DID).
    pub participant_id: String,
    /// Public base URL, for example `https://connector.example.com`.
    pub public_url: String,
    /// The datasets file (`PORTITOR_DATASETS_FILE`): a JSON array of DSP
    /// 2025-1 `Dataset` objects, or a DSP `Catalog` in JSON-LD that holds
    /// them (ADR 0041), harvested into the catalog at start and
    /// then every [`Config::harvest_interval_seconds`] (ADR 0020). Each
    /// may name the upstream URL of its data in `portitor:source`, which
    /// is never shown. Without a file or a [`Config::datasets_url`] the
    /// catalog is empty, unless [`crate::Ports::harvest`] names another
    /// source.
    pub datasets_file: Option<PathBuf>,
    /// A URL of the same organisation to read the datasets from instead of
    /// the file (`PORTITOR_DATASETS_URL`, with
    /// `PORTITOR_DATASETS_URL_TOKEN_FILE`; ADR 0041). It needs
    /// [`Config::allowed_sources`].
    pub datasets_url: Option<harvest::DatasetsUrl>,
    /// Where the data of the datasets may come from
    /// (`PORTITOR_DATASETS_ALLOWED_SOURCES`, ADR 0041, decision 5): a
    /// dataset with another `portitor:source` is rejected. `None`:
    /// anywhere.
    pub allowed_sources: Option<harvest::AllowedSources>,
    /// Seconds between two harvest runs (`PORTITOR_HARVEST_INTERVAL_SECONDS`,
    /// default one hour, at most [`MAX_SETTING_SECONDS`]); 0 harvests only
    /// at start.
    pub harvest_interval_seconds: u64,
    /// Allow plain `http://` for every outgoing call
    /// (`PORTITOR_ALLOW_HTTP`): callbacks, providers, partners' DIDs and
    /// credential services, status lists, the bundle URL, the
    /// datasets URL and the STS.
    /// Development and the TCK only: partners choose most of these
    /// addresses, so this widens what the connector can be made to call.
    pub allow_http: bool,
    /// Where the connector keeps its state: PostgreSQL
    /// (`PORTITOR_DATABASE_URL`, `PORTITOR_DATABASE_PASSWORD_FILE`) or a
    /// `SQLite` file (`PORTITOR_DB_FILE`, deprecated since 1.3).
    pub database: DatabaseSetting,
    /// How long a data access token stays valid, in seconds
    /// (`PORTITOR_DATA_TOKEN_SECONDS`, default one hour, at most
    /// [`MAX_SETTING_SECONDS`]).
    pub data_token_seconds: u64,
    /// The credential types that policies may use, with their DCP scopes
    /// (`PORTITOR_POLICY_CREDENTIALS`, ADR 0019). A dataset with an offer
    /// that has a constraint on another type is rejected by the harvest.
    pub credential_types: CredentialTypes,
}

/// The `SQLite` file, unless `PORTITOR_DB_FILE` says otherwise or
/// `PORTITOR_DATABASE_URL` names PostgreSQL.
pub const DEFAULT_DB_FILE: &str = "portitor.db";

/// The folder of the connector's image that holds its volume.
const IMAGE_DATA_FOLDER: &str = "/data";

/// Where the bundle cache goes unless `PORTITOR_BUNDLE_CACHE_DIR` says
/// otherwise: `bundle-cache` next to the `SQLite` file. PostgreSQL has no
/// file: then `/data/bundle-cache` when there is a `/data` folder (the
/// image's volume), and `bundle-cache` in the working directory when
/// there is none.
#[must_use]
pub fn default_bundle_cache_dir(database: &DatabaseSetting) -> PathBuf {
    use portitor_bundle::source::{DEFAULT_CACHE_FOLDER, cache_dir_next_to};
    match database {
        DatabaseSetting::SqliteFile(file) => cache_dir_next_to(file),
        DatabaseSetting::Postgres(_) => {
            let data = std::path::Path::new(IMAGE_DATA_FOLDER);
            if data.is_dir() {
                data.join(DEFAULT_CACHE_FOLDER)
            } else {
                PathBuf::from(DEFAULT_CACHE_FOLDER)
            }
        }
    }
}

/// Where the public port listens unless `PORTITOR_BIND` says otherwise.
pub const DEFAULT_BIND: &str = "0.0.0.0:8080";

/// Default lifetime of a data access token: one hour.
pub const DEFAULT_DATA_TOKEN_SECONDS: u64 = 3_600;

/// The largest value of a setting in seconds: one year (365 days).
/// Larger values are refused, as a time that far ahead can overflow the
/// clock types (a schedule `Instant`, a token expiry stored in the
/// database).
pub const MAX_SETTING_SECONDS: u64 = 31_536_000;

/// Reads a setting in whole seconds, from 0 to [`MAX_SETTING_SECONDS`];
/// `default` when the variable is not set or empty.
fn seconds_var(
    var: impl Fn(&str) -> Option<OsString>,
    name: &'static str,
    default: u64,
) -> Result<u64, ConfigError> {
    let Some(value) = settings::text(var, name) else {
        return Ok(default);
    };
    match value.parse::<u64>() {
        Ok(seconds) if seconds <= MAX_SETTING_SECONDS => Ok(seconds),
        _ => Err(ConfigError::Invalid(name, value)),
    }
}

/// The setting with the URL of the datasets.
const DATASETS_URL_SETTING: &str = "PORTITOR_DATASETS_URL";

/// The URL of the datasets and the file of its token, if they are set.
fn datasets_url(
    var: impl Fn(&str) -> Option<OsString>,
    allow_http: bool,
) -> Result<Option<harvest::DatasetsUrl>, ConfigError> {
    const TOKEN_FILE: &str = "PORTITOR_DATASETS_URL_TOKEN_FILE";
    let token_file = settings::text(&var, TOKEN_FILE).map(PathBuf::from);
    let Some(url) = settings::text(&var, DATASETS_URL_SETTING) else {
        if token_file.is_some() {
            return Err(ConfigError::Refused(
                TOKEN_FILE,
                "is set, but PORTITOR_DATASETS_URL is not".to_owned(),
            ));
        }
        return Ok(None);
    };
    match harvest::DatasetsUrl::new(&url, token_file, allow_http) {
        Ok(checked) => Ok(Some(checked)),
        Err(problem) => Err(ConfigError::Refused(DATASETS_URL_SETTING, problem)),
    }
}

/// Why the configuration could not be read.
#[derive(Debug)]
pub enum ConfigError {
    /// A setting that a release removed or renamed is still set
    /// ([`REMOVED_SETTINGS`]).
    Removed(RemovedSetting),
    /// A required setting is not set (or is empty): its name, and what
    /// it must hold.
    Missing(&'static str, &'static str),
    /// A variable has a value that cannot be used.
    Invalid(&'static str, String),
    /// A variable has a value that cannot be used: its name, and what
    /// is wrong with the value.
    Refused(&'static str, String),
    /// `PORTITOR_POLICY_CREDENTIALS` cannot be used; the text says why.
    PolicyCredentials(String),
    /// The database settings cannot be used; the text says why
    /// (`portitor_runtime::database::setting`).
    Database(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Removed(setting) => setting.fmt(f),
            Self::Missing(name, what) => write!(f, "{name}: required ({what})"),
            Self::Invalid(name, value) => write!(f, "{name} has an invalid value {value:?}"),
            Self::Refused(name, problem) => write!(f, "{name}: {problem}"),
            Self::PolicyCredentials(why) | Self::Database(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ConfigError {}

/// The settings the connector no longer has. When one of them is set,
/// the connector refuses to start and names what to set instead.
pub const REMOVED_SETTINGS: &[RemovedSetting] = &[
    RemovedSetting {
        name: "PORTITOR_DATASETS",
        advice: "was removed in 0.2; define datasets in a JSON file and set PORTITOR_DATASETS_FILE",
    },
    settings::ALLOW_HTTP_CALLBACKS,
];

impl Config {
    /// Reads `PORTITOR_PARTICIPANT_ID` and `PORTITOR_PUBLIC_URL` (both
    /// required: there is no default that is right for anyone),
    /// `PORTITOR_ALLOW_HTTP` (`true` to allow), the database
    /// (`PORTITOR_DATABASE_URL` and `PORTITOR_DATABASE_PASSWORD_FILE`, or
    /// `PORTITOR_DB_FILE`, default `portitor.db`; see
    /// `portitor_runtime::database::setting`), `PORTITOR_DATA_TOKEN_SECONDS` (default
    /// 3600), `PORTITOR_POLICY_CREDENTIALS` (see
    /// [`auth::policy_credentials`]), `PORTITOR_HARVEST_INTERVAL_SECONDS`
    /// (default 3600) and, when set, `PORTITOR_DATASETS_FILE` or
    /// `PORTITOR_DATASETS_URL` (with `PORTITOR_DATASETS_URL_TOKEN_FILE`) and
    /// `PORTITOR_DATASETS_ALLOWED_SOURCES` from the environment. As everywhere, spaces around a value are dropped and
    /// an empty value means "not set" (`portitor_runtime::settings`). The datasets file is not read here: the harvest reads
    /// it at start and at each run, and a bad file or dataset does not stop
    /// the connector.
    ///
    /// # Errors
    ///
    /// See [`Config::from_vars`].
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_vars(|k| std::env::var_os(k))
    }

    /// Like [`Config::from_env`], with the variables looked up by `var`.
    ///
    /// # Errors
    ///
    /// `PORTITOR_PARTICIPANT_ID` or `PORTITOR_PUBLIC_URL` is not set or
    /// empty, the id is not a `did:web` DID, the URL is not an `http(s)`
    /// URL (or has a query or fragment), `PORTITOR_ALLOW_HTTP` is neither
    /// `true` nor `false`, a number is not a number, a number of seconds is above
    /// [`MAX_SETTING_SECONDS`] (one year), `PORTITOR_DATA_TOKEN_SECONDS` is
    /// 0, `PORTITOR_POLICY_CREDENTIALS` or
    /// `PORTITOR_DATASETS_ALLOWED_SOURCES` cannot be used, the settings of
    /// the datasets URL cannot be used or go together, the database
    /// settings cannot be used, or one of the [`REMOVED_SETTINGS`] is set.
    pub fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Result<Self, ConfigError> {
        settings::refuse_removed(&var, REMOVED_SETTINGS).map_err(ConfigError::Removed)?;
        // required, as the identity's and the issuer's id and URL are: a
        // connector that started with a made-up id or address would
        // only fail later, in front of a partner
        let Some(participant_id) = settings::text(&var, "PORTITOR_PARTICIPANT_ID") else {
            return Err(ConfigError::Missing(
                "PORTITOR_PARTICIPANT_ID",
                "the participant's DID, for example did:web:connector.example.com",
            ));
        };
        let Some(public_url) = settings::text(&var, "PORTITOR_PUBLIC_URL") else {
            return Err(ConfigError::Missing(
                "PORTITOR_PUBLIC_URL",
                "the connector's public address, for example https://connector.example.com",
            ));
        };
        // checked as the identity component and the issuer check theirs:
        // the id is in every message and token, and the callback
        // addresses are built from the URL
        if let Err(error) = portitor_dcp::did_web_url(&participant_id) {
            return Err(ConfigError::Refused(
                "PORTITOR_PARTICIPANT_ID",
                format!("{participant_id:?} is not a did:web DID: {error}"),
            ));
        }
        if settings::base_path(&public_url).is_none() {
            return Err(ConfigError::Refused(
                "PORTITOR_PUBLIC_URL",
                format!(
                    "{public_url:?} is not an http(s) URL without a query or fragment, such as https://connector.example.com"
                ),
            ));
        }
        let allow_http = settings::switch(&var, "PORTITOR_ALLOW_HTTP")
            .map_err(|problem| ConfigError::Refused("PORTITOR_ALLOW_HTTP", problem))?;
        let data_token_seconds = seconds_var(
            &var,
            "PORTITOR_DATA_TOKEN_SECONDS",
            DEFAULT_DATA_TOKEN_SECONDS,
        )?;
        if data_token_seconds == 0 {
            return Err(ConfigError::Invalid(
                "PORTITOR_DATA_TOKEN_SECONDS",
                "0".to_owned(),
            ));
        }
        // 0 is allowed here: no schedule, a harvest only at start
        let harvest_interval_seconds = seconds_var(
            &var,
            "PORTITOR_HARVEST_INTERVAL_SECONDS",
            harvest::DEFAULT_INTERVAL_SECONDS,
        )?;
        let allowed_sources = settings::list(&var, harvest::ALLOWED_SOURCES_SETTING)
            .and_then(|items| match items {
                Some(items) => harvest::AllowedSources::from_items(&items).map(Some),
                None => Ok(None),
            })
            .map_err(|problem| ConfigError::Refused(harvest::ALLOWED_SOURCES_SETTING, problem))?;
        let datasets_file = settings::text(&var, "PORTITOR_DATASETS_FILE").map(PathBuf::from);
        let datasets_url = datasets_url(&var, allow_http)?;
        if datasets_url.is_some() {
            if datasets_file.is_some() {
                return Err(ConfigError::Refused(
                    DATASETS_URL_SETTING,
                    "set it or PORTITOR_DATASETS_FILE, not both".to_owned(),
                ));
            }
            // whoever can edit the catalogue names the sources
            if allowed_sources.is_none() {
                return Err(ConfigError::Missing(
                    harvest::ALLOWED_SOURCES_SETTING,
                    "with PORTITOR_DATASETS_URL: the hosts and s3:// buckets the data may come from",
                ));
            }
        }
        let credential_types =
            auth::policy_credentials(&var).map_err(ConfigError::PolicyCredentials)?;
        let database = database::setting(&var, DEFAULT_DB_FILE).map_err(ConfigError::Database)?;
        Ok(Self {
            participant_id,
            public_url,
            datasets_file,
            datasets_url,
            allowed_sources,
            harvest_interval_seconds,
            allow_http,
            database,
            data_token_seconds,
            credential_types,
        })
    }
}
