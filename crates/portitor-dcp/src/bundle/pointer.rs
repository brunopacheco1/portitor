// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The signed pointer to the newest bundle, `latest.jws` (ADR 0043,
//! decisions 1 to 5): a compact JWS that names a version, the SHA-256 of
//! its `manifest.json`, when the pointer was signed and when it expires.
//! An authority renews it, so a connector notices when someone holds a
//! newer version back. It is the *timestamp* role of TUF.
//!
//! It has a key of its own, `<authority>#bundle-pointer-key`, which may be
//! online. That key must not be able to sign anything else, so it is
//! listed under `verificationMethod` only, and refused with any
//! verification relationship ([`pointer_key_from_document`]).
//!
//! The payload's JSON Schema is `docs/schemas/bundle-pointer.schema.json`.
//! Pure code: no file, network or clock; the time is an argument.

use serde::{Deserialize, Serialize};

use super::{MAX_CLOCK_SKEW_SECONDS, check_version, issued_is_valid, sha256_hex};
use crate::{Alg, DidDocument, Error, Jwk, Jws, SigningKey, Unsigned};

/// The file of the signed pointer, beside `latest.json` at the root of a
/// folder of bundles.
pub const POINTER_FILE: &str = "latest.jws";

/// The `typ` header of a pointer, so that neither a bundle signature nor a
/// token can pass as a pointer, nor the other way round.
pub const POINTER_JWS_TYPE: &str = "portitor-bundle-pointer+jws";

/// The fragment of the pointer key's id in the authority's DID document
/// (`<authority DID>#bundle-pointer-key`).
pub const POINTER_KEY_FRAGMENT: &str = "bundle-pointer-key";

/// The largest `latest.jws` read or written, in bytes.
pub const MAX_POINTER_BYTES: usize = 4 * 1024;

/// The longest life of a pointer, in days (maintainer, 2026-12-22).
pub const MAX_POINTER_DAYS: u32 = 90;

const SECONDS_PER_DAY: i64 = 86_400;

/// Why a pointer cannot be written or is not taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PointerError {
    /// The JWS cannot be read, or its signature does not verify.
    #[error("{POINTER_FILE}: {0}")]
    Signature(#[from] Error),
    /// Another algorithm than ES256, or another `typ` than
    /// [`POINTER_JWS_TYPE`].
    #[error("{POINTER_FILE}: not an ES256 JWS of type {POINTER_JWS_TYPE}")]
    WrongKind,
    /// The `kid` is not the authority's pointer key.
    #[error("{POINTER_FILE}: key {kid:?} is not the pointer key {expected}")]
    WrongSigner {
        /// The `kid` of the JWS (empty if there is none).
        kid: String,
        /// The id it must have.
        expected: String,
    },
    /// The payload breaks a rule: the text says which.
    #[error("{POINTER_FILE}: {0}")]
    Invalid(String),
    /// It was signed later than now, by more than clocks may differ.
    #[error("{POINTER_FILE}: signed in the future ({issued})")]
    FromTheFuture {
        /// When it says it was signed.
        issued: String,
    },
}

/// The payload of `latest.jws`.
///
/// A field this version does not know is ignored, unlike in the manifest:
/// a later version may add one, and connectors of this version must still
/// take the pointer. It is safe, as the signature covers it. The writer
/// writes only these four.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pointer {
    /// The newest version; the name of its folder.
    pub version: String,
    /// The SHA-256 of that version's `manifest.json`, 64 lowercase
    /// hexadecimal digits.
    pub manifest_sha256: String,
    /// When the pointer was signed, in the manifest's form
    /// ([`issued_is_valid`]).
    pub issued: String,
    /// When it expires, in the same form.
    pub expires: String,
}

/// Whether a pointer may still be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Validity {
    /// Its `expires` has not passed.
    Current,
    /// Its `expires` has passed: the bundle is stale, never refused
    /// (ADR 0043, decision 6).
    Expired,
}

impl Pointer {
    /// A pointer to `version`, whose `manifest.json` is `manifest_bytes`,
    /// signed at `now` (seconds since 1970) and valid for `valid_days`.
    ///
    /// # Errors
    /// A version that [`check_version`] refuses, or a life that is not 1
    /// to [`MAX_POINTER_DAYS`] days.
    pub fn new(
        version: &str,
        manifest_bytes: &[u8],
        now: u64,
        valid_days: u32,
    ) -> Result<Self, PointerError> {
        let life = u64::from(valid_days) * SECONDS_PER_DAY.unsigned_abs();
        let pointer = Self {
            version: version.to_owned(),
            manifest_sha256: sha256_hex(manifest_bytes),
            issued: portitor_time::xsd_date_time(now),
            expires: portitor_time::xsd_date_time(now.saturating_add(life)),
        };
        pointer.check()?;
        Ok(pointer)
    }

