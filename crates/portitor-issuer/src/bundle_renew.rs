// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! `portitor-issuer bundle renew`: signs the pointer to the newest
//! version, `latest.jws`, for some days (ADR 0043, decisions 1 to 4). The
//! authority runs it after each build, and again before the pointer
//! expires, for example every day from a scheduled job.
//!
//! The version is the one `latest.json` names: that file is the one place
//! where the authority chooses it. Before it signs, the command checks
//! that this version is whole and not from the future, as a connector
//! would refuse it otherwise. It cannot check the version's signature: it
//! has the pointer key, not the bundle key.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use portitor_dcp::bundle::{
    self, LATEST_FILE, MAX_LATEST_BYTES, MAX_POINTER_BYTES, MAX_POINTER_DAYS, POINTER_FILE,
    Pointer, PointerError,
};
use portitor_dcp::{Error, Jwk, Jws};

use crate::bundle_command::{
    BundleSigner, Given, KEY_OPTION, KeyOption, OPENBAO_KEY_OPTION, jwk_text,
};
use crate::bundle_folder::{read_at_most, read_version, replace_file};
use crate::config::BUNDLE_POINTER_KEY_FILE_SETTING;

/// The usage text of `portitor-issuer bundle renew`.
pub const USAGE: &str = "usage: portitor-issuer bundle renew --bundles <folder> \
--valid-days <1 to 90> (--key <pem file> | --openbao-key <transit key name>)";

/// What `bundle renew` needs: the command line's options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// `--bundles`: the folder of built bundles.
    pub bundles: PathBuf,
    /// `--valid-days`: after how many days the pointer expires.
    pub valid_days: u32,
    /// The pointer key: `--key` or `--openbao-key`.
    pub key: KeyOption,
}

impl Options {
    /// Reads the arguments after `bundle renew`.
    ///
    /// # Errors
    /// An unknown or repeated option, a missing or wrong value.
    pub fn parse(args: &[OsString]) -> Result<Self, String> {
        let known = ["--bundles", "--valid-days", KEY_OPTION, OPENBAO_KEY_OPTION];
        let mut given = Given::parse(args, &known, &[], USAGE)?;
        let bundles = PathBuf::from(given.take("--bundles")?);
        let valid_days = match given.take("--valid-days")?.parse::<u32>() {
            Ok(days) if (1..=MAX_POINTER_DAYS).contains(&days) => days,
            _ => {
                return Err(format!(
                    "--valid-days must be a whole number from 1 to {MAX_POINTER_DAYS}"
                ));
            }
        };
        Ok(Self {
            bundles,
            valid_days,
            key: given.key()?,
        })
    }
}

/// What a renewal wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renewed {
    /// The new pointer.
    pub pointer: Pointer,
    /// The id of the pointer key.
    pub kid: String,
    /// Its public key, for the issuer's DID document.
    pub public_key: Jwk,
}

/// Runs `bundle renew` and returns what to print.
///
/// # Errors
/// Bad options, or the renewal failed.
pub(crate) fn run(args: &[OsString]) -> Result<String, String> {
    let options = Options::parse(args)?;
    let signer = options.key.signer()?;
    let now = portitor_runtime::system::now_secs();
    let renewed = renew(&options, signer.as_ref(), now)?;
    let pointer = &renewed.pointer;
    Ok(format!(
        "{POINTER_FILE} names {}, and expires at {}\nkid: {}\npublic key (for \
         {BUNDLE_POINTER_KEY_FILE_SETTING}): {}",
        pointer.version,
        pointer.expires,
        renewed.kid,
        jwk_text(&renewed.public_key)
    ))
}

