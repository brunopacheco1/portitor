// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Portitor issuer component binary.

use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use portitor_dcp::Jwk;
use portitor_issuer::config::{
    BUNDLE_KEY_FILE_SETTING, BUNDLE_OPENBAO_KEY_SETTING, BundleKeySetting, Config,
    DEFAULT_MANAGEMENT_BIND, DatabaseSetting, KEY_FILE_SETTING, KeySource, ManagementConfig,
    RETIRED_KEY_FILES_SETTING,
};
use portitor_issuer::store::{DatabaseStore, MIGRATIONS};
use portitor_issuer::{Issuer, Ports, definitions};
use portitor_runtime::database::{Database, SQLITE_DEPRECATED};
use portitor_runtime::health;
use portitor_runtime::internal_addresses::InternalAddresses;
use portitor_runtime::management::management_port;
use portitor_runtime::panics::{spawn_every, spawn_supervised};
use portitor_runtime::request_size::RequestLimits;
use portitor_runtime::serve::{
    MAX_CONCURRENT_REQUESTS, REQUEST_TIMEOUT, run_component, serve, with_limits,
};
use portitor_runtime::signer::openbao::bundle_key::OpenBaoBundleKey;
use portitor_runtime::signer::{KeySettingNames, PublicKeys, SignError};

/// Without arguments, runs the issuer. `portitor-issuer bundle ...`
/// builds and signs schema and vocabulary bundles offline instead (see
/// `portitor_issuer::bundle_command`), and exits. `portitor-issuer
/// health` asks the running issuer's readiness check (ADR 0023; for
/// Docker's `HEALTHCHECK`), and exits 0 when it passes.
fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => serve_issuer(),
        // `rest @ ..`: every argument after `bundle`, as a slice
        [command, rest @ ..] if command == "bundle" => bundle_command(rest),
        [command] if command == "health" => {
            health::probe(&ManagementConfig::from_env(DEFAULT_MANAGEMENT_BIND).bind)
        }
        _ => {
            eprintln!(
                "portitor-issuer takes no arguments, except for:\nusage: portitor-issuer health\n{}",
                portitor_issuer::bundle_command::usage()
            );
            ExitCode::from(2)
        }
    }
}

