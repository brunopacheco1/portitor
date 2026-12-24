// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The connector's DCP settings ([`AuthSettings`], ADR 0016), read from
//! the environment.

use std::ffi::OsString;

use portitor_dcp::gaiax::COMPLIANCE_SCOPE_TYPE;
use portitor_dcp::scope::Scope;
use portitor_dsp::policy::CredentialTypes;
use portitor_runtime::did::CACHE_SETTING as DID_CACHE_SETTING;
use portitor_runtime::settings::{self, bounded_number};

use super::{DEFAULT_SCOPE, IssuerTypes};

/// The connector's DCP settings (ADR 0016).
#[derive(Clone)]
pub struct AuthSettings {
    /// Our participant id (`PORTITOR_PARTICIPANT_ID`): the audience of
    /// incoming tokens and the issuer of ours.
    pub participant_id: String,
    /// Our STS token endpoint (`PORTITOR_STS_URL`).
    pub sts_url: String,
    /// Allow a plain-HTTP `sts_url`, and only that URL
    /// (`PORTITOR_STS_ALLOW_HTTP`): the STS on an internal network, next
    /// to the connector.
    pub sts_allow_http: bool,
    /// Our STS client id (`PORTITOR_STS_CLIENT_ID`, default the
    /// participant id).
    pub sts_client_id: String,
    /// Our STS client secret, read from `PORTITOR_STS_CLIENT_SECRET_FILE`.
    pub sts_client_secret: String,
    /// DIDs trusted to issue `MembershipCredential`
    /// (`PORTITOR_TRUSTED_ISSUERS`, comma-separated).
    pub trusted_issuers: Vec<String>,
    /// The credential types some trusted issuers are limited to
    /// (`PORTITOR_TRUSTED_ISSUER_TYPES`, since 1.4; R-48). An issuer not
    /// named keeps every type.
    pub issuer_types: IssuerTypes,
    /// DIDs of the Gaia-X compliance services trusted to issue
    /// `gx:ParticipantComplianceCredential`
    /// (`PORTITOR_GAIAX_COMPLIANCE_ISSUERS`, comma-separated; ADR 0022).
    /// Empty: no compliance credential is accepted.
    pub gaiax_compliance_issuers: Vec<String>,
    /// Scopes asked for, on both sides (`PORTITOR_DCP_SCOPES`,
    /// comma-separated).
    pub scopes: Vec<String>,
    /// Allow plain-HTTP DIDs and URLs (`PORTITOR_ALLOW_HTTP`;
    /// tests and the TCKs only).
    pub allow_http: bool,
    /// How long a verified status list credential is kept, in seconds
    /// (`PORTITOR_STATUS_LIST_CACHE_SECONDS`, default 300, at most 3600;
    /// 0: fetched on every check). See `portitor_runtime::status_lists::cache`.
    pub status_list_cache_seconds: u64,
    /// How long a resolved DID document is reused, in seconds
    /// (`PORTITOR_DID_CACHE_SECONDS`, default 300, at most 3600; 0:
    /// fetched on every use). While a document is kept, a key removed
    /// from it is still accepted (R-41). See [`portitor_runtime::did`].
    pub did_cache_seconds: u64,
}

impl std::fmt::Debug for AuthSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never the secret
        f.debug_struct("AuthSettings")
            .field("participant_id", &self.participant_id)
            .field("sts_url", &self.sts_url)
            .field("sts_allow_http", &self.sts_allow_http)
            .field("sts_client_id", &self.sts_client_id)
            .field("trusted_issuers", &self.trusted_issuers)
            .field("issuer_types", &self.issuer_types)
            .field("gaiax_compliance_issuers", &self.gaiax_compliance_issuers)
            .field("scopes", &self.scopes)
            .field("allow_http", &self.allow_http)
            .field("status_list_cache_seconds", &self.status_list_cache_seconds)
            .field("did_cache_seconds", &self.did_cache_seconds)
            .finish_non_exhaustive()
    }
}

impl AuthSettings {
    /// Reads the settings from the environment. `None` when
    /// `PORTITOR_STS_URL` is not set, which only the `tck` build accepts
    /// (see `tck.rs`).
    ///
    /// # Errors
    ///
    /// See [`AuthSettings::from_vars`].
    pub fn from_env(participant_id: &str, allow_http: bool) -> Result<Option<Self>, String> {
        Self::from_vars(participant_id, allow_http, |name| std::env::var_os(name))
    }

