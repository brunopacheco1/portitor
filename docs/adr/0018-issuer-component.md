<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0018: Issuer component (`portitor-issuer`)

- Status: **Accepted** (2026-11-14, by the maintainer)
- Date: 2026-11-14
- Scope: release 0.6. Builds on ADR 0003 (three images; the issuer is
  the third), ADR 0004 (hexagonal architecture), ADR 0007 (outbox) and
  ADR 0015 (identity component, profiles, keys).
- Decisions already taken by the maintainer (2026-11-14, 0.6 plan): the
  issuer issues only to participants the authority registered; credential
  types are defined in a configuration file; both DCP profiles are
  issued; the schema and vocabulary bundle (ADR 0005) moves to 0.7.

## Context

Until 0.5 a test-only tool (`test-issuer`, ADR 0015) signs credentials
for the demos and the EDC test. A dataspace authority needs a real
issuer: one that holders can ask for credentials over DCP, and that can
revoke them.

DCP v1.0.1, section 6 (Credential Issuance Protocol), defines what an
issuer serves under its `IssuerService` endpoint (found in the issuer's
DID document):

| API | Method and path | Section |
|---|---|---|
| Issuer metadata | `GET /metadata` | 6.7 |
| Credential request | `POST /credentials`, answers `201 Created` with a `Location` | 6.4 |
| Request status | `GET /requests/{issuerPid}`, a `CredentialStatus` | 6.8 |

The issuer then delivers the credentials to the holder's Storage API
(`CredentialMessage`, section 6.5), and may tell a holder that
credentials are waiting (`CredentialOfferMessage`, section 6.6).

What the DCP TCK v1.2.1 (`issuance.issuer` package, 41 mandatory tests)
checks, read from its sources:

- Every request carries a self-issued ID token, checked like any DCP
  token (signature, `aud`, `exp`, `iat`, `nbf`, `iss` = `sub`, `jti` not
  used before, `kid` resolves, the DID resolves).
- The TCK reads the metadata and asks for every credential whose profile
  is `vc11-sl2021/jwt`.
