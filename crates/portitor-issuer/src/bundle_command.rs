// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! `portitor-issuer bundle <command>`: the commands an authority runs on
//! its folder of bundles, offline (no database, no server).
//!
//! - `build` makes and signs a version ([`crate::bundle_build`]);
//! - `renew` signs the pointer to the newest version, `latest.jws`
//!   ([`crate::bundle_renew`], ADR 0043);
//! - `sign` signs a version again with a new bundle key
//!   ([`crate::bundle_sign`], ADR 0043).
//!
//! This module holds what they share: reading the options, and the key
//! that signs ([`BundleSigner`]). That key is a PEM file (`--key`), or a
//! transit key in `OpenBao` (`--openbao-key <name>`; ADR 0033, "The bundle
//! key"), reached with the issuer's settings `PORTITOR_OPENBAO_URL`,
//! `PORTITOR_OPENBAO_TOKEN_FILE`, `PORTITOR_OPENBAO_CA_FILE`,
//! `PORTITOR_OPENBAO_TRANSIT_MOUNT` and `PORTITOR_ALLOW_HTTP`
//! (`PORTITOR_OPENBAO_KEY` is not used). A transit key must have one live
//! version: to change it, make a new transit key.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use portitor_dcp::{Jwk, SigningKey, Unsigned};
use portitor_runtime::signer::openbao::bundle_key::OpenBaoBundleKey;
use portitor_runtime::signer::openbao::{KEY_SETTING, OpenBaoSettings};

use crate::{bundle_build, bundle_renew, bundle_sign};

/// The option that names a PEM file with the key that signs.
pub(crate) const KEY_OPTION: &str = "--key";

/// The option that names the transit key in `OpenBao` that signs.
pub const OPENBAO_KEY_OPTION: &str = "--openbao-key";

/// The usage text of every `bundle` command.
#[must_use]
pub fn usage() -> String {
    [bundle_build::USAGE, bundle_renew::USAGE, bundle_sign::USAGE].join("\n")
}

/// Runs `bundle <args>` and returns what to print.
///
/// # Errors
/// Unknown command, bad options, or the command failed.
pub fn run(args: &[OsString]) -> Result<String, String> {
    match args.split_first() {
        Some((command, options)) if command == "build" => bundle_build::run(options),
        Some((command, options)) if command == "renew" => bundle_renew::run(options),
        Some((command, options)) if command == "sign" => bundle_sign::run(options),
        _ => Err(usage()),
    }
}

/// The options given on the command line of one command.
pub(crate) struct Given {
    values: BTreeMap<&'static str, String>,
    flags: BTreeSet<&'static str>,
    usage: &'static str,
}

impl Given {
    /// Reads `--name value` pairs with a name of `options`, and the
    /// `flags`, which have no value.
    ///
    /// # Errors
    /// An unknown or repeated option, or a missing value.
    pub(crate) fn parse(
        args: &[OsString],
        options: &[&'static str],
        flags: &[&'static str],
        usage: &'static str,
    ) -> Result<Self, String> {
        let mut given = Self {
            values: BTreeMap::new(),
            flags: BTreeSet::new(),
            usage,
        };
        let mut rest = args.iter();
        while let Some(name) = rest.next() {
            let name = name.to_string_lossy();
            if let Some(flag) = flags.iter().find(|known| **known == name) {
                given.flags.insert(flag);
                continue;
            }
            let Some(option) = options.iter().find(|known| **known == name) else {
                return Err(format!("unknown option {name}\n{usage}"));
            };
            let Some(value) = rest.next() else {
                return Err(format!("{option} needs a value\n{usage}"));
            };
            let value = value.to_string_lossy().into_owned();
            if given.values.insert(option, value).is_some() {
                return Err(format!("{option} given twice"));
            }
        }
        Ok(given)
    }

    /// Takes the value of a required `option`.
    pub(crate) fn take(&mut self, option: &str) -> Result<String, String> {
        self.values
            .remove(option)
            .ok_or_else(|| format!("{option} is required\n{}", self.usage))
    }

    /// Takes the value of `option`, if given.
    pub(crate) fn take_optional(&mut self, option: &str) -> Option<String> {
        self.values.remove(option)
    }

    /// Whether `flag` is given.
    pub(crate) fn has(&self, flag: &str) -> bool {
        self.flags.contains(flag)
    }

    /// Takes `--key` or `--openbao-key`, never both.
    pub(crate) fn key(&mut self) -> Result<KeyOption, String> {
        let file = self.values.remove(KEY_OPTION);
        let transit_key = self.values.remove(OPENBAO_KEY_OPTION);
        match (file, transit_key) {
            (Some(file), None) => Ok(KeyOption::File(PathBuf::from(file))),
            (None, Some(name)) => Ok(KeyOption::OpenBao(name)),
            (Some(_), Some(_)) => Err(format!(
                "give {KEY_OPTION} or {OPENBAO_KEY_OPTION}, not both\n{}",
                self.usage
            )),
            (None, None) => Err(format!(
                "{KEY_OPTION} or {OPENBAO_KEY_OPTION} is required\n{}",
                self.usage
            )),
        }
    }
}

/// Where the key that signs is: exactly one of `--key` and
/// `--openbao-key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyOption {
    /// `--key`: a PKCS#8 PEM file.
    File(PathBuf),
    /// `--openbao-key`: the name of a transit key in `OpenBao`.
    OpenBao(String),
}

impl KeyOption {
    /// The signer for this key, with the `OpenBao` settings of the
    /// environment.
    ///
    /// # Errors
    /// The file cannot be read or holds no P-256 key; or see
    /// [`OpenBaoBundleSigner::from_vars`].
    pub(crate) fn signer(&self) -> Result<Box<dyn BundleSigner>, String> {
        match self {
            Self::File(file) => Ok(Box::new(read_key(file)?)),
            Self::OpenBao(name) => {
                let var = |setting: &str| std::env::var_os(setting);
                Ok(Box::new(OpenBaoBundleSigner::from_vars(var, name)?))
            }
        }
    }
}

/// The key that signs, from its PEM file.
fn read_key(path: &Path) -> Result<SigningKey, String> {
    let pem = std::fs::read_to_string(path)
        .map_err(|e| format!("{KEY_OPTION}: cannot read {}: {e}", path.display()))?;
    SigningKey::from_pem(&pem).map_err(|e| format!("{KEY_OPTION}: {e}"))
}

/// A public key as the JWK text the commands print.
pub(crate) fn jwk_text(key: &Jwk) -> String {
    serde_json::to_string(key).unwrap_or_default()
}

/// Port: signs a manifest as the bundle key, or a pointer as the pointer
/// key. Adapters: a key of a PEM file ([`SigningKey`]) and a transit key
/// in `OpenBao` ([`OpenBaoBundleSigner`]).
pub trait BundleSigner {
    /// The public key that verifies what [`BundleSigner::sign`] signs.
    ///
    /// # Errors
    /// The key cannot be read.
    fn public_key(&self) -> Result<Jwk, String>;

