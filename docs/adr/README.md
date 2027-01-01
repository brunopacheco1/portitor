<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# Architecture decision records

Each ADR records one decision: the context, the options and what was
chosen ([ADR 0001](0001-record-architecture-decisions.md)). An accepted
ADR is a record. It is not rewritten; a later decision is added as a
dated note or amendment, or as a new ADR. So an ADR may name a release
number or a setting that changed since. For the system as it is now,
read [ARCHITECTURE](../ARCHITECTURE.md).

The status in this table is copied from each file. Change it there
first, then here.

| ADR | Title | Status | Decision in one line |
|---|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Accepted | Significant decisions are written as ADRs in `docs/adr/` |
| [0002](0002-technology-stack.md) | Technology stack (spike) | Accepted (2026-11-11) | Rust, after a bake-off measured against Java on Quarkus native |
| [0003](0003-component-split.md) | Component split (modules and images) | Accepted (2026-11-11) | One mono repo; three images (connector, identity, issuer), split by who runs them and which keys they hold (later also the console, ADR 0035, and the registry, ADR 0042) |
| [0004](0004-hexagonal-architecture.md) | Hexagonal architecture (ports and adapters) | Accepted | Pure domain crates with no I/O; everything external is a port (trait) with an adapter |
| [0005](0005-schema-and-vocabulary-registry.md) | Schema and vocabulary registry | Accepted (2026-11-15) | The authority signs a bundle of SHACL shapes, vocabularies and contexts; connectors pull and verify it and check datasets and messages with Portitor's own SHACL Core subset |
| [0006](0006-negotiation-storage.md) | Negotiation storage | Accepted (2026-11-12) | A SQLite file behind the `NegotiationStore` port, one process per file; PostgreSQL later on the same port (since 1.3: ADR 0029) |
| [0007](0007-outbox-and-proof-of-delivery.md) | Save each message before sending it (outbox), and proof of delivery | Accepted (2026-11-12) | A message is saved with the state change that caused it, then sent; the state moves when the partner acknowledges or proves it has the message |
| [0008](0008-project-name.md) | Project name: Portitor | Accepted | The project, crates, images and settings are named Portitor |
| [0009](0009-minimal-odrl-policies.md) | Minimal ODRL policies | Accepted (2026-11-12) | One constraint type, `dateTime`; anything not understood fails closed; policies are read strictly (amended in 1.4: `purpose`, a term of the agreement) |
| [0010](0010-licence.md) | Licence | Accepted (2026-11-11) | Apache-2.0 only, SPDX headers checked by REUSE, no contributor agreement |
| [0011](0011-interoperability-targets.md) | Interoperability targets | Accepted (2026-11-11) | Eclipse EDC and Simpl-Open are the reference counterparts; Gaia-X is in scope; interoperability is tested in CI |
| [0012](0012-openssf-baseline.md) | OpenSSF Baseline level | Accepted (2026-11-11) | OpenSSF Baseline level 1, with the Best Practices badge and Scorecard tracked |
| [0013](0013-transfer-and-data-plane.md) | Transfer process and the built-in data plane | Accepted (2026-11-13) | Provider transfers with HTTP pull only, a built-in data plane behind the Data Plane Signaling ports, a short-lived bearer token per flow |
| [0014](0014-transfers-as-consumer.md) | Transfers as consumer | Accepted (2026-11-13) | The consumer requests transfers only under its own finalized agreements and keeps the data address for the operator; it has no data plane |
| [0015](0015-dcp-identity-component.md) | DCP identity component (`portitor-identity`) | Accepted (2026-11-13) | The participant's wallet as its own image: DID document, STS, presentation and storage APIs, both DCP profiles |
| [0016](0016-dsp-caller-authentication.md) | DSP caller authentication with DCP | Accepted (2026-11-13) | Every DSP request needs a DCP token and a `MembershipCredential` from a trusted issuer; each process is bound to the DID that started it (amended in 1.4: the block on internal addresses; cheap token checks before the caller's DID is resolved; amended in 1.8 by [0045](0045-one-presentation-query-per-request.md), and by [0042](0042-dataspace-registry.md): the block covers providers too) |
| [0017](0017-simpl-open.md) | Joining a Simpl-Open data space | Accepted (2026-11-21) | No x509/mTLS profile in Portitor; join behind the participant's Simpl Tier 2 gateway, with a gateway adapter accepted in principle and reviewed again before it is built; tested in 1.7 against `connector-be` and a locally run governance authority |
| [0018](0018-issuer-component.md) | Issuer component (`portitor-issuer`) | Accepted (2026-11-14) | One issuer per data space, run by its authority: DCP issuance to registered participants, status lists, its own image |
| [0019](0019-credential-constraints.md) | Credential constraints in ODRL policies | Accepted (2026-11-14) | A left operand `<CredentialType>.<claim path>`, as EDC does; checked at negotiation and again at transfer start (amended in 1.4: access policies per dataset, trusted issuers by type, negative operators; amended in 1.8 by [0045](0045-one-presentation-query-per-request.md)) |
| [0020](0020-dataset-harvest.md) | Datasets are harvested into a read copy | Accepted (2026-11-15) | Datasets and their policies live at a source outside the connector; each is checked on its own and a bad one never stops the connector |
| [0021](0021-gaia-x-onboarding.md) | Gaia-X onboarding in the identity component | Accepted (2026-11-15) | The identity publishes the X.509 chain of its key, signs its Gaia-X credentials, and gets and renews the compliance credential over the clearing house's REST API |
| [0022](0022-gaia-x-compliance-in-policies.md) | Gaia-X compliance in policies | Accepted (2026-11-15) | A compliance credential counts only from a trusted compliance service and only with the caller's own legal person credential it names by digest |
| [0023](0023-observability.md) | Health checks, traces and metrics | Accepted (2026-11-16) | EDC's health check paths on the management port; OpenTelemetry over OTLP/HTTP, off unless an endpoint is set; no trace context across participants |
| [0024](0024-several-data-spaces.md) | A provider in several data spaces | Accepted (2026-11-20) | For 1.0, one connector per data space; data space profiles in one connector after 1.0 |
| [0025](0025-users-and-roles.md) | Users and roles | Accepted (2026-11-20) | 1.0 stays system to system and users stop at the organisation's reverse proxy; identity provider tokens on the management APIs in 1.5 |
| [0026](0026-tls-termination.md) | TLS ends at the operator's reverse proxy | Accepted (2026-11-20) | The services speak plain HTTP; the operator ends TLS at a proxy and keeps the management ports private |
| [0027](0027-push-transfers-and-object-storage.md) | Push transfers, object storage and revoking access | Accepted (2026-11-24) | Push by the Data Plane Signaling HTTP profile into a receiving route of the consumer; provider data may sit in its own object storage behind `/data`; suspend and terminate cut running downloads; no storage keys cross between participants |
| [0028](0028-separate-pluggable-data-plane.md) | A separate, pluggable data plane over Data Plane Signaling | Accepted (2026-11-25) | Operators register their own data planes over DPS; the built-in data plane becomes one of them, linked in by default and also an optional image |
| [0029](0029-several-replicas.md) | Several replicas on one PostgreSQL database | Accepted (2026-11-26) | Several containers of each image share one PostgreSQL database and coordinate through it (leases, compare-and-swap, reads per request); SQLite deprecated in 1.3, removed in 2.0 (notes in 1.4: no copy tool; the identity's status check) |
| [0031](0031-agreements-that-depend-on-an-upstream-agreement.md) | Agreements that depend on an upstream agreement | Accepted (2026-12-01) | No specification or product links two agreements; the HDAB's offer stays inside its agreement by hand, the gap is R-39 |
| [0032](0032-negotiating-on-a-data-users-behalf.md) | Negotiating on a data user's behalf | Accepted (2026-12-01) | No specification or product lets one participant negotiate for another; ADR 0013 stays (the assignee is the caller), the gap is R-51 |
| [0033](0033-key-custody-with-openbao.md) | Key custody with OpenBao | Accepted (2026-12-02) | Optional OpenBao transit adapter of the signer port beside the PEM file; every live key version is listed, a new version signs only after a delay read from OpenBao, so verifiers with a cached DID document see no gap |
| [0034](0034-access-tokens-on-the-management-apis.md) | Access tokens on the management APIs | Accepted (2026-12-04); decision 1 superseded in part by [0039](0039-management-api-key-deprecated.md) (the API key) | The three management APIs also take an OAuth 2.0 access token (RFC 9068) of the participant's identity provider, with EDC's settings and scopes; `management-api:edrs:read` for the data address; 403 for a missing scope; an audit line per write, refusal and data address read |
| [0035](0035-operator-console.md) | Operator console | Accepted (2026-12-04) | A fourth image, `portitor-console`: plain HTML and JavaScript served by a pinned nginx behind oauth2-proxy as Backend for Frontend (RFC 10017); each person acts with their own access token and scopes, nginx holds no key |
| [0036](0036-who-calls-the-data-plane.md) | Who calls the data plane, and with which credentials | Proposed (2026-12-03) | Data requests keep the bearer token and the 1.1 membership re-check; the consumer proves its DID key with a DCP self-issued token when it renews the token; no per-request proof and no mutual TLS in Portitor; code in 1.12 |
| [0037](0037-token-renewal.md) | Renewing the data token | Proposed (2026-12-03) | The Tractus-X refresh token grant, as Data Plane Signaling's Token Renewal profile took it over; the old refresh token retires when the new one is used; code in 1.12 with ADR 0036 |
| [0038](0038-opt-out-and-consent.md) | Opt-out and consent: one register of decisions by persons | Proposed (2026-12-03) | One register at the data holder: EHDS data included unless opted out, other bases excluded unless opted in; records in DPV and 27560; the source filters persons, the connector checks at start and while running; code in 1.9 only if a standard exists |
| [0039](0039-management-api-key-deprecated.md) | The management API key is deprecated | Accepted (2026-12-04) | `PORTITOR_MANAGEMENT_API_KEY_FILE` keeps working in 1.x and each component warns at start when it is set; access tokens (ADR 0034) replace it, the client credentials grant for systems; removed in 2.0 |
| [0040](0040-ehds-dataset-descriptions.md) | Dataset descriptions with the EHDS minimum metadata | Accepted (2026-12-22) | The 27 elements of Implementing Regulation (EU) 2026/2098 mapped to HealthDCAT-AP release 9; a shape of our own in the demo bundle requires 16 of them, and personal data for non-public datasets; the EU validator in a release test, once it runs release 9; sending descriptions to the HDAB stays outside Portitor |
| [0041](0041-harvest-json-ld-from-a-file-or-url.md) | Harvest datasets as JSON-LD from a file or a URL | Accepted (2026-12-22) | A DSP `Catalog` with the DSP context alone, from `PORTITOR_DATASETS_FILE` or the new `PORTITOR_DATASETS_URL`; an incomplete or empty answer changes nothing; with a URL, a list of allowed data sources is required; the old file form keeps working |
| [0042](0042-dataspace-registry.md) | A dataspace registry that lists the members' DSP catalogs | Accepted (2026-12-22; corrected 2027-01-01) | One DSP catalog with a nested catalog per listed member (its DID and DSP address), read by members only; its own optional image, `portitor-registry`, run by the authority; members from a file; no copy of the datasets and no search in 1.8; a consumer finds a provider there and negotiates with it directly; the block on internal addresses, when on, covers calls to providers |
| [0043](0043-bundle-expiry-and-key-rotation.md) | Bundle expiry and bundle key rotation | Accepted (2026-12-22) | A signed, expiring `latest.jws` beside `latest.json` (TUF's timestamp role), with its own key that may be online; optional for the authority; an expired pointer makes the bundle stale, not refused; the bundle key rotates under the same `kid` and the supported versions are signed again; names and open cases settled on 2027-01-01 |
| [0044](0044-data-quality-and-utility-label.md) | The data quality and utility label waits for HealthDCAT-AP | Accepted (2026-12-22) | No label field in 1.8; `dqv:hasQualityAnnotation` (HealthDCAT-AP release 9) passes through to the holder's label document; structured scores wait for HealthDCAT-AP and the adopted act ([spike](../spikes/1.8-data-quality-and-utility-label.md)) |
| [0045](0045-one-presentation-query-per-request.md) | One presentation query per DSP request | Accepted (2026-12-22) | The middleware checks only the token; the credentials, membership included, are queried once with the request's scopes after the message is read (EDC's order); no route can skip the membership; closes R-52 |

Number 0030 was a withdrawn draft that never reached `main`; it is not
used.

## Adding an ADR

Use the next number and the layout of ADR 0001, start with
`Status: Proposed`, and add a row here in the same pull request. Which
document versions the Gaia-X ADRs were written against, and what is
checked today, is in
[ARCHITECTURE, "Specification versions"](../ARCHITECTURE.md#specification-versions).