- The delivery is one `CredentialMessage` for the whole request, sent
  with a self-issued token of the issuer that carries the holder's access
  token (the `token` claim of the request's token), and the credentials
  verify against the issuer's key.
- An unknown credential id must never end `ISSUED`; a repeated
  `holderPid` must not issue twice; a status request from another holder
  gets nothing.
- The holder is the TCK itself, with its own DID. So the issuer must be
  told in advance that this DID may receive a credential.

The W3C Bitstring Status List (Recommendation) says the uncompressed
bitstring "MUST be at least 16KB in size" (131,072 entries), and its
credential type is `BitstringStatusListCredential`.

## Decision

### What `portitor-issuer` does in 0.6

| Function | Where | Notes |
|---|---|---|
| DID document | public port | did:web, one P-256 key, an `IssuerService` service entry. |
| Issuer metadata | public port | One `CredentialObject` per configured credential definition, ids stable across restarts. |
| Credential request and status | public port | As DCP 6.4 and 6.8. A request is `RECEIVED`, then `ISSUED` or `REJECTED`, never back. |
| Delivery | outbox | `CredentialMessage` to the holder's Storage API, found in the holder's DID document. Retries with back-off, as ADR 0007 does for DSP messages. |
| Status list | public port | One `BitstringStatusListCredential` per profile, 131,072 entries, purpose `revocation`, signed, served at a stable URL. |
| Participants | management port | The authority registers each participant: DID plus claims (for example `role: provider`). Delete removes the registration; issued credentials stay valid until revoked. |
| Offers | management port | Send a `CredentialOfferMessage` to a registered participant's credential service. |
| Revocation | management port | Revoke one issued credential: its bit is set, the list is signed again. Revocation cannot be undone (W3C purpose `revocation`). |

### Who gets a credential

- A request from a DID that is not registered ends `REJECTED`
  (changed: see "Amended during the 0.6 review" below).
- A request for an id that is not in the metadata ends `REJECTED` (the
  TCK allows a synchronous 4xx too; the issuer answers 400 when the body
  itself is wrong, and `REJECTED` otherwise, so the decision is always
  visible in the status).
- A second request with the same `holderPid` from the same holder is
  refused with 409 and issues nothing.
- Approval queues and "present another credential first" (DIF
  Presentation Exchange `issuancePolicy`) are not in 0.6. Both can be
  added behind the same decision port later.

### Credential definitions

A JSON file (`PORTITOR_ISSUER_CREDENTIALS_FILE`) lists what the issuer
can issue:

Note, 2026-11-20: `PORTITOR_ISSUER_CREDENTIALS_FILE` was renamed in 0.13
to `PORTITOR_ISSUER_CREDENTIAL_DEFINITIONS_FILE`.

```json
[
  {
    "id": "membership-vc11",
    "credentialType": "MembershipCredential",
    "credentialSchema": "https://example.com/membership-credential-schema.json",
    "profile": "vc11-sl2021/jwt",
    "validityDays": 365,
    "claims": ["role"]
  }
]
```

(`credentialSchema` is required from 0.12; see "Amended in 0.12" below.)

`claims` names the participant claims copied into `credentialSubject`
(next to `id`, the holder's DID). A definition whose claim a participant
does not have is still issued, without that claim. The file is checked at
start: unknown profile, duplicate id or empty type stop the issuer.

### Keys and trust

- One P-256 key (`ES256`) in a PEM file mounted read-only, as in ADR 0015.
  The issuer key signs every credential and status list of the dataspace:
  it is the root of trust. DEPLOYING explains backup, and that the issuer
  never runs on the same host as a participant's connector.
- Key rotation, HSM and Vault are later work, as for the identity
  component.

### Storage

SQLite, one replica per file (ADR 0006): participants, requests and
their status, issued credentials (id, holder, definition, status list
index, dates; not the signed JWT), the status list bits, and the outbox.

### Code layout

- `portitor-dcp` (domain): building and signing credentials and status
  list credentials for both profiles moves here from the `test-issuer`
  example; the issuance messages (`CredentialRequestMessage`,
  `CredentialStatus`) are added.
- Checking a caller's self-issued token at the HTTP edge is shared by
  `portitor-identity` and `portitor-issuer` in `portitor-runtime`, so it
  is written once.
- `portitor-issuer`: new binary crate and image, with HTTP and SQLite
  adapters, two ports (public, and management with an API key), like the
  identity component.
- The `test-issuer` example is removed once the demos and the EDC test
  use `portitor-issuer`.

## Consequences

- The release pipeline builds, signs and attests a third image.
- The DCP TCK issuer tests run in CI against `portitor-issuer`.
- Demos and the EDC interop test run an issuer instead of writing static
  files. The deployment order becomes issuer (once per dataspace), then
  identity, then connector, per participant.
- `portitor-identity` gains the holder side: ask an issuer for
  credentials (management API) and accept their delivery for that
  request (ADR 0015 already accepts deliveries for pending requests).
- Signing the ADR 0005 shape bundle is not decided here; it is decided
  with ADR 0005 in 0.7.

## Amended in 0.11: retired keys (2026-11-17)

As for the identity (ADR 0015, "Amended in 0.11: retired keys";
[TD-05](../RISKS_AND_TECHNICAL_DEBTS.md#td-05)), replacing "Key rotation
is later work" above:

- `PORTITOR_ISSUER_RETIRED_KEY_FILES`: comma-separated paths of PEM
  files, each holding one P-256 public key. Each retired key gets its
  own verification method (`<did>#<thumbprint>`) in `assertionMethod`
  and `capabilityInvocation`, after the current key. So the credentials
  and status lists the old key signed keep verifying until they expire
  or the key is removed from the list. A retired key never signs: the
  status lists are signed again with the current key at start.
- The start fails for a private key, a key that is not P-256, the
  current key, a key given twice, or the bundle key.
- The bundle key stays one key, apart from this list; its rotation is
  under ROADMAP "Later".

## Amended during the 0.6 review (2026-11-14)

The engineering review of release 0.6 found that some behaviour decided
above lets one party harm the others. These changes replace the text
above where they differ:

| Behaviour | Was | Now | Why |
|---|---|---|---|
| A caller that is not a registered participant | its request is stored and ends `REJECTED` | `401` on `POST /credentials` and `GET /requests/{issuerPid}`, checked on the token's `sub` before its DID is resolved; nothing is stored or fetched | Before, any valid self-issued token made the issuer fetch a DID document from a host the caller chose, fill the in-memory used-token-id cache (100,000 entries) and add rows that are never removed. DCP v1.0.1, 6.4: the Issuer Service "MAY respond with `401 Not Authorized` if the request is unauthorized". The DCP TCK expects a 4xx for both cases where a non-registered DID calls (a status request from another holder, an unresolvable subject) |
| A participant deleted after its request was taken | — | the waiting request ends `REJECTED`; its later calls get `401` | follows from the row above |
| How many credentials a participant may get | no limit | at most `PORTITOR_ISSUER_MAX_ACTIVE_PER_HOLDER` (default 10) credentials of one definition that are neither revoked nor expired; a request beyond it ends `REJECTED` | One registered participant could otherwise fill a status list (131,072 positions) and stop issuance for everyone. Checked in the same transaction that issues, so two requests at once cannot both pass. *Amended in 1.6 by [ADR 0033](0033-key-custody-with-openbao.md#signing-outside-database-transactions): checked when the positions are reserved and again in the transaction that writes the credentials* |
| Status list positions | handed out in order, taken before the request was issued (a rejected or failed request used them up) | a random free position, chosen in the transaction that issues; a request that is not issued uses none | W3C Bitstring Status List v1.0, `statusListIndex`: "implementations SHOULD assign indexes randomly", so a position tells nothing about when or to whom a credential was issued |
| Delivery retries | every failure retried for about 8 hours | no answer, the holder's DID or credential service not found, and HTTP 401, 408, 429 and 5xx are retried as before; any other 4xx (400, 403, 404, ...) ends the delivery `FAILED` at once | A 4xx says the holder will not take this message (DCP 6.5: "HTTP 2xx OR HTTP 4xx Client Error"); retrying it for hours only delays the `FAILED` the operator must act on. In turn a holder answers 2xx to a message with an `issuerPid` it already stored, so a lost answer does not end `FAILED` (agreed with the holder side, `portitor-identity`) |
| A decision that failed (for example a store error) | stays `RECEIVED` until the next start | decided again on the outbox's next round (at most a minute) | so a passing error does not leave a request waiting until a restart |
| Revoking a credential that is revoked already | `204`, nothing else | `204`, and the list is signed again; signing is one at a time | If signing failed after the revocation was stored, repeating the call now publishes it; two revocations at once can no longer publish a list without one of them |

## Amended in 0.12: the metadata passes the DCP schema (2026-11-18)

The review of 2026-11-18 (finding C1,
[TD-33](../RISKS_AND_TECHNICAL_DEBTS.md#td-33)) found that the issuer
metadata left out `credentialSchema` and `offerReason`. DCP v1.0.1,
section 6.7.1: "Every `CredentialObject` in the `credentialsSupported`
array MUST contain all OPTIONAL properties", and
`issuer-metadata-schema.json` requires `credentialType`,
`credentialSchema`, `offerReason`, `bindingMethods` and `profile`. The
maintainer decided (2026-11-18):

- **`credentialSchema` is a new required field of each entry in the
  definitions file**: the URL of the schema of the credential's
  `credentialSubject` (section 6.6.2). Eclipse EDC IdentityHub
  1.0.0-RC7 takes it the same way from the credential definition
  (`jsonSchemaUrl`, `DcpIssuerMetadataServiceImpl`). The issuer checks
  at start that it is an absolute `http://` or `https://` URL with a
  host, and does not start without it. It only publishes the URL: it
  does not fetch the schema and does not check credentials against it
  ([TD-14](../RISKS_AND_TECHNICAL_DEBTS.md#td-14) stays). This breaks
  definitions files written for 0.11 (DEPLOYING, "From 0.11 to 0.12").
- **`offerReason` is `reissue` in the metadata**, for every credential.
  The metadata is not an offer, so no reason really applies, but the
  property is required. DCP names two values, `reissue` and
  `proof-key-revocation` (section 6.6.2: "Valid values MAY include").
  `reissue` is what the specification's metadata example has and what
  EDC IdentityHub sends, for the same reason
  (`DcpIssuerMetadataServiceImpl`).
- **Offers** (`POST /v1/offers`) use the same credential objects, so
  they now carry `credentialSchema` too. Their `offerReason` is still
  the one given in the management call, or none:
  `credential-offer-message-schema.json` requires only `id` and `type`.
  The `reissue` of the metadata is not copied into an offer.
- **`issuancePolicy` is still left out.** The sentence of 6.7.1 covers
  it, but the JSON schema does not require it, and a policy would say
  that a presentation is needed before issuance, which is not so
  (TD-14). EDC IdentityHub sends a presentation definition that holds
  only an `id`.
- Tests check the issuer's own metadata answer and its offers against
  the DCP schemas (`crates/portitor-issuer/tests/issuer.rs`).
