// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! `portitor-issuer bundle sign`: signs a version that exists again, with
//! the authority's new bundle key (ADR 0043, decisions 8 and 9). Only
//! `manifest.jws` changes; the manifest and every file stay as they are.
//!
//! The old key's signature and every file are checked first, so the new
//! key never signs what the authority did not publish. That does not help
//! after the old key has leaked: whoever has it can sign a changed version
//! too. Then sign only the authority's own offline copy.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use portitor_dcp::Jwk;
use portitor_dcp::bundle::{self, Expected, SIGNATURE_FILE};

use crate::bundle_command::{
    BundleSigner, Given, KEY_OPTION, KeyOption, OPENBAO_KEY_OPTION, jwk_text,
};
use crate::bundle_folder::{read_version, replace_file};
use crate::bundles::public_key_from_text;

/// The option that names the old bundle key's public key.
const OLD_KEY_OPTION: &str = "--old-key";

/// The usage text of `portitor-issuer bundle sign`.
pub const USAGE: &str = "usage: portitor-issuer bundle sign --bundles <folder> \
--version <version> --old-key <public key file> \
(--key <pem file> | --openbao-key <transit key name>)";

/// What `bundle sign` needs: the command line's options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// `--bundles`: the folder of built bundles.
    pub bundles: PathBuf,
    /// `--version`: the version to sign again.
    pub version: String,
    /// `--old-key`: the file with the public key that signed it, in a form
    /// of `PORTITOR_ISSUER_BUNDLE_KEY_FILE` ([`public_key_from_text`]).
    pub old_key: PathBuf,
    /// The new bundle key: `--key` or `--openbao-key`.
    pub key: KeyOption,
}

impl Options {
    /// Reads the arguments after `bundle sign`.
    ///
    /// # Errors
    /// An unknown or repeated option, or a missing value.
    pub fn parse(args: &[OsString]) -> Result<Self, String> {
        let known = [
            "--bundles",
            "--version",
            OLD_KEY_OPTION,
            KEY_OPTION,
            OPENBAO_KEY_OPTION,
        ];
        let mut given = Given::parse(args, &known, &[], USAGE)?;
        Ok(Self {
            bundles: PathBuf::from(given.take("--bundles")?),
            version: given.take("--version")?,
            old_key: PathBuf::from(given.take(OLD_KEY_OPTION)?),
            key: given.key()?,
        })
    }
}

/// What `bundle sign` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedAgain {
    /// The id of the bundle key.
    pub kid: String,
    /// The new key's public key, for the issuer's DID document.
    pub public_key: Jwk,
    /// Whether a new `manifest.jws` was written; `false` when the new key
    /// had signed this version already.
    pub written: bool,
}

/// Runs `bundle sign` and returns what to print.
///
/// # Errors
/// Bad options, or the version was not signed.
pub(crate) fn run(args: &[OsString]) -> Result<String, String> {
    let options = Options::parse(args)?;
    let old_key = read_old_key(&options.old_key)?;
    let signer = options.key.signer()?;
    let result = sign(
        &options.bundles,
        &options.version,
        &old_key,
        signer.as_ref(),
    )?;
    let version = &options.version;
    let what = if result.written {
        format!("bundle {version} signed with the new key: {SIGNATURE_FILE} replaced")
    } else {
        format!("bundle {version} is signed with this key already: nothing written")
    };
    let public_key_use = match &options.key {
        KeyOption::File(_) => "for PORTITOR_ISSUER_BUNDLE_KEY_FILE".to_owned(),
        KeyOption::OpenBao(name) => {
            format!("the issuer reads it with PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY={name}")
        }
    };
    Ok(format!(
        "{what}\nkid: {}\npublic key ({public_key_use}): {}",
        result.kid,
        jwk_text(&result.public_key)
    ))
}

/// The old bundle key's public key, from its file.
fn read_old_key(path: &Path) -> Result<Jwk, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{OLD_KEY_OPTION}: cannot read {}: {e}", path.display()))?;
    public_key_from_text(&text).map_err(|e| format!("{OLD_KEY_OPTION}: {e}"))
}

/// Signs `version` in the folder `bundles` again with `signer`, the new
/// bundle key, if `old_key` signed it.
///
/// # Errors
/// The version is not whole, `old_key` did not sign it, both keys are the
/// same, or signing or writing fails. Nothing is written then.
pub fn sign(
    bundles: &Path,
    version: &str,
    old_key: &Jwk,
    signer: &dyn BundleSigner,
) -> Result<SignedAgain, String> {
    let stored = read_version(bundles, version)?;
    let public_key = signer.public_key()?;
    if public_key == *old_key {
        return Err(format!(
            "the key that signs is {OLD_KEY_OPTION}: give the new bundle key"
        ));
    }
    let authority = &stored.manifest.authority;
    let expected = Expected { authority, version };
    let verify = |jws: &str, key: &Jwk| bundle::verify(&stored.manifest_bytes, jws, key, expected);
    let kid = bundle::bundle_kid(authority);
    // the command was run before, for example by a script that stopped
    if verify(&stored.jws, &public_key).is_ok() {
        return Ok(SignedAgain {
            kid,
            public_key,
            written: false,
        });
    }
    verify(&stored.jws, old_key)
        .map_err(|e| format!("version {version} is not signed with {OLD_KEY_OPTION}: {e}"))?;
    let unsigned =
        bundle::manifest_to_sign(&stored.manifest_bytes, &kid).map_err(|e| e.to_string())?;
    let jws = signer.sign(&kid, &unsigned)?;
    verify(&jws, &public_key).map_err(|e| format!("self-check failed: {e}"))?;
    replace_file(&bundles.join(version), SIGNATURE_FILE, jws.as_bytes())?;
    Ok(SignedAgain {
        kid,
        public_key,
        written: true,
    })
}