    /// Like [`AuthSettings::from_env`], with the variables looked up by
    /// `var`.
    ///
    /// # Errors
    ///
    /// The STS URL is plain HTTP without `PORTITOR_STS_ALLOW_HTTP`, the
    /// secret file cannot be read or is empty, no trusted issuer is set,
    /// a Gaia-X compliance service is not a `did:web` DID, a scope is
    /// empty, not a DCP scope, or asks for every credential (type
    /// `VerifiableCredential`), or `PORTITOR_STATUS_LIST_CACHE_SECONDS` is
    /// not a number from 0 to 3600.
    pub fn from_vars(
        participant_id: &str,
        allow_http: bool,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Option<Self>, String> {
        // trimmed, and `None` for an empty value (the rule of every
        // setting, `portitor_runtime::settings`)
        let text = |name: &str| settings::text(&var, name);
        let Some(sts_url) = text("PORTITOR_STS_URL") else {
            return Ok(None);
        };
        // a list that is set must name something (`settings::list`)
        let list = |name: &str| settings::list(&var, name).map_err(|e| format!("{name} {e}"));
        let sts_allow_http = settings::switch(&var, "PORTITOR_STS_ALLOW_HTTP")
            .map_err(|e| format!("PORTITOR_STS_ALLOW_HTTP {e}"))?;
        let plain_http = sts_url
            .get(..7)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("http://"));
        if plain_http && !sts_allow_http && !allow_http {
            return Err(format!(
                "PORTITOR_STS_URL {sts_url} is plain HTTP: set PORTITOR_STS_ALLOW_HTTP=true if the STS is on an internal network"
            ));
        }
        let secret_file = text("PORTITOR_STS_CLIENT_SECRET_FILE")
            .ok_or("PORTITOR_STS_CLIENT_SECRET_FILE is required with PORTITOR_STS_URL")?;
        let sts_client_secret = std::fs::read_to_string(&secret_file)
            .map_err(|e| format!("cannot read PORTITOR_STS_CLIENT_SECRET_FILE {secret_file}: {e}"))?
            .trim()
            .to_owned();
        if sts_client_secret.is_empty() {
            return Err(format!("the STS client secret file {secret_file} is empty"));
        }
        let Some(trusted_issuers) = list("PORTITOR_TRUSTED_ISSUERS")? else {
            return Err("PORTITOR_TRUSTED_ISSUERS is required: the DIDs trusted to issue MembershipCredential".to_owned());
        };
        let issuer_types = IssuerTypes::parse(
            &list("PORTITOR_TRUSTED_ISSUER_TYPES")?.unwrap_or_default(),
            &trusted_issuers,
        )
        .map_err(|e| format!("PORTITOR_TRUSTED_ISSUER_TYPES: {e}"))?;
        let gaiax_compliance_issuers =
            list("PORTITOR_GAIAX_COMPLIANCE_ISSUERS")?.unwrap_or_default();
        for did in &gaiax_compliance_issuers {
            // resolved like any did:web DID (with a path, as the Gaia-X
            // Lab's did:web:compliance.lab.gaia-x.eu:v2)
            portitor_dcp::did_web_url(did)
                .map_err(|e| format!("PORTITOR_GAIAX_COMPLIANCE_ISSUERS: {did}: {e}"))?;
        }
        let scopes = list("PORTITOR_DCP_SCOPES")?.unwrap_or_else(|| vec![DEFAULT_SCOPE.to_owned()]);
        for scope in &scopes {
            // the DCP aliases only: they are what other Credential Services
            // must understand
            Scope::parse(scope, &[]).map_err(|e| format!("PORTITOR_DCP_SCOPES: {e}"))?;
        }
        let status_list_cache_seconds =
            status_list_cache_seconds(text("PORTITOR_STATUS_LIST_CACHE_SECONDS").as_deref())?;
        let did_cache_seconds =
            portitor_runtime::did::cache_seconds(text(DID_CACHE_SETTING).as_deref())?;
        Ok(Some(Self {
            participant_id: participant_id.to_owned(),
            sts_url,
            sts_allow_http,
            sts_client_id: text("PORTITOR_STS_CLIENT_ID")
                .unwrap_or_else(|| participant_id.to_owned()),
            sts_client_secret,
            trusted_issuers,
            issuer_types,
            gaiax_compliance_issuers,
            scopes,
            allow_http,
            status_list_cache_seconds,
            did_cache_seconds,
        }))
    }