    /// Reads and checks the payload of a pointer.
    ///
    /// # Errors
    /// Not this JSON object, or a rule of [`Pointer::check`] is broken.
    pub fn parse(payload: &[u8]) -> Result<Self, PointerError> {
        let pointer: Self = serde_json::from_slice(payload)
            .map_err(|e| PointerError::Invalid(format!("cannot be read: {e}")))?;
        pointer.check()?;
        Ok(pointer)
    }

    /// Checks what the JSON type does not: the version, the digest's form,
    /// both times, and a life of at most [`MAX_POINTER_DAYS`] days.
    ///
    /// # Errors
    /// The first rule that is broken.
    pub fn check(&self) -> Result<(), PointerError> {
        check_version(&self.version).map_err(|e| PointerError::Invalid(e.to_string()))?;
        let is_digit = |c: char| matches!(c, '0'..='9' | 'a'..='f');
        if self.manifest_sha256.len() != 64 || !self.manifest_sha256.chars().all(is_digit) {
            return Err(PointerError::Invalid(
                "manifestSha256 must be 64 lowercase hexadecimal digits".to_owned(),
            ));
        }
        let life = self.life_seconds()?;
        if life <= 0 {
            return Err(PointerError::Invalid(
                "expires must be after issued".to_owned(),
            ));
        }
        if life > i64::from(MAX_POINTER_DAYS) * SECONDS_PER_DAY {
            return Err(PointerError::Invalid(format!(
                "expires must be at most {MAX_POINTER_DAYS} days after issued"
            )));
        }
        Ok(())
    }

    /// How long the pointer is valid, in seconds.
    ///
    /// # Errors
    /// Its times cannot be read.
    pub fn life_seconds(&self) -> Result<i64, PointerError> {
        Ok(seconds("expires", &self.expires)? - seconds("issued", &self.issued)?)
    }

    /// Whether the pointer may be used at `now` (seconds since 1970).
    /// Clocks may differ by [`MAX_CLOCK_SKEW_SECONDS`].
    ///
    /// # Errors
    /// It was signed in the future, or its times cannot be read.
    pub fn validity(&self, now: u64) -> Result<Validity, PointerError> {
        let now = i64::try_from(now).unwrap_or(i64::MAX);
        if seconds("issued", &self.issued)? > now.saturating_add(MAX_CLOCK_SKEW_SECONDS) {
            return Err(PointerError::FromTheFuture {
                issued: self.issued.clone(),
            });
        }
        if now > seconds("expires", &self.expires)?.saturating_add(MAX_CLOCK_SKEW_SECONDS) {
            return Ok(Validity::Expired);
        }
        Ok(Validity::Current)
    }
}

/// The time `text` of the field `name`, in seconds since 1970.
fn seconds(name: &str, text: &str) -> Result<i64, PointerError> {
    let time = if issued_is_valid(text) {
        portitor_time::timestamp_seconds(text)
    } else {
        None
    };
    time.ok_or_else(|| {
        PointerError::Invalid(format!(
            "{name} must be a time in UTC, YYYY-MM-DDThh:mm:ssZ"
        ))
    })
}

/// The id of the pointer key of `authority`:
/// `<authority>#bundle-pointer-key`.
#[must_use]
pub fn pointer_kid(authority: &str) -> String {
    format!("{authority}#{POINTER_KEY_FRAGMENT}")
}

/// What the pointer key signs for `pointer`: a JWS with `typ`
/// [`POINTER_JWS_TYPE`]. The signer adds `alg: ES256` and the `kid`
/// ([`pointer_kid`]). The key may be in a PEM file ([`sign_pointer`]) or in
/// a key store such as `OpenBao`.
///
/// # Errors
/// The pointer breaks a rule of [`Pointer::check`].
pub fn pointer_to_sign(pointer: &Pointer) -> Result<Unsigned, PointerError> {
    pointer.check()?;
    Ok(Unsigned::new(POINTER_JWS_TYPE, pointer)?)
}

