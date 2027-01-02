// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The Gaia-X checks of the DCP verifier (ADR 0022; the module doc of
//! `auth/dcp.rs`, "Gaia-X compliance"): a
//! `gx:ParticipantComplianceCredential` from a trusted compliance service,
//! and the `gx:LegalPerson` credential it names by digest, issued and
//! signed by the caller.

use portitor_dcp::DidDocument;
use portitor_dcp::credential::Credential;
use portitor_dcp::gaiax::{
    COMPLIANCE_TYPE, LEGAL_PERSON_TYPE, compliant_credentials, digest_sri_of,
};
use portitor_dsp::policy::HeldCredential;

use super::{DcpVerifier, LEEWAY, VerifyError, check_status_count, held_as, refused};

impl DcpVerifier {
    /// Whether `credential` gets the Gaia-X checks of ADR 0022
    /// ([`DcpVerifier::check_gaiax`]) instead of the dataspace ones: a
    /// compliance or legal person credential whose issuer is not a
    /// trusted dataspace issuer (`PORTITOR_TRUSTED_ISSUERS`). A trusted
    /// issuer's `gx:LegalPerson` is about the caller like any other
    /// dataspace credential, so it is checked as before 0.8, holder
    /// binding included.
    pub(super) fn takes_gaiax_checks(&self, credential: &Credential) -> bool {
        let gaiax_type = is_gaiax_compliance(credential) || is_legal_person(credential);
        gaiax_type && !self.trusts_issuer_of(credential)
    }

    /// The Gaia-X credentials of one presentation (ADR 0022, module doc):
    /// each `gx:ParticipantComplianceCredential` must come from a trusted
    /// compliance service and name, by digest, a `gx:LegalPerson`
    /// credential of the same presentation that the caller issued and
    /// signed. Returns both kinds, checked: the compliance credentials
    /// first. Legal person credentials that no compliance credential
    /// names are skipped, without a fetch.
    pub(super) async fn check_gaiax(
        &self,
        caller: &str,
        holder: &DidDocument,
        credentials: &[Credential],
        now: u64,
    ) -> Result<Vec<HeldCredential>, VerifyError> {
        let mut compliance = self
            .check_compliance_credentials(caller, credentials, now)
            .await?;
        let mut verified = Vec::new();
        for checked in &compliance {
            verified.push(held_as(checked.credential, COMPLIANCE_TYPE));
        }
        let persons =
            self.check_named_legal_persons(caller, holder, credentials, &mut compliance, now)?;
        verified.extend(persons);
        // a compliance credential vouches for a legal person credential;
        // without it in the same presentation it says nothing about the
        // caller (ADR 0022, step 4)
        for checked in &compliance {
            if !checked.linked {
                let reason = format!(
                    "it names no {LEGAL_PERSON_TYPE} credential of its presentation (digestSRI)"
                );
                return Err(refused(caller, checked.credential, &reason));
            }
        }
        Ok(verified)
    }