    /// The compact JWS of `unsigned` with the key id `kid`.
    ///
    /// # Errors
    /// Signing fails.
    fn sign(&self, kid: &str, unsigned: &Unsigned) -> Result<String, String>;
}

impl BundleSigner for SigningKey {
    fn public_key(&self) -> Result<Jwk, String> {
        Ok(self.public_jwk())
    }

    fn sign(&self, kid: &str, unsigned: &Unsigned) -> Result<String, String> {
        self.sign_unsigned(kid, unsigned).map_err(|e| e.to_string())
    }
}

/// A key in `OpenBao`, and a small runtime for its calls: the commands are
/// synchronous (as `portitor_runtime::health::probe`).
pub struct OpenBaoBundleSigner {
    key: OpenBaoBundleKey,
    runtime: tokio::runtime::Runtime,
}

/// Shows the key (where it is, never the token).
impl std::fmt::Debug for OpenBaoBundleSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenBaoBundleSigner")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl OpenBaoBundleSigner {
    /// The transit key `name` (`--openbao-key`), reached with the
    /// `PORTITOR_OPENBAO_*` settings and `PORTITOR_ALLOW_HTTP` read with
    /// `var`.
    ///
    /// # Errors
    /// `PORTITOR_OPENBAO_URL` is not set, a setting or the name is wrong,
    /// or the HTTP client or the runtime cannot be built.
    pub fn from_vars(var: impl Fn(&str) -> Option<OsString>, name: &str) -> Result<Self, String> {
        let allow_http = portitor_runtime::settings::switch(&var, "PORTITOR_ALLOW_HTTP")
            .map_err(|e| format!("PORTITOR_ALLOW_HTTP: {e}"))?;
        // the bundle key and the pointer key are keys of their own, never
        // the credential key (ADR 0033, "The bundle key"; ADR 0043,
        // decision 2), as the issuer's start checks
        let credential_key = portitor_runtime::settings::text(&var, KEY_SETTING);
        if credential_key.as_deref() == Some(name) {
            return Err(format!(
                "{OPENBAO_KEY_OPTION} {name}: is {KEY_SETTING}, the credential key; bundles and \
                 pointers are signed with keys of their own, never the credential key"
            ));
        }
        let settings = OpenBaoSettings::for_key(&var, allow_http, name, OPENBAO_KEY_OPTION)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                format!(
                    "{OPENBAO_KEY_OPTION} needs {}",
                    portitor_runtime::signer::openbao::URL_SETTING
                )
            })?;
        Self::new(settings, allow_http)
    }

    /// The transit key `settings` name.
    ///
    /// # Errors
    /// The HTTP client or the runtime cannot be built.
    pub fn new(settings: OpenBaoSettings, allow_http: bool) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("cannot start: {e}"))?;
        let key = OpenBaoBundleKey::new(settings, allow_http)?;
        Ok(Self { key, runtime })
    }

    /// `error` with the option and the key's name before it.
    fn failed(&self, error: &impl std::fmt::Display) -> String {
        format!("{OPENBAO_KEY_OPTION} {}: {error}", self.key.name())
    }
}

impl BundleSigner for OpenBaoBundleSigner {
    fn public_key(&self) -> Result<Jwk, String> {
        self.runtime
            .block_on(self.key.public_key())
            .map_err(|e| self.failed(&e))
    }

    fn sign(&self, kid: &str, unsigned: &Unsigned) -> Result<String, String> {
        let signed = self
            .runtime
            .block_on(self.key.sign(kid, unsigned))
            .map_err(|e| self.failed(&e))?;
        Ok(signed.jws)
    }
}