    /// A warning for the start log when the policy types and these
    /// settings do not fit: as provider, a policy on
    /// `ParticipantComplianceCredential` never holds without a trusted
    /// Gaia-X compliance service (ADR 0022). Only a warning: a consumer
    /// lists the type too, to grant the scopes, and needs no compliance
    /// service.
    #[must_use]
    pub fn policy_types_warning(&self, types: &CredentialTypes) -> Option<String> {
        if types.scope(COMPLIANCE_SCOPE_TYPE).is_some() && self.gaiax_compliance_issuers.is_empty()
        {
            return Some(format!(
                "PORTITOR_POLICY_CREDENTIALS lists {COMPLIANCE_SCOPE_TYPE} but PORTITOR_GAIAX_COMPLIANCE_ISSUERS is empty: as provider, offers that require Gaia-X compliance admit no one"
            ));
        }
        None
    }
}

/// Reads `PORTITOR_STATUS_LIST_CACHE_SECONDS` (`value`): whole seconds
/// from 0 to [`portitor_runtime::status_lists::cache::MAX_SECONDS`];
/// [`portitor_runtime::status_lists::cache::DEFAULT_SECONDS`] when it is not set or
/// empty ([`bounded_number`]).
fn status_list_cache_seconds(value: Option<&str>) -> Result<u64, String> {
    use portitor_runtime::status_lists::cache::{DEFAULT_SECONDS, MAX_SECONDS};
    let name = "PORTITOR_STATUS_LIST_CACHE_SECONDS";
    bounded_number(name, value, 0..=MAX_SECONDS, DEFAULT_SECONDS)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use portitor_runtime::testing::vars;

    use crate::auth::policy_credentials;

    /// `PORTITOR_TRUSTED_ISSUER_TYPES` limits a trusted issuer to some
    /// credential types (R-48); an issuer not named keeps every type.
    #[test]
    fn reads_the_trusted_issuer_types() {
        let dir = std::env::temp_dir().join(format!("portitor-auth-types-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("secret");
        std::fs::write(&secret, "s3cret\n").unwrap();
        let secret = secret.to_string_lossy().into_owned();
        let me = "did:web:me.example";
        let limited = AuthSettings::from_vars(
            me,
            false,
            vars(&[
                ("PORTITOR_STS_URL", "https://me.example/sts/token"),
                ("PORTITOR_STS_CLIENT_SECRET_FILE", &secret),
                ("PORTITOR_TRUSTED_ISSUERS", "did:web:a,did:web:b"),
                (
                    "PORTITOR_TRUSTED_ISSUER_TYPES",
                    "did:web:b=DataPermitCredential",
                ),
            ]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            limited.issuer_types.limit_of("did:web:b").unwrap(),
            ["DataPermitCredential"]
        );
        assert_eq!(limited.issuer_types.limit_of("did:web:a"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_the_settings() {
        let dir = std::env::temp_dir().join(format!("portitor-auth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("secret");
        std::fs::write(&secret, "s3cret\n").unwrap();
        let secret = secret.to_string_lossy().into_owned();
        let me = "did:web:me.example";
        // no STS URL: not configured
        assert!(
            AuthSettings::from_vars(me, false, vars(&[]))
                .unwrap()
                .is_none()
        );
        let s = AuthSettings::from_vars(
            me,
            false,
            vars(&[
                ("PORTITOR_STS_URL", "https://me.example/sts/token"),
                ("PORTITOR_STS_CLIENT_SECRET_FILE", &secret),
                ("PORTITOR_TRUSTED_ISSUERS", " did:web:a , ,did:web:b"),
            ]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(s.sts_client_id, me);
        assert_eq!(s.sts_client_secret, "s3cret");
        assert_eq!(s.trusted_issuers, ["did:web:a", "did:web:b"]);
        assert!(s.issuer_types.is_empty());
        assert_eq!(s.scopes, [DEFAULT_SCOPE]);
        assert_eq!(s.gaiax_compliance_issuers, Vec::<String>::new());
        assert!(!format!("{s:?}").contains("s3cret"));
        let s = AuthSettings::from_vars(
            me,
            true,
            vars(&[
                ("PORTITOR_STS_URL", "https://me.example/sts/token"),
                ("PORTITOR_STS_CLIENT_ID", "client"),
                ("PORTITOR_STS_CLIENT_SECRET_FILE", &secret),
                ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
                (
                    "PORTITOR_DCP_SCOPES",
                    "org.eclipse.dspace.dcp.vc.type:A,org.eclipse.dspace.dcp.vc.id:B",
                ),
            ]),
        )
        .unwrap()
        .unwrap();
        assert_eq!((s.sts_client_id.as_str(), s.scopes.len()), ("client", 2));
        assert!(!s.sts_allow_http);
        for missing in [
            vec![
                ("PORTITOR_STS_URL", "u"),
                ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
            ],
            vec![
                ("PORTITOR_STS_URL", "u"),
                ("PORTITOR_STS_CLIENT_SECRET_FILE", &secret),
            ],
            vec![
                ("PORTITOR_STS_URL", "u"),
                ("PORTITOR_STS_CLIENT_SECRET_FILE", "/nonexistent/secret"),
                ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
            ],
            vec![
                ("PORTITOR_STS_URL", "u"),
                ("PORTITOR_STS_CLIENT_SECRET_FILE", &secret),
                ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
                ("PORTITOR_DCP_SCOPES", " , "),
            ],
            // a limit on an issuer that is not trusted (R-48)
            vec![
                ("PORTITOR_STS_URL", "u"),
                ("PORTITOR_STS_CLIENT_SECRET_FILE", &secret),
                ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
                (
                    "PORTITOR_TRUSTED_ISSUER_TYPES",
                    "did:web:b=DataPermitCredential",
                ),
            ],
        ] {
            assert!(
                AuthSettings::from_vars(me, false, vars(&missing)).is_err(),
                "{missing:?}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A secret file in a fresh directory; the directory is removed by
    /// the caller.
    fn secret_file(name: &str) -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("portitor-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("secret");
        std::fs::write(&secret, "s3cret\n").unwrap();
        let path = secret.to_string_lossy().into_owned();
        (dir, path)
    }

    /// `PORTITOR_DID_CACHE_SECONDS`: 300 by default, 0 for no cache, at
    /// most 3600; the same rules as the status list cache.
    #[test]
    fn the_did_cache_setting_is_bounded() {
        let (dir, secret) = secret_file("did-cache");
        let me = "did:web:me.example";
        let base = [
            ("PORTITOR_STS_URL", "https://me.example/sts/token"),
            ("PORTITOR_STS_CLIENT_SECRET_FILE", secret.as_str()),
            ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
        ];
        let read = |value: Option<&str>| {
            let mut with = base.to_vec();
            if let Some(value) = value {
                with.push(("PORTITOR_DID_CACHE_SECONDS", value));
            }
            AuthSettings::from_vars(me, false, vars(&with))
                .map(|settings| settings.unwrap().did_cache_seconds)
        };
        assert_eq!(read(None), Ok(300));
        assert_eq!(read(Some("")), Ok(300));
        assert_eq!(read(Some("0")), Ok(0));
        assert_eq!(read(Some(" 3600 ")), Ok(3600));
        for refused in ["3601", "-1", "5m"] {
            let err = read(Some(refused)).unwrap_err();
            assert!(
                err.starts_with("PORTITOR_DID_CACHE_SECONDS"),
                "{refused}: {err}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_status_list_cache_setting_is_bounded() {
        let (dir, secret) = secret_file("status-cache");
        let me = "did:web:me.example";
        let base = [
            ("PORTITOR_STS_URL", "https://me.example/sts/token"),
            ("PORTITOR_STS_CLIENT_SECRET_FILE", secret.as_str()),
            ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
        ];
        let read = |value: Option<&str>| {
            let mut with = base.to_vec();
            if let Some(value) = value {
                with.push(("PORTITOR_STATUS_LIST_CACHE_SECONDS", value));
            }
            AuthSettings::from_vars(me, false, vars(&with))
                .map(|settings| settings.unwrap().status_list_cache_seconds)
        };
        assert_eq!(read(None), Ok(300));
        // empty is not set, as for every number setting
        assert_eq!(read(Some("")), Ok(300));
        assert_eq!(read(Some("0")), Ok(0));
        assert_eq!(read(Some(" 3600 ")), Ok(3600));
        for refused in ["3601", "-1", "5m"] {
            let err = read(Some(refused)).unwrap_err();
            assert!(
                err.starts_with("PORTITOR_STATUS_LIST_CACHE_SECONDS"),
                "{refused}: {err}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// An item of a list setting has a length limit
    /// (`settings::LIST_ITEM_MAX_BYTES`); the error names the setting.
    #[test]
    fn a_list_item_that_is_too_long_stops_the_start_and_names_the_setting() {
        let (dir, secret) = secret_file("long-list-item");
        let too_long = format!("did:web:{}", "a".repeat(settings::LIST_ITEM_MAX_BYTES));
        let trusted = format!("did:web:a,{too_long}");
        let all = vars(&[
            ("PORTITOR_STS_URL", "https://identity.example/sts/token"),
            ("PORTITOR_STS_CLIENT_SECRET_FILE", secret.as_str()),
            ("PORTITOR_TRUSTED_ISSUERS", trusted.as_str()),
        ]);
        let error = AuthSettings::from_vars("did:web:me.example", false, all).unwrap_err();
        assert!(
            error.starts_with("PORTITOR_TRUSTED_ISSUERS has an item that is too long: item 2 "),
            "{error}"
        );
        // no part of the item: it may be a secret pasted by mistake
        assert!(!error.contains("aaa"), "{error}");
        let entry = format!("{}=org.example:x:read", "T".repeat(5000));
        let policy = vars(&[("PORTITOR_POLICY_CREDENTIALS", entry.as_str())]);
        let error = policy_credentials(policy).unwrap_err();
        assert!(
            error.starts_with("PORTITOR_POLICY_CREDENTIALS has an item that is too long"),
            "{error}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The rule of every setting: an empty value means "not set".
    #[test]
    fn an_empty_value_is_not_set() {
        let (dir, secret) = secret_file("empty-values");
        let me = "did:web:me.example";
        let base = [
            ("PORTITOR_STS_URL", " https://identity.example/sts/token "),
            ("PORTITOR_STS_CLIENT_SECRET_FILE", secret.as_str()),
            ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
        ];
        // optional settings that are empty take their defaults
        let mut empty = base.to_vec();
        for optional in [
            "PORTITOR_DCP_SCOPES",
            "PORTITOR_STS_CLIENT_ID",
            "PORTITOR_STS_ALLOW_HTTP",
            "PORTITOR_GAIAX_COMPLIANCE_ISSUERS",
            "PORTITOR_STATUS_LIST_CACHE_SECONDS",
            "PORTITOR_DID_CACHE_SECONDS",
        ] {
            empty.push((optional, " "));
        }
        let settings = AuthSettings::from_vars(me, false, vars(&empty))
            .unwrap()
            .unwrap();
        assert_eq!(settings.sts_url, "https://identity.example/sts/token");
        assert_eq!(settings.scopes, [DEFAULT_SCOPE]);
        assert_eq!(settings.sts_client_id, me);
        assert_eq!(settings.status_list_cache_seconds, 300);
        assert_eq!(settings.did_cache_seconds, 300);
        // a list of commas only is set, and names nothing: refused
        let mut commas = base.to_vec();
        commas.push(("PORTITOR_DCP_SCOPES", " , "));
        let error = AuthSettings::from_vars(me, false, vars(&commas)).unwrap_err();
        assert!(
            error.starts_with("PORTITOR_DCP_SCOPES names nothing"),
            "{error}"
        );
        // the same for every list, and a switch is true or false
        for (name, value, problem) in [
            ("PORTITOR_TRUSTED_ISSUERS", ",", "names nothing"),
            ("PORTITOR_GAIAX_COMPLIANCE_ISSUERS", " ,, ", "names nothing"),
            ("PORTITOR_STS_ALLOW_HTTP", "1", "must be true or false"),
        ] {
            let mut wrong = base.to_vec();
            wrong.push((name, value));
            let error = AuthSettings::from_vars(me, false, vars(&wrong)).unwrap_err();
            assert!(error.starts_with(name), "{error}");
            assert!(error.contains(problem), "{error}");
        }
        let commas = vars(&[("PORTITOR_POLICY_CREDENTIALS", ",")]);
        let error = policy_credentials(commas).unwrap_err();
        assert!(
            error.starts_with("PORTITOR_POLICY_CREDENTIALS names nothing"),
            "{error}"
        );
        // required settings that are empty are missing
        for required in [
            "PORTITOR_STS_CLIENT_SECRET_FILE",
            "PORTITOR_TRUSTED_ISSUERS",
        ] {
            let mut missing = base.to_vec();
            missing.push((required, ""));
            let error = AuthSettings::from_vars(me, false, vars(&missing)).unwrap_err();
            assert!(error.starts_with(required), "{error}");
            assert!(error.contains("is required"), "{error}");
        }
        // an empty STS URL is no STS URL
        let none = AuthSettings::from_vars(me, false, vars(&[("PORTITOR_STS_URL", "")]));
        assert!(none.unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_plain_http_sts_needs_its_flag() {
        let (dir, secret) = secret_file("sts-http");
        let me = "did:web:me.example";
        let internal = [
            ("PORTITOR_STS_URL", "http://identity:8090/sts/token"),
            ("PORTITOR_STS_CLIENT_SECRET_FILE", secret.as_str()),
            ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
        ];
        let err = AuthSettings::from_vars(me, false, vars(&internal)).unwrap_err();
        assert!(err.contains("PORTITOR_STS_ALLOW_HTTP"), "{err}");
        let mut allowed = internal.to_vec();
        allowed.push(("PORTITOR_STS_ALLOW_HTTP", "true"));
        let s = AuthSettings::from_vars(me, false, vars(&allowed))
            .unwrap()
            .unwrap();
        assert!(s.sts_allow_http && !s.allow_http);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn scopes_are_checked_at_start() {
        let (dir, secret) = secret_file("scopes");
        let me = "did:web:me.example";
        let base = [
            ("PORTITOR_STS_URL", "https://me.example/sts/token"),
            ("PORTITOR_STS_CLIENT_SECRET_FILE", secret.as_str()),
            ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
        ];
        for (scopes, reason) in [
            ("no-colon", "not of the form alias:discriminator"),
            (
                "org.eclipse.dspace.dcp.vc.type:",
                "not of the form alias:discriminator",
            ),
            ("com.example:MembershipCredential", "is not supported"),
            (
                "org.eclipse.dspace.dcp.vc.type:VerifiableCredential",
                "too broad",
            ),
        ] {
            let mut with = base.to_vec();
            with.push(("PORTITOR_DCP_SCOPES", scopes));
            let err = AuthSettings::from_vars(me, false, vars(&with)).unwrap_err();
            assert!(
                err.starts_with("PORTITOR_DCP_SCOPES") && err.contains(reason),
                "{scopes}: {err}"
            );
        }
        // EDC's scope, with its access part
        let mut edc = base.to_vec();
        edc.push((
            "PORTITOR_DCP_SCOPES",
            "org.eclipse.dspace.dcp.vc.type:MembershipCredential:read",
        ));
        assert!(AuthSettings::from_vars(me, false, vars(&edc)).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gaiax_compliance_issuers_are_read_and_checked() {
        let (dir, secret) = secret_file("gaiax");
        let me = "did:web:me.example";
        let base = [
            ("PORTITOR_STS_URL", "https://me.example/sts/token"),
            ("PORTITOR_STS_CLIENT_SECRET_FILE", secret.as_str()),
            ("PORTITOR_TRUSTED_ISSUERS", "did:web:a"),
        ];
        let mut with = base.to_vec();
        with.push((
            "PORTITOR_GAIAX_COMPLIANCE_ISSUERS",
            "did:web:compliance.lab.gaia-x.eu:v2, did:web:gx.example",
        ));
        let s = AuthSettings::from_vars(me, false, vars(&with))
            .unwrap()
            .unwrap();
        assert_eq!(
            s.gaiax_compliance_issuers,
            ["did:web:compliance.lab.gaia-x.eu:v2", "did:web:gx.example"]
        );
        let mut types = CredentialTypes::default();
        assert_eq!(s.policy_types_warning(&types), None);
        types.add(
            COMPLIANCE_SCOPE_TYPE,
            "org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential:read",
        );
        assert_eq!(s.policy_types_warning(&types), None);
        // a compliance policy without a trusted compliance service
        let without = AuthSettings::from_vars(me, false, vars(&base))
            .unwrap()
            .unwrap();
        let err = without.policy_types_warning(&types).unwrap();
        assert!(err.contains("PORTITOR_GAIAX_COMPLIANCE_ISSUERS"), "{err}");
        // not a did:web DID
        let mut bad = base.to_vec();
        bad.push(("PORTITOR_GAIAX_COMPLIANCE_ISSUERS", "did:key:z6Mk"));
        let err = AuthSettings::from_vars(me, false, vars(&bad)).unwrap_err();
        assert!(
            err.starts_with("PORTITOR_GAIAX_COMPLIANCE_ISSUERS"),
            "{err}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
