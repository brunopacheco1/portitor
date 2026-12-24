// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The identity component's settings, read from environment variables
//! (`docs/DEPLOYING.md`, "Step 2: identity", "Identity settings").

use std::ffi::OsString;
use std::path::PathBuf;

use portitor_dcp::trust::IssuerTypes;
use portitor_runtime::database;
pub use portitor_runtime::database::DatabaseSetting;

use portitor_runtime::settings::{
    self, ALLOW_HTTP_CALLBACKS, RemovedSetting, comma_list, refuse_removed,
};
use portitor_runtime::signer;
pub use portitor_runtime::signer::KeySource;

/// The setting of the participant's key file.
pub const KEY_FILE_SETTING: &str = "PORTITOR_IDENTITY_KEY_FILE";

/// The setting of the retired key files.
pub const RETIRED_KEY_FILES_SETTING: &str = "PORTITOR_IDENTITY_RETIRED_KEY_FILES";

/// The default scope aliases that mean "credentials of this type", on top
/// of DCP's own `org.eclipse.dspace.dcp.vc.type`: EDC's (`portitor_dcp::scope`).
pub const DEFAULT_TYPE_ALIASES: &str = "org.eclipse.edc.vc.type";

/// Where the public server listens unless `PORTITOR_BIND` says otherwise.
pub const DEFAULT_BIND: &str = "0.0.0.0:8090";

/// Where the management API listens unless `PORTITOR_MANAGEMENT_BIND`
/// says otherwise: on this machine only.
pub const DEFAULT_MANAGEMENT_BIND: &str = "127.0.0.1:8091";

/// The `SQLite` file unless `PORTITOR_DB_FILE` (or
/// `PORTITOR_DATABASE_URL`) says otherwise.
pub const DEFAULT_DB_FILE: &str = "/data/portitor-identity.db";

/// How often the status lists of held credentials are read unless
/// `PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS` says otherwise: every
/// minute, as the credential watchdog of Eclipse EDC `IdentityHub`
/// (`edc.iam.credential.status.check.period`).
pub const DEFAULT_STATUS_CHECK_SECONDS: u64 = 60;

/// The longest `PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS`: one day.
pub const MAX_STATUS_CHECK_SECONDS: u64 = 86_400;

/// The settings the identity no longer has. When one of them is set, the
/// identity refuses to start and names what to set instead.
pub const REMOVED_SETTINGS: &[RemovedSetting] = &[
    ALLOW_HTTP_CALLBACKS,
    // the value is the path of a file, and the name now says so
    RemovedSetting {
        name: "PORTITOR_IDENTITY_CERTIFICATE_CHAIN",
        advice: "was renamed in 0.13; set PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE instead",
    },
];