/// `portitor-issuer bundle ...`: prints the result or the error.
fn bundle_command(args: &[OsString]) -> ExitCode {
    match portitor_issuer::bundle_command::run(args) {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[tokio::main]
async fn serve_issuer() -> ExitCode {
    run_component("portitor-issuer", run()).await
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    // first, so a wrong value stops the start before anything else
    let internal_addresses = InternalAddresses::from_env()?;
    let config = Config::from_env()?;
    let limits = RequestLimits::from_env()?;
    if config.allow_http {
        tracing::warn!("plain-http DIDs and URLs allowed (PORTITOR_ALLOW_HTTP)");
    }
    let definitions = read_definitions(&config)?;
    let database = Arc::new(open_database(&config)?);
    let store = DatabaseStore::new(Arc::clone(&database));
    // how long a holder's DID document is reused (R-41)
    let did_cache_seconds = portitor_runtime::did::cache_seconds_from_env()?;
    // holders choose their DID documents and credential services: both
    // with the block on internal addresses (R-17)
    internal_addresses.log_at_start();
    let ports = Ports::for_partners(
        Arc::new(store),
        config.allow_http,
        did_cache_seconds,
        &internal_addresses,
    )?;
    let mut issuer = build_issuer(&config, definitions, ports).await?;
    // with OpenBao, the key versions may not be known yet (OpenBao does
    // not answer, ADR 0033 "Failures"): the start goes on, and the
    // readiness check says so
    let keys = match issuer.keys().await {
        Ok(keys) => {
            for listed in keys.listed.iter().filter(|listed| **listed != keys.signing) {
                let kid = portitor_runtime::did_document::key_id(issuer.did(), listed);
                tracing::info!(kid = %kid, "other key listed in the DID document; it does not sign now");
            }
            Some(keys)
        }
        Err(e) => {
            tracing::warn!(error = %e, "the key that signs is not known yet");
            None
        }
    };
    let bundle_key = add_bundle_key(&config, &mut issuer, keys.as_ref()).await?;
    let pointer_key = add_pointer_key(&config, &mut issuer, bundle_key.as_ref(), keys.as_ref())?;
    let kid = match &keys {
        Some(keys) => portitor_runtime::did_document::key_id(issuer.did(), &keys.signing),
        None => "(not known yet)".to_owned(),
    };
    if let Some(folder) = &config.bundle_dir {
        portitor_issuer::bundles::log_at_start(folder, bundle_key.as_ref(), issuer.did());
        portitor_issuer::bundle_pointer::log_at_start(
            folder,
            pointer_key.as_ref(),
            issuer.did(),
            portitor_runtime::system::now_secs(),
        );
    }
    let issuer = Arc::new(issuer);
    let listener = tokio::net::TcpListener::bind(&config.bind).await?;

    // the management port always serves the health checks (ADR 0023);
    // the management API only with its key
    let checks = Arc::new(portitor_issuer::health::readiness_checks(
        &issuer,
        config.database.clone(),
        database,
    ));
    let (management_listener, management_app) =
        management_port(&config.management, checks, config.allow_http, |access| {
            portitor_issuer::management::router(Arc::clone(&issuer), access)
        })
        .await?;
    let management = (
        management_listener,
        limits.on_management_port(management_app),
    );
    tracing::info!(
        bind = %config.bind,
        did = %issuer.did(),
        kid = %kid,
        issuer_service = %config.issuer_service_url,
        db = %shown(&config),
        "portitor-issuer listening"
    );
    // the outbox runs until the process stops; supervised: started again
    // after a panic (portitor_runtime::panics)
    let outbox_issuer = Arc::clone(&issuer);
    spawn_supervised("issuer_outbox", move || {
        portitor_issuer::delivery::run_outbox(Arc::clone(&outbox_issuer))
    });
    // the status lists, signed again when the key that signs changes (a
    // new key version of a key store) or a signing after a revocation
    // failed; the start did the first round
    let lists_issuer = Arc::clone(&issuer);
    spawn_every(
        "status_list_refresh",
        Duration::from_secs(portitor_issuer::status_lists::REFRESH_SECONDS),
        move || {
            let issuer = Arc::clone(&lists_issuer);
            async move { portitor_issuer::status_lists::refresh(&issuer).await }
        },
    );
    // the public routes: anyone can call them. The size limit is inside
    // the time limit, so a slow body counts against the time too
    let app = limits.on_public_port(portitor_issuer::router(issuer));
    let app = with_limits(app, REQUEST_TIMEOUT, MAX_CONCURRENT_REQUESTS);
    serve((listener, app), Some(management)).await?;
    Ok(())
}

/// Opens the database and brings its schema up to date; warns once
/// when it is a `SQLite` file (deprecated since 1.3).
fn open_database(config: &Config) -> Result<Database, String> {
    let database = Database::open(&config.database, &MIGRATIONS)
        .map_err(|e| format!("cannot open the database {}: {e}", shown(config)))?;
    if !database.is_postgres() {
        tracing::warn!("{SQLITE_DEPRECATED}");
    }
    Ok(database)
}

/// The database, for the log: the `SQLite` file, or the PostgreSQL URL
/// without its query.
fn shown(config: &Config) -> String {
    match &config.database {
        DatabaseSetting::SqliteFile(path) => path.display().to_string(),
        DatabaseSetting::Postgres(settings) => settings.shown().to_owned(),
    }
}

/// The issuer with its key: from the PEM file (the default), or in
/// `OpenBao` (ADR 0033).
async fn build_issuer(
    config: &Config,
    definitions: Vec<definitions::Definition>,
    ports: Ports,
) -> Result<Issuer, String> {
    if let KeySource::OpenBao(settings) = &config.key {
        tracing::info!(
            url = %settings.url,
            mount = %settings.mount,
            key = %settings.key,
            signing_delay_seconds = settings.signing_delay_seconds,
            "the key is in OpenBao (PORTITOR_OPENBAO_URL)"
        );
    }
    let names = KeySettingNames {
        key_file: KEY_FILE_SETTING,
        retired_key_files: RETIRED_KEY_FILES_SETTING,
    };
    let signer = portitor_runtime::signer::from_source(
        &config.key,
        &config.participant_id,
        names,
        &config.retired_key_files,
        config.allow_http,
    )
    .await?;
    Issuer::with_signer(config, signer, definitions, ports).await
}

/// Lists the bundle key in the DID document, if one is set: from its
/// file, or its own transit key in `OpenBao` (ADR 0033, "The bundle
/// key"). Either way it must be none of the credential keys `keys`.
/// With `OpenBao`, a key that cannot be used (missing, of another type,
/// more than one live version: TD-16) stops the start; an `OpenBao` that
/// does not answer is logged, and the key is read when the DID document
/// is built. Gives the public key, if it is known now.
async fn add_bundle_key(
    config: &Config,
    issuer: &mut Issuer,
    keys: Option<&PublicKeys>,
) -> Result<Option<Jwk>, String> {
    let (setting, bundle_key) = match &config.bundle_key {
        None => return Ok(None),
        Some(BundleKeySetting::File(file)) => {
            let bundle_key = portitor_issuer::bundles::read_public_key(file)?;
            issuer.add_bundle_key(&bundle_key);
            (BUNDLE_KEY_FILE_SETTING, Some(bundle_key))
        }
        Some(BundleKeySetting::OpenBao(settings)) => {
            let store = OpenBaoBundleKey::new(settings.clone(), config.allow_http)
                .map_err(|e| format!("{BUNDLE_OPENBAO_KEY_SETTING}: {e}"))?;
            tracing::info!(key = %store.name(), "the bundle key is in OpenBao");
            let bundle_key = match store.public_key().await {
                Ok(bundle_key) => Some(bundle_key),
                Err(SignError::Unavailable(reason)) => {
                    tracing::warn!(
                        %reason,
                        "OpenBao does not answer; the bundle key is read when the DID \
                         document is served"
                    );
                    None
                }
                Err(SignError::Failed(reason)) => {
                    return Err(format!("{BUNDLE_OPENBAO_KEY_SETTING}: {reason}"));
                }
            };
            issuer.add_openbao_bundle_key(Arc::new(store));
            (BUNDLE_OPENBAO_KEY_SETTING, bundle_key)
        }
    };
    // when either key is not known yet, the DID document checks it each
    // time it is built: it leaves out a bundle key that is a credential key
    if let (Some(bundle_key), Some(keys)) = (&bundle_key, keys) {
        if *bundle_key == keys.signing {
            return Err(format!(
                "{setting}: the bundle key must not be the credential signing key"
            ));
        }
        if keys.listed.contains(bundle_key) {
            return Err(format!(
                "{setting}: the bundle key must not be a retired credential key"
            ));
        }
    }
    tracing::info!(kid = %portitor_issuer::bundles::bundle_kid(issuer.did()), "bundle key listed in the DID document");
    Ok(bundle_key)
}

/// Lists the key of the pointer to the newest bundle in the DID document,
/// if one is set (ADR 0043), and gives it. Connectors require the pointer
/// when they find the key, and follow the unsigned `latest.json` when they
/// do not, so a file that cannot be read stops the start. It must be no
/// other key that is known now.
fn add_pointer_key(
    config: &Config,
    issuer: &mut Issuer,
    bundle_key: Option<&Jwk>,
    keys: Option<&PublicKeys>,
) -> Result<Option<Jwk>, String> {
    let Some(file) = &config.bundle_pointer_key else {
        return Ok(None);
    };
    let pointer_key = portitor_issuer::bundle_pointer::read_public_key(file)?;
    let credential_keys = keys.map_or(&[][..], |keys| &keys.listed);
    portitor_issuer::bundle_pointer::check_own_key(&pointer_key, bundle_key, credential_keys)?;
    issuer.add_bundle_pointer_key(pointer_key.clone());
    tracing::info!(
        kid = %portitor_dcp::bundle::pointer_kid(issuer.did()),
        "bundle pointer key listed in the DID document"
    );
    Ok(Some(pointer_key))
}

/// The credential definitions, checked.
fn read_definitions(config: &Config) -> Result<Vec<definitions::Definition>, String> {
    let text = std::fs::read_to_string(&config.credential_definitions_file).map_err(|e| {
        format!(
            "PORTITOR_ISSUER_CREDENTIAL_DEFINITIONS_FILE: cannot read {}: {e}",
            config.credential_definitions_file.display()
        )
    })?;
    definitions::parse(&text)
        .map_err(|e| format!("PORTITOR_ISSUER_CREDENTIAL_DEFINITIONS_FILE: {e}"))
}
