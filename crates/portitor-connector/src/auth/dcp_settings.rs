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