/// Everything the identity component needs to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The participant's `did:web` DID (`PORTITOR_PARTICIPANT_ID`).
    pub participant_id: String,
    /// Where the participant's P-256 key is: a PEM file
    /// (`PORTITOR_IDENTITY_KEY_FILE`, the default), or a transit key of
    /// `OpenBao` (`PORTITOR_OPENBAO_URL` and the other
    /// `PORTITOR_OPENBAO_*` settings, ADR 0033). Never both.
    pub key: KeySource,
    /// Public keys that signed before a key change, one PEM file each,
    /// listed in the DID document but never used to sign
    /// (`PORTITOR_IDENTITY_RETIRED_KEY_FILES`, comma-separated; TD-05).
    /// With `OpenBao`, keys of PEM files used before the move to it.
    pub retired_key_files: Vec<PathBuf>,
    /// Where the public server listens (`PORTITOR_BIND`).
    pub bind: String,
    /// Where the Secure Token Service listens, apart from the public
    /// routes (`PORTITOR_STS_BIND`, since 1.6; R-42). `None`: the STS is a
    /// route of the public server, as before 1.6.
    pub sts_bind: Option<String>,
    /// The credential service's public base URL
    /// (`PORTITOR_CREDENTIAL_SERVICE_URL`).
    pub credential_service_url: String,
    /// The database: PostgreSQL (`PORTITOR_DATABASE_URL` and
    /// `PORTITOR_DATABASE_PASSWORD_FILE`), or the `SQLite` file
    /// (`PORTITOR_DB_FILE`, [`DEFAULT_DB_FILE`] when not set).
    pub database: DatabaseSetting,
    /// The management port: always the health checks, and the management
    /// API when `PORTITOR_MANAGEMENT_API_KEY_FILE` is set.
    pub management: ManagementConfig,
    /// The STS client id (`PORTITOR_STS_CLIENT_ID`).
    pub sts_client_id: String,
    /// The STS client secret (`PORTITOR_STS_CLIENT_SECRET_FILE`).
    pub sts_client_secret_file: PathBuf,
    /// Issuer DIDs whose credentials the Storage API accepts
    /// (`PORTITOR_TRUSTED_ISSUERS`).
    pub trusted_issuers: Vec<String>,
    /// The credential types some trusted issuers are limited to
    /// (`PORTITOR_TRUSTED_ISSUER_TYPES`, since 1.4; R-48). An issuer not
    /// named keeps every type.
    pub issuer_types: IssuerTypes,
    /// How often the held credentials' status lists are read, in seconds
    /// (`PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS`, since 1.4, default
    /// [`DEFAULT_STATUS_CHECK_SECONDS`]; 0: never; TD-20).
    pub credential_status_check_seconds: u64,
    /// Extra scope aliases for "credentials of this type"
    /// (`PORTITOR_SCOPE_TYPE_ALIASES`).
    pub scope_type_aliases: Vec<String>,
    /// Plain-HTTP DIDs and URLs allowed (`PORTITOR_ALLOW_HTTP`,
    /// tests only).
    pub allow_http: bool,
    /// The X.509 chain of the identity key, PEM, the key's certificate
    /// first (`PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE`, ADR 0021).
    pub certificate_chain_file: Option<PathBuf>,
    /// Gaia-X onboarding, if `PORTITOR_GAIAX_COMPLIANCE_URL` is set.
    pub gaiax: Option<GaiaxConfig>,
}

/// Gaia-X onboarding settings (ADR 0021).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GaiaxConfig {
    /// The base URL of a Gaia-X compliance service, without a trailing
    /// slash (`PORTITOR_GAIAX_COMPLIANCE_URL`), for example
    /// `https://compliance.lab.gaia-x.eu/v2`.
    pub compliance_url: String,
    /// The `did:web` DID of that service (`PORTITOR_GAIAX_COMPLIANCE_DID`),
    /// for example `did:web:compliance.lab.gaia-x.eu:v2`. An answer signed
    /// by any other DID is refused, so a wrong or hijacked URL cannot hand
    /// the identity a credential from an issuer verifiers do not trust.
    pub compliance_did: String,
    /// The participant file (`PORTITOR_GAIAX_PARTICIPANT_FILE`).
    pub participant_file: PathBuf,
}

/// Where the management port listens, and the API key: the settings
/// shared by the three components, read with
/// `ManagementConfig::from_env(DEFAULT_MANAGEMENT_BIND)`.
pub use portitor_runtime::management::ManagementConfig;

/// A setting is missing or wrong.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{name}: {problem}")]
pub struct ConfigError {
    /// The environment variable.
    pub name: &'static str,
    /// What is wrong with it.
    pub problem: String,
}

