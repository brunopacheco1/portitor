// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Whether the version in use is still signed with the authority's current
//! bundle key (ADR 0043, decisions 9, 10 and 12), asked at each start and
//! each check, before anything else.
//!
//! After a change of the key the authority signs the versions it supports
//! again. One that the new key did not sign is **not trusted** any more:
//! the connector goes on checking with it, because no rules would be
//! worse, and says so. What cannot be read changes nothing.

use portitor_bundle::source::{BundleKey, BundleSource, BundleSourceError, Fetched, Signed};
use portitor_bundle::store::{BundleStore, InUse};
use portitor_dcp::bundle::{self, BundleError, SignatureRecheck};
use portitor_dcp::{DidDocument, Error, Jwk};

use super::record::{RecordedVersion, SharedBundleVersion};

/// What the check found out, for the run's summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Finding {
    /// The key is the one that verified the version: nothing was read.
    Unchanged,
    /// The authority's current key signed it: the record says so now.
    Verified,
    /// The current key did not sign it, for this reason.
    NotTrusted(String),
    /// It could not be found out, for this reason: tried again at the next
    /// check.
    NotChecked(String),
}

/// What the manifest of the recorded version says, as far as it is known.
/// The date comes from the manifest too: before 1.8 another manifest under
/// the same name could change the recorded date, and a false one of the
/// future would block every later version.
struct Content {
    in_use: InUse,
    manifest_sha256: Option<String>,
}

impl Content {
    fn of(fetched: &Fetched) -> Self {
        Self {
            in_use: InUse::of(&fetched.bundle),
            manifest_sha256: Some(fetched.manifest_sha256()),
        }
    }

    fn of_record(recorded: &RecordedVersion) -> Self {
        Self {
            in_use: recorded.in_use.clone(),
            manifest_sha256: recorded.manifest_sha256.clone(),
        }
    }
}

/// What [`TrustCheck::run`] works with: the ports of the harvester, and
/// the authority's DID.
pub(super) struct TrustCheck<'a> {
    pub(super) authority: &'a str,
    pub(super) source: &'a dyn BundleSource,
    pub(super) store: &'a dyn BundleStore,
    pub(super) shared: &'a dyn SharedBundleVersion,
}