/// Signs `pointer` with `key`, the pointer key of `authority` in a PEM
/// file: the content of `latest.jws`.
///
/// # Errors
/// As [`pointer_to_sign`], or signing fails.
pub fn sign_pointer(
    pointer: &Pointer,
    key: &SigningKey,
    authority: &str,
) -> Result<String, PointerError> {
    let unsigned = pointer_to_sign(pointer)?;
    Ok(key.sign_unsigned(&pointer_kid(authority), &unsigned)?)
}

/// Reads `latest.jws`: an ES256 JWS of type [`POINTER_JWS_TYPE`] by the
/// pointer key of `authority`, verified with `key`
/// ([`pointer_key_from_document`]), whose payload is a valid [`Pointer`].
/// The caller still checks the time ([`Pointer::validity`]), and that it is
/// not older than the last one it took.
///
/// # Errors
/// The first check that fails.
pub fn verify_pointer(jws: &str, key: &Jwk, authority: &str) -> Result<Pointer, PointerError> {
    if jws.len() > MAX_POINTER_BYTES {
        return Err(PointerError::Invalid(format!(
            "larger than {MAX_POINTER_BYTES} bytes"
        )));
    }
    let parsed = Jws::parse(jws)?;
    if parsed.typ() != Some(POINTER_JWS_TYPE) || parsed.alg() != Alg::ES256 {
        return Err(PointerError::WrongKind);
    }
    let kid = parsed.kid().unwrap_or_default();
    let expected = pointer_kid(authority);
    if kid != expected {
        return Err(PointerError::WrongSigner {
            kid: kid.to_owned(),
            expected,
        });
    }
    parsed.verify(key)?;
    Pointer::parse(parsed.payload())
}

/// What an authority's DID document says about its pointer key.
///
/// The difference between the first two matters (ADR 0043, decision 3):
/// without the key the authority uses no pointer, and a connector follows
/// `latest.json`, which is not signed. A key that is there but not usable
/// is a fault, and must never look like that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointerKey<'d> {
    /// Nothing in the document names the key: the authority uses no
    /// pointer.
    NotListed,
    /// The key is named, but must not be used: the text says why. A
    /// pointer is required and cannot be checked.
    Refused(String),
    /// The key that verifies `latest.jws`.
    Usable(&'d Jwk),
}

/// The pointer key in the DID document of `authority`: found by its exact
/// id, listed once under `verificationMethod`, a P-256 key, with no
/// verification relationship. The same key must not be listed a second
/// time either, under another id in `verificationMethod`,
/// `assertionMethod`, `authentication` or `capabilityInvocation`. (Of
/// `keyAgreement` and `capabilityDelegation` only the ids are read; a key
/// there signs no credential.)
///
/// Why no relationship: the authority's DID also signs credentials, and a
/// verifier accepts any key under `assertionMethod`. The pointer key may
/// be online, so it must not be able to sign one.
#[must_use]
pub fn pointer_key_from_document<'d>(document: &'d DidDocument, authority: &str) -> PointerKey<'d> {
    let refused = |why: &str| PointerKey::Refused(why.to_owned());
    if document.id != authority {
        return PointerKey::Refused(format!("the DID document is for {}", document.id));
    }
    let kid = pointer_kid(authority);
    // an id with the pointer key's fragment and another DID in front (the
    // authority's in another spelling, or an old one) is a mistake in a
    // document written by hand: not the key, and not "no pointer"
    let fragment = format!("#{POINTER_KEY_FRAGMENT}");
    let is_misplaced = |id: &str| id.ends_with(&fragment) && id != fragment && id != kid;
    if document.all_key_ids().into_iter().any(is_misplaced) {
        return refused("its id is under another DID");
    }
    if document.has_relationship(&kid) {
        return refused("it has a verification relationship");
    }
    let mut named = document.methods_named(&kid).into_iter();
    let method = match (named.next(), named.next()) {
        (None, _) => return PointerKey::NotListed,
        (Some(method), None) => method,
        (Some(_), Some(_)) => return refused("it is listed more than once"),
    };
    let key = &method.public_key_jwk;
    if !matches!(key, Jwk::EC { crv, .. } if crv == "P-256") {
        return refused("it is not a P-256 key");
    }
    let uses = document
        .all_methods()
        .filter(|other| other.public_key_jwk == *key)
        .count();
    if uses > 1 {
        return refused("the same key is listed under another id");
    }
    PointerKey::Usable(key)
}

#[cfg(test)]
#[path = "pointer_tests.rs"]
mod tests;