/// Signs a pointer to the version `latest.json` names, at `now` (seconds
/// since 1970), and writes it to `latest.jws`.
///
/// # Errors
/// `latest.json` or the version cannot be used; the key is the bundle
/// key, or not the one that signed the pointer that is there; that pointer
/// was signed later; signing or writing fails. Nothing is written then.
pub fn renew(options: &Options, signer: &dyn BundleSigner, now: u64) -> Result<Renewed, String> {
    let latest = read_at_most(&options.bundles.join(LATEST_FILE), MAX_LATEST_BYTES)
        .map_err(|e| format!("{e} (bundle build writes it)"))?;
    let latest = bundle::Latest::parse(&latest).map_err(|e| e.to_string())?;
    let version = read_version(&options.bundles, &latest.version)?;
    let manifest = &version.manifest;
    if bundle::issued_in_the_future(&manifest.issued, now) {
        return Err(format!(
            "version {} is issued in the future ({}): connectors refuse it",
            manifest.version, manifest.issued
        ));
    }
    let authority = &manifest.authority;
    check_signed_manifest(&version.jws, &version.manifest_bytes, authority)?;
    let public_key = signer.public_key()?;
    if Jws::parse(&version.jws).is_ok_and(|jws| jws.verify(&public_key).is_ok()) {
        return Err(
            "this is the bundle key: the pointer has a key of its own, as it may be online"
                .to_owned(),
        );
    }

    let pointer = Pointer::new(
        &manifest.version,
        &version.manifest_bytes,
        now,
        options.valid_days,
    )
    .map_err(|e| e.to_string())?;
    let unsigned = bundle::pointer_to_sign(&pointer).map_err(|e| e.to_string())?;
    let kid = bundle::pointer_kid(authority);
    let jws = signer.sign(&kid, &unsigned)?;
    // as a connector will
    let read = bundle::verify_pointer(&jws, &public_key, authority)
        .map_err(|e| format!("self-check failed: {e}"))?;
    if read != pointer {
        return Err("self-check failed: another pointer was signed".to_owned());
    }
    // last, as another renewal may have run since this one started
    check_pointer_before(&options.bundles, &pointer, &public_key, authority)?;
    replace_file(&options.bundles, POINTER_FILE, jws.as_bytes())?;
    Ok(Renewed {
        pointer,
        kid,
        public_key,
    })
}

/// `manifest.jws` is by the bundle key id of `authority`, over the
/// `manifest.json` beside it. Whether its signature verifies is not known
/// here.
fn check_signed_manifest(jws: &str, manifest: &[u8], authority: &str) -> Result<(), String> {
    bundle::signing_kid(jws, authority).map_err(|e| e.to_string())?;
    let signed = Jws::parse(jws).map_err(|e| e.to_string())?;
    if signed.payload() == manifest {
        Ok(())
    } else {
        Err("manifest.jws is not over the manifest.json beside it".to_owned())
    }
}

/// Whether `new` may take the place of the pointer that is there.
///
/// # Errors
/// - Another key signed it: connectors would refuse the new pointer until
///   the issuer lists the new key, so a mistake with the key must not
///   pass.
/// - It was signed later: connectors do not take a pointer signed before
///   the last one they took.
fn check_pointer_before(
    bundles: &Path,
    new: &Pointer,
    public_key: &Jwk,
    authority: &str,
) -> Result<(), String> {
    // none, or one that cannot be read: the new one takes its place
    let Ok(bytes) = read_at_most(&bundles.join(POINTER_FILE), MAX_POINTER_BYTES) else {
        return Ok(());
    };
    let jws = String::from_utf8_lossy(&bytes);
    match bundle::verify_pointer(&jws, public_key, authority) {
        // both times have the same fixed form, so their text compares as
        // time
        Ok(before) if before.issued > new.issued => Err(format!(
            "the {POINTER_FILE} that is there was signed later ({}) than this one ({}). If \
             another bundle renew ran meanwhile, run this again. Otherwise check the clock of \
             this machine; if the earlier clock was the wrong one, remove {POINTER_FILE} first",
            before.issued, new.issued
        )),
        Err(PointerError::Signature(Error::BadSignature)) => Err(format!(
            "another key signed the {POINTER_FILE} that is there. To change the pointer key: \
             renew in a copy of the folder without {POINTER_FILE}, then give the issuer that \
             folder and the new public key ({BUNDLE_POINTER_KEY_FILE_SETTING}) in one restart"
        )),
        Ok(_) | Err(_) => Ok(()),
    }
}