impl Config {
    /// Reads the settings from the environment.
    ///
    /// # Errors
    /// A required setting is missing or a setting is invalid.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_vars(|name| std::env::var_os(name))
    }

    /// Reads the settings with `var` (the environment, or a map in tests).
    ///
    /// # Errors
    /// A required setting is missing or a setting is invalid.
    pub fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Result<Self, ConfigError> {
        // trimmed, and `None` for an empty value: empty means "not set"
        // (the rule of every setting, `portitor_runtime::settings`)
        let text = |name: &str| settings::text(&var, name);
        let required = |name: &'static str| text(name).ok_or_else(|| invalid(name, "required"));
        refuse_removed(&var, REMOVED_SETTINGS).map_err(removed)?;
        let participant_id = required("PORTITOR_PARTICIPANT_ID")?;
        portitor_dcp::did_web_url(&participant_id)
            .map_err(|e| invalid("PORTITOR_PARTICIPANT_ID", &e.to_string()))?;
        let credential_service_url = required("PORTITOR_CREDENTIAL_SERVICE_URL")?;
        if base_path(&credential_service_url).is_none() {
            return Err(invalid(
                "PORTITOR_CREDENTIAL_SERVICE_URL",
                "not an http(s) URL",
            ));
        }
        // a list that is set must name something (`settings::list`)
        let list = |name: &'static str| settings::list(&var, name).map_err(|e| invalid(name, &e));
        let switch =
            |name: &'static str| settings::switch(&var, name).map_err(|e| invalid(name, &e));
        let Some(trusted_issuers) = list("PORTITOR_TRUSTED_ISSUERS")? else {
            return Err(invalid("PORTITOR_TRUSTED_ISSUERS", "required"));
        };
        for issuer in &trusted_issuers {
            portitor_dcp::did_web_url(issuer)
                .map_err(|e| invalid("PORTITOR_TRUSTED_ISSUERS", &format!("{issuer}: {e}")))?;
        }
        let issuer_types = IssuerTypes::parse(
            &list("PORTITOR_TRUSTED_ISSUER_TYPES")?.unwrap_or_default(),
            &trusted_issuers,
        )
        .map_err(|e| invalid("PORTITOR_TRUSTED_ISSUER_TYPES", &e))?;
        let credential_status_check_seconds = settings::bounded_number(
            "PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS",
            text("PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS").as_deref(),
            0..=MAX_STATUS_CHECK_SECONDS,
            DEFAULT_STATUS_CHECK_SECONDS,
        )
        .map_err(|e| invalid("PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS", &e))?;
        let management = ManagementConfig::from_vars(DEFAULT_MANAGEMENT_BIND, &var);
        let allow_http = switch("PORTITOR_ALLOW_HTTP")?;
        let key =
            signer::key_source(&var, KEY_FILE_SETTING, allow_http).map_err(|e| ConfigError {
                name: e.name,
                problem: e.problem,
            })?;
        let retired_key_files = paths(list(RETIRED_KEY_FILES_SETTING)?.unwrap_or_default());
        // the one STS client is the participant's own connector, so it is
        // named by the participant's DID unless set
        let sts_client_id =
            text("PORTITOR_STS_CLIENT_ID").unwrap_or_else(|| participant_id.clone());
        let sts_client_secret_file = PathBuf::from(required("PORTITOR_STS_CLIENT_SECRET_FILE")?);
        let scope_type_aliases = list("PORTITOR_SCOPE_TYPE_ALIASES")?
            .unwrap_or_else(|| comma_list(DEFAULT_TYPE_ALIASES));
        let certificate_chain_file =
            text("PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE").map(PathBuf::from);
        let gaiax = gaiax_config(&text, certificate_chain_file.is_some(), allow_http)?;
        let database = database::setting(&var, DEFAULT_DB_FILE)
            .map_err(|e| invalid("PORTITOR_DATABASE_URL", &e))?;
        Ok(Self {
            participant_id,
            key,
            retired_key_files,
            bind: text("PORTITOR_BIND").unwrap_or_else(|| DEFAULT_BIND.to_owned()),
            sts_bind: text("PORTITOR_STS_BIND"),
            credential_service_url,
            database,
            management,
            sts_client_id,
            sts_client_secret_file,
            trusted_issuers,
            issuer_types,
            credential_status_check_seconds,
            scope_type_aliases,
            allow_http,
            certificate_chain_file,
            gaiax,
        })
    }
}