    /// The compliance credentials of one presentation from trusted
    /// compliance services, each checked
    /// ([`DcpVerifier::check_compliance_credential`]), with the digests
    /// they name. None is linked yet. Those from other issuers are
    /// skipped.
    async fn check_compliance_credentials<'a>(
        &self,
        caller: &str,
        credentials: &'a [Credential],
        now: u64,
    ) -> Result<Vec<ComplianceCheck<'a>>, VerifyError> {
        let mut checked = Vec::new();
        for credential in credentials {
            if !is_gaiax_compliance(credential) || !self.takes_gaiax_checks(credential) {
                continue;
            }
            // Skipped, not refused, like any credential from an untrusted
            // issuer, and before its issuer's DID document is fetched. A
            // participant of another clearing house can still use offers
            // that need only a membership.
            if !self.gaiax_compliance_issuers.contains(&credential.issuer) {
                tracing::debug!(issuer = %credential.issuer, "gx:ParticipantComplianceCredential from an untrusted compliance service skipped");
                continue;
            }
            match self.check_compliance_credential(credential, now).await {
                Ok(()) => {}
                // the service's server is down: not the credential's fault
                Err(error) if error.is_temporary() => return Err(error),
                Err(error) => return Err(refused(caller, credential, error.reason())),
            }
            checked.push(ComplianceCheck::new(credential));
        }
        Ok(checked)
    }

    /// The legal person credentials of one presentation that a checked
    /// compliance credential names, each checked
    /// ([`check_legal_person`]), without a fetch. Marks the compliance
    /// credentials that name one as linked. The others are skipped.
    fn check_named_legal_persons(
        &self,
        caller: &str,
        holder: &DidDocument,
        credentials: &[Credential],
        compliance: &mut [ComplianceCheck<'_>],
        now: u64,
    ) -> Result<Vec<HeldCredential>, VerifyError> {
        let mut verified = Vec::new();
        for credential in credentials {
            if !is_legal_person(credential) || !self.takes_gaiax_checks(credential) {
                continue;
            }
            let digest = digest_sri_of(credential).map_err(|e| format!("credential: {e}"))?;
            if !link(compliance, &digest) {
                // like a credential from an untrusted issuer
                tracing::debug!(issuer = %credential.issuer, "gx:LegalPerson credential that no trusted compliance credential names skipped");
                continue;
            }
            if let Err(reason) = check_legal_person(caller, holder, credential, now) {
                return Err(refused(caller, credential, &reason));
            }
            verified.push(held_as(credential, LEGAL_PERSON_TYPE));
        }
        Ok(verified)
    }

    /// One Gaia-X compliance credential from a trusted compliance service
    /// (ADR 0022, steps 1 to 3): signed with that service's
    /// `assertionMethod` key; valid now by `validFrom` and `validUntil`
    /// only (the service writes its JWT times in milliseconds), and
    /// `validUntil` is required; its
    /// status, if it has one, as for any credential. The caller is not its
    /// subject, so there is no holder binding.
    async fn check_compliance_credential(
        &self,
        credential: &Credential,
        now: u64,
    ) -> Result<(), VerifyError> {
        // The JWT's `exp` is not read (milliseconds), so `validUntil` is
        // the only end. Without one the credential would never expire,
        // which a compliance service must not issue (ADR 0022, step 2).
        if credential.stated_validity().until.is_none() {
            return Err(VerifyError::from(
                "it has no validUntil (expirationDate in VC 1.1)",
            ));
        }
        check_status_count(credential)?;
        let issuer = self.resolver.resolve(&credential.issuer).await?;
        credential
            .verify_stated_dates(&issuer, now, LEEWAY)
            .map_err(|e| format!("credential from {}: {e}", credential.issuer))?;
        for entry in &credential.status {
            self.check_status(&credential.issuer, &issuer, entry, now)
                .await?;
        }
        Ok(())
    }
}

/// A checked Gaia-X compliance credential of a presentation.
struct ComplianceCheck<'a> {
    credential: &'a Credential,
    /// The `digestSRI` of each credential it names
    /// (`gx:compliantCredentials`).
    digests: Vec<String>,
    /// Whether the presentation holds a legal person credential with one
    /// of these digests.
    linked: bool,
}

impl<'a> ComplianceCheck<'a> {
    fn new(credential: &'a Credential) -> Self {
        let mut digests = Vec::new();
        for entry in compliant_credentials(credential) {
            digests.push(entry.digest_sri);
        }
        Self {
            credential,
            digests,
            linked: false,
        }
    }
}

/// Marks each compliance credential that names `digest` as linked.
/// Returns whether any does.
fn link(compliance: &mut [ComplianceCheck<'_>], digest: &str) -> bool {
    let mut named = false;
    for checked in compliance.iter_mut() {
        if checked.digests.iter().any(|listed| listed == digest) {
            checked.linked = true;
            named = true;
        }
    }
    named
}

/// Whether `credential` is a Gaia-X compliance credential
/// (`gx:ParticipantComplianceCredential`).
fn is_gaiax_compliance(credential: &Credential) -> bool {
    credential.has_type(COMPLIANCE_TYPE)
}

/// Whether `credential` is a Gaia-X legal person credential
/// (`gx:LegalPerson`).
fn is_legal_person(credential: &Credential) -> bool {
    credential.has_type(LEGAL_PERSON_TYPE)
}

/// One `gx:LegalPerson` credential that a trusted compliance credential
/// names (ADR 0022, step 4): issued by the caller and signed with the
/// caller's `assertionMethod` key (`holder` is the caller's DID
/// document), valid now. Its subject is not the caller's DID, so there is
/// no holder binding.
///
/// Its `credentialStatus` is not fetched. The caller issued it and
/// controls its status lists, so a status says nothing the caller could
/// not change, and fetching would only let the caller choose URLs that we
/// fetch. The compliance credential's own validity bounds it.
fn check_legal_person(
    caller: &str,
    holder: &DidDocument,
    credential: &Credential,
    now: u64,
) -> Result<(), String> {
    if credential.issuer != caller {
        return Err(format!(
            "its issuer {} is not the caller",
            credential.issuer
        ));
    }
    credential
        .verify(holder, now, LEEWAY)
        .map_err(|e| format!("credential from {}: {e}", credential.issuer))
}