impl TrustCheck<'_> {
    /// Checks `recorded`, just read from the database, against `document`,
    /// the authority's DID document read **after** it. Returns what the
    /// database records now, and what was found.
    pub(super) async fn run(
        &self,
        recorded: RecordedVersion,
        document: &DidDocument,
    ) -> (RecordedVersion, Finding) {
        let kid = bundle::bundle_kid(self.authority);
        let key = match bundle::key_from_document(document, &kid, self.authority) {
            Ok(key) => key,
            // the authority may be unable to read its own key: that never
            // means that it gave the key up (decision 9)
            Err(e) => return (recorded, Finding::NotChecked(e.to_string())),
        };
        let thumbprint = key.thumbprint();
        if recorded.key_thumbprint.as_ref() == Some(&thumbprint) && !recorded.is_not_trusted() {
            return (recorded, Finding::Unchanged);
        }
        let (finding, content) = self.check_signature(&recorded, document, key).await;
        let new = match finding {
            Finding::Verified => RecordedVersion {
                in_use: content.in_use,
                manifest_sha256: content.manifest_sha256,
                key_thumbprint: Some(thumbprint),
                refused_by_key: None,
            },
            Finding::NotTrusted(_) => RecordedVersion {
                refused_by_key: Some(thumbprint),
                ..recorded.clone()
            },
            Finding::Unchanged | Finding::NotChecked(_) => return (recorded, finding),
        };
        self.write(recorded, new, finding)
    }

    /// Asks whether `key` signed the recorded version, and gives what its
    /// manifest says.
    async fn check_signature(
        &self,
        recorded: &RecordedVersion,
        document: &DidDocument,
        key: &Jwk,
    ) -> (Finding, Content) {
        let version = recorded.version();
        // a copy of other content under the same name says nothing
        let kept = match self.store.load(version, self.authority) {
            Ok(kept) if recorded.has_manifest(&kept.manifest_sha256()) => Some(kept),
            Ok(_) | Err(_) => None,
        };
        let (content, sha256) = match (&recorded.manifest_sha256, &kept) {
            (Some(sha256), _) => (Content::of_record(recorded), sha256.clone()),
            (None, Some(kept)) => (Content::of(kept), kept.manifest_sha256()),
            // recorded before 1.8, and no copy here
            (None, None) => return self.fetch_unknown(recorded, document).await,
        };
        let recheck = |jws: &str| bundle::recheck_signature(jws, key, self.authority, &sha256);
        // the copy may have the new signature already
        if let Some(kept) = &kept
            && recheck(&kept.signed.jws) == SignatureRecheck::Verifies
        {
            return (Finding::Verified, content);
        }
        let finding = match self.source.signature(version).await {
            Ok(jws) => match recheck(&jws) {
                SignatureRecheck::Verifies => {
                    if let Some(kept) = kept {
                        self.renew_copy(kept, jws, key);
                    }
                    Finding::Verified
                }
                SignatureRecheck::DoesNotVerify(why) => Finding::NotTrusted(why),
                SignatureRecheck::CannotTell(why) => Finding::NotChecked(format!(
                    "the authority's bundle key changed, and manifest.jws of version {version} \
                     is no bundle signature: {why}"
                )),
            },
            // decision 12; without a thumbprint it is not known whether
            // the key changed, and a 404 alone says nothing
            Err(BundleSourceError::NotFound(why)) if recorded.key_thumbprint.is_some() => {
                Finding::NotTrusted(format!(
                    "the authority's bundle key changed, and it does not have this version any \
                     more: {why}"
                ))
            }
            Err(e) => Finding::NotChecked(format!(
                "the signature of version {version} cannot be checked with the authority's \
                 bundle key: {e}"
            )),
        };
        (finding, content)
    }

    /// As [`TrustCheck::check_signature`], for a version of which nothing
    /// but its name is known: fetched whole.
    async fn fetch_unknown(
        &self,
        recorded: &RecordedVersion,
        document: &DidDocument,
    ) -> (Finding, Content) {
        let unknown = Content::of_record(recorded);
        match self.source.fetch(recorded.version(), document, None).await {
            Ok(fetched) => (Finding::Verified, Content::of(&fetched)),
            Err(BundleSourceError::Invalid(BundleError::Signature(Error::BadSignature))) => {
                let why = "the authority's current bundle key did not sign it";
                (Finding::NotTrusted(why.to_owned()), unknown)
            }
            Err(e) => (Finding::NotChecked(e.to_string()), unknown),
        }
    }

    /// Puts the new signature and key into this container's copy. Best
    /// effort: the database says what is trusted, not the copy.
    fn renew_copy(&self, kept: Fetched, jws: String, key: &Jwk) {
        let renewed = Fetched {
            signed: Signed {
                manifest_bytes: kept.signed.manifest_bytes,
                jws,
            },
            key: BundleKey {
                kid: kept.key.kid,
                public_key_jwk: key.clone(),
            },
            bundle: kept.bundle,
        };
        if let Err(e) = self.store.keep(&renewed) {
            tracing::warn!(error = %e, "bundle: the new signature is not written to the cache");
        }
    }

    /// Writes `new`, unless another process changed the record since
    /// `seen` was read: what that one found counts.
    fn write(
        &self,
        seen: RecordedVersion,
        new: RecordedVersion,
        finding: Finding,
    ) -> (RecordedVersion, Finding) {
        if new == seen {
            return (seen, finding);
        }
        match self.shared.update_bundle_in_use(&seen, &new) {
            Ok(true) => (new, finding),
            Ok(false) => match self.shared.bundle_in_use() {
                Ok(Some(now)) => (now, Finding::Unchanged),
                Ok(None) => (seen, Finding::Unchanged),
                Err(e) => (seen, Finding::NotChecked(e.0)),
            },
            Err(e) => (seen, Finding::NotChecked(e.0)),
        }
    }
}