/// The Gaia-X settings: none unless `PORTITOR_GAIAX_COMPLIANCE_URL` is
/// set; then the participant file and the certificate chain are required
/// (ADR 0021, "Onboarding"), and the URL must be one the shared HTTP
/// client may call (`https://`, or `http://` with
/// `PORTITOR_ALLOW_HTTP`).
fn gaiax_config(
    text: &impl Fn(&str) -> Option<String>,
    has_chain: bool,
    allow_http: bool,
) -> Result<Option<GaiaxConfig>, ConfigError> {
    let Some(url) = text("PORTITOR_GAIAX_COMPLIANCE_URL") else {
        return Ok(None);
    };
    if !portitor_runtime::http::outbound_url_allowed(&url, allow_http) {
        return Err(invalid(
            "PORTITOR_GAIAX_COMPLIANCE_URL",
            "not an https:// URL",
        ));
    }
    let compliance_did = text("PORTITOR_GAIAX_COMPLIANCE_DID").ok_or_else(|| {
        invalid(
            "PORTITOR_GAIAX_COMPLIANCE_DID",
            "required with PORTITOR_GAIAX_COMPLIANCE_URL",
        )
    })?;
    // resolved like any did:web DID, with a path as the Gaia-X Lab's
    if portitor_dcp::did_web_url(&compliance_did).is_err() {
        return Err(invalid(
            "PORTITOR_GAIAX_COMPLIANCE_DID",
            "not a did:web DID",
        ));
    }
    let participant_file = text("PORTITOR_GAIAX_PARTICIPANT_FILE").ok_or_else(|| {
        invalid(
            "PORTITOR_GAIAX_PARTICIPANT_FILE",
            "required with PORTITOR_GAIAX_COMPLIANCE_URL",
        )
    })?;
    if !has_chain {
        return Err(invalid(
            "PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE",
            "required with PORTITOR_GAIAX_COMPLIANCE_URL",
        ));
    }
    Ok(Some(GaiaxConfig {
        compliance_url: url.trim_end_matches('/').to_owned(),
        compliance_did,
        participant_file: PathBuf::from(participant_file),
    }))
}

/// The error for a removed setting that is still set: its old name, and
/// what to set instead.
fn removed(setting: RemovedSetting) -> ConfigError {
    invalid(setting.name, setting.advice)
}

/// The file paths of a list setting.
fn paths(items: Vec<String>) -> Vec<PathBuf> {
    items.into_iter().map(PathBuf::from).collect()
}

fn invalid(name: &'static str, problem: &str) -> ConfigError {
    ConfigError {
        name,
        problem: problem.to_owned(),
    }
}

