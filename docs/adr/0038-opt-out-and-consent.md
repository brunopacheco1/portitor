<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0038: Opt-out and consent: one register of decisions by persons

- Status: **Proposed** (2026-12-03)
- Date: 2026-12-03
- Scope: research, no code in 1.7. Answers
  [TD-15](../RISKS_AND_TECHNICAL_DEBTS.md#td-15) (issue #128) and the
  consent part of [TD-69](../RISKS_AND_TECHNICAL_DEBTS.md#td-69)
  (issue #149). Code in 1.9, with the Simpl-Open tests, and only if a
  standard for asking such a register exists by then. Decision 7 says
  what is decided now and what waits.

## Context

A data holder may have to leave some persons' data out of what it
shares. Two cases, with opposite defaults:

- **EHDS secondary use.** Data is made available unless the person
  opted out.
- **Consent.** Data is made available only if the person agreed.

Today an agreement keeps working until it ends, whatever a person
decides later. DSP has no message to revise an agreement. The provider
can suspend or end a transfer (1.1 and 1.6), and a new scope needs a
new negotiation.

The maintainer's direction (2026-12-03): one mechanism, an opt-out
that also works as an opt-in. Opt-out for the EHDS; opt-in consent for
the cases the EHDS does not cover.

## What the sources say (checked 2026-12-03)

### EHDS: the right to opt out

[Regulation (EU) 2025/327](https://eur-lex.europa.eu/legal-content/EN/TXT/HTML/?uri=CELEX:32025R0327),
read on EUR-Lex.

- **Art. 71(1):** natural persons may "opt out at any time, and
  without providing any reason", from the processing of their personal
  electronic health data for secondary use. It "shall be reversible".
- **Art. 71(2):** each Member State provides the opt-out mechanism.
- **Art. 71(3):** after an opt-out, where a person's data "can be
  identified in a dataset", it is not made available under data
  permits (Art. 68) or health data requests (Art. 69) **approved after**
  the opt-out. Permits and requests approved before are not affected.
- **Art. 71(4) to (7):** a Member State may, by national law, let some
  public bodies get opted-out data, under conditions.
- **Art. 71(8):** a data holder that no longer needs to identify a
  person is "not obliged" to identify them only to apply an opt-out.
- **Art. 58(2):** where a Member State lets persons opt out through
  the health data access bodies, those bodies publish how and help.
- **Art. 105:** Chapter IV, which holds Art. 58 and Art. 71, applies
  from 26 March 2029.
- Recital 54 (on secondary use, around the Art. 71 right): persons
  "should have the possibility of reconsidering their choice at any
  time".

### GDPR: withdrawing consent

[Regulation (EU) 2016/679](https://eur-lex.europa.eu/legal-content/EN/TXT/HTML/?uri=CELEX:32016R0679),
**Art. 7(3)**: consent may be withdrawn "at any time"; withdrawal
"shall not affect the lawfulness of processing based on consent
before its withdrawal". So a withdrawal stops what comes after it.

### ISO/IEC TS 27560:2023 with DPV

[Consent Records and Receipts as per ISO/IEC TS 27560:2023 using DPV](https://w3c-cg.github.io/dpv/guides/consent-27560.html),
Final Community Group Report of 15 February 2026 (not a W3C standard).
ISO/IEC TS 27560 itself was not read; it is sold by ISO.

- 27560 defines "an information structure for consent record": the
  processing, the notices, the sources of data, and the events (given,
  withdrawn). "Specific guidance on implementation ... is not in the
  scope". A record "is not by itself sufficient to determine the
  validity of consent". It says nothing on how a record allows or stops
  processing: the guide never uses the word "enforce".
- DPV terms: `dpv:ConsentRecord`; `dpv:hasConsentStatus`. States valid
  for processing: `dpv:ConsentGiven`, `dpv:RenewedConsentGiven`. Not
  valid: `dpv:ConsentUnknown`, `dpv:ConsentRequested`,
  `dpv:ConsentRequestDeferred`, `dpv:ConsentRefused`,
  `dpv:ConsentWithdrawn`, `dpv:ConsentExpired`, `dpv:ConsentTerminated`,
  `dpv:ConsentInvalidated`. Also `dpv:hasDataSubject`, `dpv:hasPurpose`,
  `dpv:hasLegalBasis`, `dpv:isIndicationTime`.
- Section 8.3.6: the lawful basis of a consent record "would always be
  consent"; the field "enables extensions of the record to other legal
  bases ... in the future". So an opt-out is **not** a 27560 record
  today.
- [DPV 2.2](https://github.com/w3c-cg/dpv/blob/689d32c0f7c571d32f7f8635ae548fcc1c3ff695/2.2/dpv/dpv.ttl)
  has `dpv:OptingOutFromProcess`, `dpv:OptingInToProcess` and
  `dpv:ObjectingToProcess` (how an entity is involved in a process),
  and statuses such as `dpv:PublicInterestObjected`. Its
  [EHDS extension](https://github.com/w3c-cg/dpv/blob/689d32c0f7c571d32f7f8635ae548fcc1c3ff695/2.2/legal/eu/ehds/eu-ehds.ttl)
  (`https://w3id.org/dpv/legal/eu/ehds#`) has data categories,
  purposes and roles, and no term for the Art. 71 opt-out.

### DSP and ODRL

- DSP (tag `2025-1-err2`,
  [contract.negotiation.protocol.md](https://github.com/eclipse-dataspace-protocol-base/DataspaceProtocol/blob/d7d810b276f5f5710ff7a53bff630e2845cc0105/specifications/negotiation/contract.negotiation.protocol.md)):
  "Terminal states are final"; events "are not intended for propagation
  of an Agreement state" after a terminal state. No message revises an
  agreement; "A new Contract Negotiation MAY be initiated". The issues
  were searched for "amend", "revise" and "revocation": none.
- ODRL 2.2 ([`ODRL22.ttl`](https://github.com/w3c/poe/blob/a2ba47f1fbde57267bebdbb7116500d0cf6b8efd/vocab/ODRL22.ttl)):
  `obtainConsent`, "To obtain verifiable consent to perform the
  requested action", meant as a duty, with the parties
  `consentingParty` and `consentedParty`. No term for an opt-out, and
  nothing about the persons inside a dataset. A policy binds the two
  participants of an agreement, not the persons the data is about.
  Portitor does not enforce duties
  ([TD-12](../RISKS_AND_TECHNICAL_DEBTS.md#td-12)).
- HealthDCAT-AP release 8 (the shapes in
  `examples/bundle/healthdcat-ap-r8/`, `restricted-shapes.ttl`) has
  `dpv:hasLegalBasis` on a dataset. So a dataset can say its legal
  basis.

### Simpl-Open

- [Development status](https://simpl-programme.ec.europa.eu/documentation/development-status):
  "Policy management, contract management and consent management are
  planned for Q4."
- [Innsbruck 5.0 items](https://simpl-programme.ec.europa.eu/development/development-status/simpl-open-roadmap-items-innsbruck-5.0):
  "Consent extensions to onboarding" ("Manage consent, account
  deletion, data anonymisation, and auditability") and "Auditing". No
  status, no interface, no standard named.

So: a record format exists (27560 with DPV) for consent only; no
standard says how a connector asks a register or applies it; the EHDS
leaves the opt-out mechanism to each Member State.

## Options

- **A. Nothing in the connector.** The data holder filters its data
  itself. The provider ends transfers by hand (1.1, 1.6).
- **B. Opt-out and opt-in as ODRL terms.** Rejected: ODRL has no such
  term, and a policy speaks of participants, not of the persons in the
  data.
- **C. The connector keeps the register.** Rejected: person-level
  health decisions inside a connector, which never sees persons in the
  data it moves (ADR 0013: the data plane passes the source's body as
  it is).
- **D. One register at the data holder; the connector asks it at the
  steps it controls and tells the source which agreement it serves.**
  Recommended below.

## Decision (recommended)

1. **One register of decisions by persons, kept by the data holder**
   (or by the national mechanism it uses, Art. 71(2) and 58(2)). Two
   kinds of entries:
   - an **opt-out**: this person's data must not be used for this
     scope, from this time;
   - an **opt-in grant**: this person's data may be used for this
     scope, from this time, until withdrawn.

   The scope is a purpose (a DPV purpose IRI, as the 1.4 `purpose`
   constraint uses) and may name datasets and recipients.
2. **The default comes from the legal basis of the dataset**
   (`dpv:hasLegalBasis`):
   - EHDS secondary use: **included unless opted out**. An opt-out
     counts for permits and requests approved after it (Art. 71(3)).
     Data shared under an earlier permit is not affected.
   - Any other basis: **excluded unless opted in**. A withdrawal
     counts from its time (GDPR Art. 7(3)), so it stops the next
     transfer and, where the connector can tell, a running one.
3. **Records follow DPV and 27560.** An opt-in grant is a
   `dpv:ConsentRecord`; only `dpv:ConsentGiven` and
   `dpv:RenewedConsentGiven` count. An opt-out uses the same fields
   (`dpv:hasDataSubject`, `dpv:hasPurpose`, `dpv:isIndicationTime`)
   with `dpv:OptingOutFromProcess` and the EHDS legal basis. This is
   the "extension to other legal bases" the guide expects; it is not a
   27560 record today, and the ADR says so wherever it is used.
4. **What the data holder does.** It removes the persons the register
   excludes from what its source returns. Only the source knows which
   persons are in the data. Art. 71(8) applies: no re-identification
   just for this.
5. **What the connector does**, as provider:
   - before a transfer starts, it asks the register, through a port,
     whether the agreement may still be served at all (for example a
     dataset of one person, or a grant withdrawn for every person in
     it), and refuses if not;
   - it tells the source which agreement it serves (agreement id,
     legal basis, purpose, and the permit id when there is one), so the
     source can apply the register and the Art. 71(3) date. Today the
     data plane sends a plain `GET` with nothing
     ([ADR 0013](0013-transfer-and-data-plane.md)); Data Plane
     Signaling lets a data plane fetch the agreement from the control
     plane, which covers this in 1.12;
   - while a transfer runs, it asks again at the 1.1 re-check interval
     and cuts the flow when the answer is "no longer", as for a
     revoked membership ([ADR 0027](0027-push-transfers-and-object-storage.md),
     section 7);
   - it writes an audit line with the register's answer, never a
     person's identifier.
6. **What stays as it is.** Data already sent cannot be taken back
   (ADR 0027, section 5). An agreement is never revised: the provider
   ends it, and a new scope is a new negotiation (DSP). The provider
   can suspend or end any transfer by hand (1.1 and 1.6).
7. **Decided now, and what waits.**
   - Now (on paper): the model of decisions 1 to 6; the register stays
     out of the connector; DPV and 27560 for records.
   - Waits for 1.9: the register's interface, and so all code. Code
     only if a standard for asking a register exists by then (27560 is
     a record format, the EHDS mechanism is national, Simpl-Open's is
     planned with no interface). If none exists, 1.9 writes DEPLOYING
     guidance for decision 4 only, and the port waits.
   - Not urgent: the EHDS opt-out applies from 26 March 2029
     (Art. 105).

## Consequences

- No person-level data enters Portitor.
- A data holder's source must filter by itself; Portitor cannot check
  that it does. DEPLOYING says so.
- Telling the source which agreement it serves is a change to ADR
  0013's plain `GET`; it needs its own decision in the code pull
  request (which header or parameter, and what the source may log).
- TD-15 and the consent part of TD-69 stay open until 1.9; the 1.9 ADR
  on mutual TLS and the gateway (TD-69) is separate.

## Not verified

- ISO/IEC TS 27560:2023 itself (sold by ISO): only the DPV guide was
  read.
- How a Member State builds its opt-out register (Art. 71(2)): none
  was looked up.
- Simpl-Open's consent management, beyond the two roadmap pages.

## Sources

All read on 2026-12-03, at the versions or commits in the links above.
The DSP version as in
[ARCHITECTURE, "Specification versions"](../ARCHITECTURE.md#specification-versions).
Scenarios this applies to:
[hdab-intermediary](../../scenarios/hdab-intermediary/README.md)
(a permit through the HDAB, and a direct agreement with a lab) and
[data-permits](../../scenarios/data-permits/README.md) (permits
checked by the holder).
