<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0036: Who calls the data plane, and with which credentials

- Status: **Proposed** (2026-12-03)
- Date: 2026-12-03
- Scope: research, no code in 1.7. Answers
  [TD-02](../RISKS_AND_TECHNICAL_DEBTS.md#td-02) (issue #126). Code in
  1.12, with the separate data plane
  ([ADR 0028](0028-separate-pluggable-data-plane.md), steps 2 to 4) and
  token renewal ([ADR 0037](0037-token-renewal.md)), because both use
  the same signed token. About the **participant** only:
  [ADR 0025](0025-users-and-roles.md), decision 3, already decided that
  the provider's data plane does not identify persons in 1.x.

## Context

A consumer gets data from the provider's `/data/{flowId}` with the
bearer token of the transfer's data address
([ADR 0013](0013-transfer-and-data-plane.md)). Whoever holds the token
gets the data until the token ends (`PORTITOR_DATA_TOKEN_SECONDS`,
default one hour) or the transfer ends. Since 1.1 the provider also
checks again, on each request and while a download runs, the
`MembershipCredential` the consumer showed when it asked for the
transfer ([ADR 0027](0027-push-transfers-and-object-storage.md),
section 7). The caller itself shows nothing but the token.

The question: should the caller also prove, on the data plane, that it
is the participant the agreement names, and how?

## What the sources say (checked 2026-12-03)

| Source | What it says |
|---|---|
| DSP, Transfer Process (tag `2025-1-err2`, [transfer.process.protocol.md](https://github.com/eclipse-dataspace-protocol-base/DataspaceProtocol/blob/d7d810b276f5f5710ff7a53bff630e2845cc0105/specifications/transfer/transfer.process.protocol.md)) | `authorization` is "An opaque authorization token that clients MAY present"; `authType` "MAY be `bearer`". Nothing else is asked of the caller |
| Data Plane Signaling, tag `v1.0-RC4` ([signaling.md](https://github.com/eclipse-dataplane-signaling/dataplane-signaling/blob/91640d43c39fa93e89eef096e7cc230eab5acdb7/specifications/signaling.md)), "Data Address" | The same `authorization` and `authType` pair. The start message gives the data plane `counterPartyId` and the verified `claims` of the consumer. A data plane "MAY request" the agreement from the control plane (`GET /transfers/:dataFlowId/agreement`) |
| DCP, tag `v1.0.1` ([base.protocol.md](https://github.com/eclipse-dataspace-dcp/decentralized-claims-protocol/blob/27175bc63ba47c13bae37dd4a158e1a1cb50af82/specifications/base.protocol.md)), "Self-Issued ID Tokens" | `iss` and `sub` "MUST be equal" to the participant's DID; `aud` is the verifier's DID; `jti`, `exp` and `iat` are required. It "MAY contain an access token as a `token` claim" |
| [Tractus-X Refresh Token Grant Profile](https://github.com/eclipse-tractusx/tractusx-profiles/blob/48aa6c4e5c6cc8c098dc185ed860c17bf351fe17/tx/refresh/refresh.token.grant.profile.md), 3.1 and 3.2 | Only on the **refresh** request, the client sends a JWT with `kid` in its DID document, `iss` = `sub` = its DID, and a `token` claim with the access token. The provider resolves the DID, checks the signature and compares the DID with the one the refresh token is bound to. Data requests stay bearer |
| Tractus-X EDC ([`DataPlaneTokenRefreshServiceImpl`](https://github.com/eclipse-tractusx/tractusx-edc/blob/270b58fbf8fe8516c605e79f37758ec3fd896b05/edc-extensions/dataplane/dataplane-token-refresh/token-refresh-core/src/main/java/org/eclipse/tractusx/edc/dataplane/tokenrefresh/core/DataPlaneTokenRefreshServiceImpl.java)) | The refresh JWT must have `iss` = `sub`, `aud` (present, value not checked), `token`, `jti`, `exp` and `iat`; `iss` must be the DID the data address was issued to (`AuthTokenAudienceRule`) |
| Data Plane Signaling profiles, draft, not tagged ([token-renewal.md](https://github.com/eclipse-dataplane-signaling/profiles/blob/cec9098523cdb1e955d848aa299e6b0d26bb57bb/specifications/profiles/token-renewal.md), [access-token-claims.md](https://github.com/eclipse-dataplane-signaling/profiles/blob/cec9098523cdb1e955d848aa299e6b0d26bb57bb/specifications/profiles/access-token-claims.md)) | Token Renewal takes over the Tractus-X proof and adds that its `aud` "is set to the provider's `DID`". Access Token Claims (optional) describes an access token whose `sub` "MUST equal the `counterPartyId`" of the start message, with `aud`, `exp`, `dataFlowId`; the consumer "MUST treat the access token as an opaque string". Data requests stay bearer |
| Eclipse Siglet `v0.1.7` ([docs/siglet.md](https://github.com/eclipse-dataplane-core/siglet/blob/cc44d09e5eab3f9be0cc610e7cf7902d7fe792c8/docs/siglet.md)) | EDC's token data plane issues a JWT access token with `sub` = the consumer's DID and `aud` = the provider's DID. It is a bearer token, checked offline with the JWKS or online at `/tokens/verify`, which also knows ended flows. The consumer proves its DID only when it refreshes |
| [RFC 9449](https://www.rfc-editor.org/rfc/rfc9449.html) (DPoP), 4.2 | A per-request proof (`typ` `dpop+jwt`, `htm`, `htu`, `jti`, `iat`, `ath`) whose header carries the public key itself (`jwk`), not a key id in a DID document |
| [ADR 0017](0017-simpl-open.md) | Simpl-Open's Tier 2 uses mutual x509 TLS at its gateway. Decision 1: no x509/mTLS profile inside Portitor; Portitor joins behind the participant's Tier 2 gateway |
| [ADR 0026](0026-tls-termination.md) | TLS ends at the operator's reverse proxy |

No specification or profile, and neither EDC, Tractus-X EDC nor
Siglet, asks for a proof of the participant's key on each data request.

## Options

### A. Bearer token, with the 1.1 re-check (today)

- Works with every DSP client: EDC, the DSP TCK, `curl`.
- A leaked token works until it ends, the transfer ends, or the
  consumer's membership is revoked (1.1 re-check).
- Nothing proves the caller holds the DID key.

### B. A DID-signed proof on each request

Each data request carries, beside the bearer token, a DCP self-issued
ID token: `iss` = `sub` = the consumer's DID, `aud` = the provider's
DID, `token` = the data token, signed with a key of the DID document.
The same shape as the Tractus-X refresh client.

- A stolen data token alone is useless.
- No specification defines it for data requests. An EDC or Tractus-X
  consumer does not send it, so a provider that requires it breaks
  interoperability ([ADR 0011](0011-interoperability-targets.md)).
- The consumer's application does not hold the DID key; it would need
  a signed token from the participant's STS for each request or each
  few minutes.
- A DID resolution and a signature check on each request (the DID
  document is cached, as for DSP calls).

### C. Mutual TLS

The caller is identified by its client certificate.

- Simpl-Open's Tier 2 does this, at its gateway, with certificates of
  the governance authority, not DIDs.
- ADR 0017 (decision 1) and ADR 0026 keep x509 and TLS out of
  Portitor. A gateway in front of `/data` can do it without Portitor
  knowing. Whether Portitor helps such a gateway is the 1.9 ADR on
  [TD-69](../RISKS_AND_TECHNICAL_DEBTS.md#td-69).

### D. A presentation or a DCP token with credentials on each request

The 1.1 re-check already reads the consumer's membership again; asking
for a new presentation on each request adds a credential service call
per request and no specification asks for it. Not followed further.

## Decision (recommended)

1. **Data requests keep the bearer token** (option A). It is what DSP,
   Data Plane Signaling, EDC, Tractus-X EDC and Siglet do. The 1.1
   membership re-check on each request and while a download runs stays.
2. **The participant proves its DID key when it renews the token**
   (option B, but only on renewal, as Tractus-X does;
   [ADR 0037](0037-token-renewal.md)). The proof is a DCP self-issued
   ID token: `iss` = `sub` = the consumer's DID, `aud` = the provider's
   DID, `token` = the current data token, `jti`, `exp`, `iat`. The
   provider checks it as DCP's "Validating Self-Issued ID Tokens", and
   that `iss` is the flow's consumer (`counterPartyId`). With a short
   data token, a leaked token works only until its `expiresIn`, and a
   leaked refresh token alone does nothing.
3. **What is checked when**:
   - transfer start: the agreement's policy with fresh credentials
     ([ADR 0019](0019-credential-constraints.md)), as today;
   - each data request and while a download runs: the kept memberships
     (1.1), as today;
   - each renewal: the DID proof, the kept memberships, and the
     agreement's `dateTime` constraints (new).
4. **No per-request DID proof in 1.x.** If a data space Portitor joins
   publishes a profile for it, a new ADR adds it as an option per
   dataset, never as the default.
5. **No mutual TLS in Portitor** (ADR 0017, decision 1, stays). A
   participant that needs it puts its gateway in front of `/data`; the
   1.9 ADR on TD-69 decides what Portitor does for that gateway.
6. **Where the check runs in 1.12.** The renewal endpoint is part of
   the data plane, as in Tractus-X EDC and Siglet. The built-in data
   plane checks the proof itself with `portitor-dcp` and the DID
   resolver of `portitor-runtime`, bound to the `counterPartyId` of the
   Data Plane Signaling start message. It asks the control plane for
   the memberships through its `AccessGate` port, as today, and does
   not depend on `portitor-connector`.

## Consequences

- No change for consumers that do not renew: the bearer token works as
  in 1.0.
- The consumer's identity signs the proof: its STS already puts a given
  `token` into the `token` claim (`crates/portitor-identity/src/sts.rs`),
  so no new STS feature is needed.
- The data plane gets DID resolution (a new dependency on
  `portitor-dcp` and the resolver in `portitor-runtime`). CI still
  checks it does not depend on the connector.
- Several replicas ([ADR 0029](0029-several-replicas.md)): the `jti` of
  a proof goes into the `used_token` table of ADR 0029, as for DSP
  calls, so a replay to a second replica is refused.
- TD-02 can close when 1.12 ships ADR 0037 with decision 2.

## Not verified

- Whether Siglet's refresh endpoint checks `aud`, and against which
  value: its docs say the consumer sends the flow id as `aud`; DCP and
  the Token Renewal profile say the provider's DID. To test in the 1.12
  interop run; the provider may have to accept both.
- Whether the access token should follow the Access Token Claims
  profile (a JWT naming the consumer). STABILITY allows it, since the
  token is opaque; it is a 1.12 choice with ADR 0028, step 2.
- What a gateway in front of `/data` passes on about the client
  certificate (1.9, with the Simpl-Open tests).

## Sources

All read on 2026-12-03, at the commits in the links above.

- DSP 2025-1 (`2025-1-err2`), DCP `v1.0.1` and Data Plane Signaling
  `v1.0-RC4`: versions as in
  [ARCHITECTURE, "Specification versions"](../ARCHITECTURE.md#specification-versions).
- Tractus-X Refresh Token Grant Profile, commit `48aa6c4`.
- Data Plane Signaling profiles, commit `cec9098`.
- Tractus-X EDC, commit `270b58f`: the refresh service and
  `AuthTokenAudienceRule`.
- Eclipse Siglet: `docs/siglet.md` on `main`, commit `cc44d09`
  (latest tag `v0.1.7`).
- RFC 9449.