pub use portitor_runtime::settings::base_path;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        Config::from_vars(portitor_runtime::testing::vars(pairs))
    }

    /// Old names (refused) and the new name each error must give.
    const RENAMED: &[(&str, &str)] = &[
        ("PORTITOR_ALLOW_HTTP_CALLBACKS", "PORTITOR_ALLOW_HTTP"),
        (
            "PORTITOR_IDENTITY_CERTIFICATE_CHAIN",
            "PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE",
        ),
    ];

    const MINIMAL: &[(&str, &str)] = &[
        ("PORTITOR_PARTICIPANT_ID", "did:web:identity.example"),
        ("PORTITOR_IDENTITY_KEY_FILE", "/run/secrets/key.pem"),
        (
            "PORTITOR_CREDENTIAL_SERVICE_URL",
            "https://identity.example/cs",
        ),
        ("PORTITOR_STS_CLIENT_SECRET_FILE", "/run/secrets/sts"),
        (
            "PORTITOR_TRUSTED_ISSUERS",
            "did:web:issuer.example, did:web:other.example",
        ),
    ];

    #[test]
    fn a_renamed_setting_is_refused_with_its_new_name() {
        for (old, new) in RENAMED {
            let mut vars = MINIMAL.to_vec();
            vars.push((old, "anything"));
            let error = read(&vars).unwrap_err();
            assert_eq!(error.name, *old);
            assert!(error.to_string().contains(new), "{error}");
        }
    }

    /// An item of a list setting has a length limit
    /// (`settings::LIST_ITEM_MAX_BYTES`): a longer one stops the start,
    /// and the error names the setting and nothing of the item.
    #[test]
    fn a_list_item_that_is_too_long_is_invalid_with_its_name() {
        let too_long = format!("/run/keys/{}", "k".repeat(settings::LIST_ITEM_MAX_BYTES));
        let value = format!("/run/keys/2025.pub.pem,{too_long}");
        let mut vars = MINIMAL.to_vec();
        vars.push(("PORTITOR_IDENTITY_RETIRED_KEY_FILES", value.as_str()));
        let error = read(&vars).unwrap_err();
        assert_eq!(error.name, "PORTITOR_IDENTITY_RETIRED_KEY_FILES");
        assert!(
            error
                .problem
                .starts_with("has an item that is too long: item 2 is 4106 bytes"),
            "{error}"
        );
        assert!(!error.to_string().contains("kkk"), "{error}");
    }

    /// A list that is set names something, and a switch is `true` or
    /// `false`: anything else stops the start.
    #[test]
    fn a_list_of_commas_or_a_switch_that_is_not_true_or_false_is_refused() {
        for (name, value) in [
            ("PORTITOR_SCOPE_TYPE_ALIASES", ","),
            ("PORTITOR_TRUSTED_ISSUERS", " , "),
            ("PORTITOR_IDENTITY_RETIRED_KEY_FILES", ",,"),
            ("PORTITOR_ALLOW_HTTP", "1"),
            ("PORTITOR_ALLOW_HTTP", "yes"),
        ] {
            let mut vars = MINIMAL.to_vec();
            vars.push((name, value));
            let error = read(&vars).unwrap_err();
            assert_eq!(error.name, name, "{error}");
        }
        let mut vars = MINIMAL.to_vec();
        vars.push(("PORTITOR_ALLOW_HTTP", "FALSE"));
        assert!(!read(&vars).unwrap().allow_http);
    }

    /// The rule of every setting: spaces around a value are dropped, and
    /// an empty value means "not set".
    #[test]
    fn an_empty_value_is_not_set_and_values_are_trimmed() {
        // an optional setting that is empty takes its default
        let mut vars = MINIMAL.to_vec();
        for optional in [
            "PORTITOR_BIND",
            "PORTITOR_DB_FILE",
            "PORTITOR_DATABASE_URL",
            "PORTITOR_DATABASE_PASSWORD_FILE",
            "PORTITOR_STS_CLIENT_ID",
            "PORTITOR_SCOPE_TYPE_ALIASES",
            "PORTITOR_IDENTITY_RETIRED_KEY_FILES",
            "PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE",
            "PORTITOR_GAIAX_COMPLIANCE_URL",
            "PORTITOR_ALLOW_HTTP",
            "PORTITOR_MANAGEMENT_BIND",
            "PORTITOR_MANAGEMENT_API_KEY_FILE",
            "PORTITOR_TRUSTED_ISSUER_TYPES",
            "PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS",
        ] {
            vars.push((optional, " "));
        }
        assert_eq!(read(&vars).unwrap(), read(MINIMAL).unwrap());
        // a required setting that is empty is missing
        for required in MINIMAL.iter().map(|(name, _)| *name) {
            let mut vars = MINIMAL.to_vec();
            vars.push((required, ""));
            let error = read(&vars).unwrap_err();
            assert_eq!(error.name, required);
            // the key file's error adds the other choice, OpenBao
            assert!(error.problem.starts_with("required"), "{error}");
        }
        // spaces around a value are dropped
        let mut vars = MINIMAL.to_vec();
        vars.push(("PORTITOR_BIND", " 127.0.0.1:9 "));
        vars.push(("PORTITOR_IDENTITY_KEY_FILE", " /run/key.pem\n"));
        let config = read(&vars).unwrap();
        assert_eq!(config.bind, "127.0.0.1:9");
        assert_eq!(config.key, KeySource::File(PathBuf::from("/run/key.pem")));
    }

    /// The two settings of 1.4: trusted issuers limited by type (R-48)
    /// and the status check of held credentials (TD-20).
    #[test]
    fn issuer_types_and_the_status_check_are_read_and_checked() {
        let config = read(MINIMAL).unwrap();
        assert!(config.issuer_types.is_empty());
        assert_eq!(
            config.credential_status_check_seconds,
            DEFAULT_STATUS_CHECK_SECONDS
        );
        let mut vars = MINIMAL.to_vec();
        vars.push((
            "PORTITOR_TRUSTED_ISSUER_TYPES",
            "did:web:other.example=DataPermitCredential",
        ));
        vars.push(("PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS", "0"));
        let config = read(&vars).unwrap();
        assert_eq!(
            config
                .issuer_types
                .limit_of("did:web:other.example")
                .unwrap(),
            ["DataPermitCredential"]
        );
        assert_eq!(config.issuer_types.limit_of("did:web:issuer.example"), None);
        assert_eq!(config.credential_status_check_seconds, 0);
        for (name, value) in [
            ("PORTITOR_TRUSTED_ISSUER_TYPES", "did:web:unknown.example=X"),
            ("PORTITOR_TRUSTED_ISSUER_TYPES", "did:web:other.example"),
            ("PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS", "86401"),
            ("PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS", "-1"),
        ] {
            let mut vars = MINIMAL.to_vec();
            vars.push((name, value));
            assert_eq!(read(&vars).unwrap_err().name, name, "{value}");
        }
    }

    #[test]
    fn defaults() {
        let config = read(MINIMAL).unwrap();
        assert_eq!(config.bind, "0.0.0.0:8090");
        assert_eq!(
            config.database,
            DatabaseSetting::SqliteFile(PathBuf::from("/data/portitor-identity.db"))
        );
        assert_eq!(config.sts_client_id, "did:web:identity.example");
        assert_eq!(
            config.trusted_issuers,
            ["did:web:issuer.example", "did:web:other.example"]
        );
        assert_eq!(config.scope_type_aliases, [DEFAULT_TYPE_ALIASES]);
        assert_eq!(
            config.management,
            ManagementConfig::health_only(DEFAULT_MANAGEMENT_BIND)
        );
        assert_eq!(config.management.bind, "127.0.0.1:8091");
        assert!(!config.allow_http);
        assert_eq!(config.certificate_chain_file, None);
        assert_eq!(config.gaiax, None);
        assert_eq!(config.retired_key_files, Vec::<PathBuf>::new());
    }

    #[test]
    fn retired_key_files_are_a_comma_separated_list() {
        let mut vars = MINIMAL.to_vec();
        vars.push((
            "PORTITOR_IDENTITY_RETIRED_KEY_FILES",
            " /run/keys/2025.pub.pem, ,/run/keys/2026.pub.pem ",
        ));
        assert_eq!(
            read(&vars).unwrap().retired_key_files,
            [
                PathBuf::from("/run/keys/2025.pub.pem"),
                PathBuf::from("/run/keys/2026.pub.pem")
            ]
        );
    }

    #[test]
    fn gaiax_needs_a_participant_file_and_a_chain() {
        let mut vars = MINIMAL.to_vec();
        vars.push((
            "PORTITOR_GAIAX_COMPLIANCE_URL",
            "https://compliance.example/v2/",
        ));
        assert_eq!(
            read(&vars).unwrap_err().name,
            "PORTITOR_GAIAX_COMPLIANCE_DID"
        );
        vars.push((
            "PORTITOR_GAIAX_COMPLIANCE_DID",
            "https://compliance.example",
        ));
        assert_eq!(
            read(&vars).unwrap_err().name,
            "PORTITOR_GAIAX_COMPLIANCE_DID"
        );
        vars.push((
            "PORTITOR_GAIAX_COMPLIANCE_DID",
            "did:web:compliance.example:v2",
        ));
        assert_eq!(
            read(&vars).unwrap_err().name,
            "PORTITOR_GAIAX_PARTICIPANT_FILE"
        );
        vars.push((
            "PORTITOR_GAIAX_PARTICIPANT_FILE",
            "/config/participant.json",
        ));
        assert_eq!(
            read(&vars).unwrap_err().name,
            "PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE"
        );
        vars.push((
            "PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE",
            "/config/chain.pem",
        ));
        let config = read(&vars).unwrap();
        assert_eq!(
            config.gaiax,
            Some(GaiaxConfig {
                compliance_url: "https://compliance.example/v2".to_owned(),
                compliance_did: "did:web:compliance.example:v2".to_owned(),
                participant_file: PathBuf::from("/config/participant.json"),
            })
        );
        assert_eq!(
            config.certificate_chain_file,
            Some(PathBuf::from("/config/chain.pem"))
        );
        // plain HTTP only in tests
        vars.push(("PORTITOR_GAIAX_COMPLIANCE_URL", "http://compliance.example"));
        assert_eq!(
            read(&vars).unwrap_err().name,
            "PORTITOR_GAIAX_COMPLIANCE_URL"
        );
        vars.push(("PORTITOR_ALLOW_HTTP", "true"));
        assert!(read(&vars).is_ok());
    }

    #[test]
    fn management_api_needs_a_key_file() {
        let mut vars = MINIMAL.to_vec();
        vars.push(("PORTITOR_MANAGEMENT_API_KEY_FILE", "/run/secrets/api"));
        let config = read(&vars).unwrap();
        assert_eq!(
            config.management,
            ManagementConfig {
                bind: "127.0.0.1:8091".to_owned(),
                api_key_file: Some(PathBuf::from("/run/secrets/api")),
                oauth2: portitor_runtime::access::OAuth2Settings::default(),
            }
        );
    }

    /// ADR 0033: the key in `OpenBao` instead of a file; never both.
    #[test]
    fn the_key_may_be_in_openbao_instead_of_a_file() {
        let mut vars: Vec<_> = MINIMAL
            .iter()
            .copied()
            .filter(|(name, _)| *name != KEY_FILE_SETTING)
            .collect();
        vars.push(("PORTITOR_OPENBAO_URL", "https://openbao.example:8200"));
        vars.push(("PORTITOR_OPENBAO_TOKEN_FILE", "/run/secrets/openbao-token"));
        vars.push(("PORTITOR_OPENBAO_KEY", "portitor-identity"));
        let config = read(&vars).unwrap();
        let KeySource::OpenBao(settings) = config.key else {
            panic!("not OpenBao: {:?}", config.key);
        };
        assert_eq!(settings.key, "portitor-identity");
        assert_eq!(settings.signing_delay_seconds, 300);

        vars.push((KEY_FILE_SETTING, "/run/secrets/key.pem"));
        let error = read(&vars).unwrap_err();
        assert_eq!(error.name, KEY_FILE_SETTING);
        assert!(error.problem.contains("PORTITOR_OPENBAO_URL"), "{error}");

        // http:// only with PORTITOR_ALLOW_HTTP
        vars.pop();
        vars.push(("PORTITOR_OPENBAO_URL", "http://127.0.0.1:8200"));
        assert_eq!(read(&vars).unwrap_err().name, "PORTITOR_OPENBAO_URL");
        vars.push(("PORTITOR_ALLOW_HTTP", "true"));
        assert!(read(&vars).is_ok());
    }

    #[test]
    fn required_and_invalid_settings() {
        for missing in MINIMAL.iter().map(|(name, _)| *name) {
            let vars: Vec<_> = MINIMAL
                .iter()
                .copied()
                .filter(|(name, _)| *name != missing)
                .collect();
            assert_eq!(read(&vars).unwrap_err().name, missing);
        }
        let mut vars = MINIMAL.to_vec();
        vars.push(("PORTITOR_PARTICIPANT_ID", "did:key:z6Mk"));
        assert!(read(&vars).is_err());
        let mut vars = MINIMAL.to_vec();
        vars.push(("PORTITOR_TRUSTED_ISSUERS", " , "));
        let error = read(&vars).unwrap_err();
        assert_eq!(error.name, "PORTITOR_TRUSTED_ISSUERS");
        assert!(error.problem.starts_with("names nothing"), "{error}");
    }
}
