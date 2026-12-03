<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0037: Renewing the data token

- Status: **Proposed** (2026-12-03)
- Date: 2026-12-03
- Scope: research, no code in 1.7. Answers the renewal half of
  [TD-10](../RISKS_AND_TECHNICAL_DEBTS.md#td-10) (issue #146). Code in
  1.12 with [ADR 0036](0036-who-calls-the-data-plane.md) (TD-02),
  because both use the same DID-signed token, and with the separate data
  plane ([ADR 0028](0028-separate-pluggable-data-plane.md)). Partial
  transfers (byte ranges, a push that resumes) stay in TD-10 for 1.12
  and are not decided here. Adds to
  [ADR 0013](0013-transfer-and-data-plane.md), which says the token "is
  not renewed": renewal comes from a profile beside DSP, not from a DSP
  message.

## Context

The data token of a pull works for `PORTITOR_DATA_TOKEN_SECONDS`
(default one hour) after the start
([ADR 0013](0013-transfer-and-data-plane.md)). A download still running
when the token ends is not cut, but a new request with the old token
gets 401 ([BENCHMARKS](../BENCHMARKS.md), "Data plane"). A consumer
that needs the data longer asks for a new transfer. A start again by
the consumer keeps the same token
([ADR 0014](0014-transfers-as-consumer.md)).

A short token limits how long a leaked token is of use. Without
renewal, a short token also stops honest consumers. The maintainer
asked (2026-12-03) to follow the Tractus-X Refresh Token Grant Profile
and to define no format of our own.

## What the sources say (checked 2026-12-03)

| Source | What it says |
|---|---|
| DSP, Transfer Process (tag `2025-1-err2`, [transfer.process.protocol.md](https://github.com/eclipse-dataspace-protocol-base/DataspaceProtocol/blob/d7d810b276f5f5710ff7a53bff630e2845cc0105/specifications/transfer/transfer.process.protocol.md)) | No message renews a token. The data address carries an opaque `authorization` and an `authType` |
| Data Plane Signaling, tag `v1.0-RC4` ([signaling.md](https://github.com/eclipse-dataplane-signaling/dataplane-signaling/blob/91640d43c39fa93e89eef096e7cc230eab5acdb7/specifications/signaling.md)) | Data plane endpoints: prepare, start, started, suspend, resume, terminate, completed, status. Control plane endpoints: prepared, started, completed, errored, agreement. No message renews a token; the words "refresh" and "renew" do not appear |
| [Tractus-X Refresh Token Grant Profile](https://github.com/eclipse-tractusx/tractusx-profiles/blob/48aa6c4e5c6cc8c098dc185ed860c17bf351fe17/tx/refresh/refresh.token.grant.profile.md) (last changed 2025-01-08) | Adds to the data address, under `https://w3id.org/tractusx/auth`: `refreshToken` (optional, opaque), `expiresIn` (required with `refreshToken`), `refreshEndpoint` (optional; if absent, the data address `endpoint`); `refreshTokenType` reserved. The OAuth 2 `refresh_token` grant; the client authenticates with `Authorization: Bearer <JWT>`: `kid` in its DID document, `iss` = `sub` = its DID, `token` = the access token. The provider checks the signature and that the DID is the one the refresh token is bound to |
| Data Plane Signaling **Token Renewal profile** ([token-renewal.md](https://github.com/eclipse-dataplane-signaling/profiles/blob/cec9098523cdb1e955d848aa299e6b0d26bb57bb/specifications/profiles/token-renewal.md), [schema](https://github.com/eclipse-dataplane-signaling/profiles/blob/cec9098523cdb1e955d848aa299e6b0d26bb57bb/specifications/profiles/schemas/token-renewal/data-address-schema.json)); draft, not tagged, last changed 2026-09-25; published after [issue 48](https://github.com/eclipse-dataplane-signaling/dataplane-signaling/issues/48) and [pull request 113](https://github.com/eclipse-dataplane-signaling/dataplane-signaling/pull/113) | The Tractus-X profile taken over by Data Plane Signaling, nearly word for word. Differences: the property names are plain (`refreshToken`, `expiresIn`, `refreshEndpoint`), with no namespace; the proof's `aud` "is set to the provider's `DID`"; the refresh token "MUST be constrained" to the consumer's DCP identity (Tractus-X: SHOULD); refresh requests "MUST be sent over TLS/HTTPS". Its schema allows only the `endpointType` values `https://w3id.org/dspace-sig/profile/http-pull` and `-push` and an `https://` endpoint |
| Data Plane Signaling **Access Token Claims profile** ([access-token-claims.md](https://github.com/eclipse-dataplane-signaling/profiles/blob/cec9098523cdb1e955d848aa299e6b0d26bb57bb/specifications/profiles/access-token-claims.md)), same draft | Optional. If the access token follows it, `expiresIn` "MUST be consistent with" its `exp`, and a renewed token carries the same claims |
| [RFC 6749](https://www.rfc-editor.org/rfc/rfc6749.html), section 6 | `grant_type=refresh_token` and `refresh_token` go "in the HTTP request entity-body", form-encoded. The server "MAY issue a new refresh token" and "MAY revoke the old refresh token after issuing a new refresh token to the client" |
| Tractus-X EDC decision record [2024-03-05, token refresh](https://github.com/eclipse-tractusx/tractusx-edc/blob/270b58fbf8fe8516c605e79f37758ec3fd896b05/docs/development/decision-records/2024-03-05_token_refresh/README.md) | Tractus-X EDC implements the Tractus-X profile on the provider's data plane: an expiring access token with `expiresIn`, a refresh token bound to the consumer's DID, an optional `refreshEndpoint`, a public OAuth2 refresh API. If a refresh fails a check, both tokens are invalidated |
| Tractus-X EDC decision record [2026-08-10, retire refresh tokens on acknowledgement](https://github.com/eclipse-tractusx/tractusx-edc/blob/270b58fbf8fe8516c605e79f37758ec3fd896b05/docs/development/decision-records/2026-08-10-refresh-token-retire-on-acknowledgement/README.md) | Seen in production: a refresh answered by a proxy with 504 leaves the consumer with the old refresh token, and every later refresh gets 401. Now the old refresh token stays valid until the consumer presents the new one; presenting the old one again returns the current refresh token without rotating. At most two refresh tokens live per flow. The proof must carry `exp` |
| Tractus-X EDC, [`TokenRefreshApiController`](https://github.com/eclipse-tractusx/tractusx-edc/blob/270b58fbf8fe8516c605e79f37758ec3fd896b05/edc-extensions/dataplane/dataplane-token-refresh/token-refresh-api/src/main/java/org/eclipse/tractusx/edc/dataplane/tokenrefresh/api/v1/TokenRefreshApiController.java) | `POST /token`; reads `grant_type` and `refresh_token` from the **query**, as both profiles' examples do |
| Eclipse Siglet `v0.1.7` ([docs/siglet.md](https://github.com/eclipse-dataplane-core/siglet/blob/cc44d09e5eab3f9be0cc610e7cf7902d7fe792c8/docs/siglet.md), [refresh handler](https://github.com/eclipse-dataplane-core/siglet/blob/00efeee64e8ae4fbfede79e96e6edbd37a8c6e20/siglet/src/handler/refresh/mod.rs)) | EDC's token data plane does renewal on both sides with the plain names: the provider adds `refreshToken`, `expiresIn`, `refreshEndpoint`; the consumer side keeps the tokens and renews them before they expire, with a lock across instances. It sends and reads the parameters in the form **body**. Its docs say its proof has `aud` = the flow id |
| EDC decision record [2026-04-09, EDR cache deprecation](https://github.com/eclipse-edc/Connector/blob/4517e75356a71e0ea6246361cdc3dd9f33e79b5f/docs/developer/decision-records/2026-04-09-edr-cache-deprecation/README.md) | EDC deprecates its management API's cache of data addresses: with Data Plane Signaling, managing them and their life "will be shifted to the data plane" |

So DSP and the Data Plane Signaling core define no renewal, but Data
Plane Signaling's draft profiles now hold the Tractus-X profile as its
own Token Renewal profile.

## Options

- **A. No renewal** (today). The consumer asks for a new transfer.
  Simple, but a short token stops long uses, and each new transfer is a
  full DSP exchange and a policy check.
- **B. The Tractus-X profile, as Data Plane Signaling took it over.**
  One grant, one proof, used by Tractus-X EDC since 2024 and by Siglet.
  Portitor's STS can already make the proof (ADR 0036).
- **C. A format of our own.** Rejected by the maintainer: no other
  connector would understand it (ARCHITECTURE principle 1).

## Decision (recommended)

Option B. The Tractus-X profile in the form of the Data Plane Signaling
Token Renewal profile, with Tractus-X EDC's rule for rotation.

1. **Provider, data address.** When renewal is on (a setting named in
   the code pull request), the data address of a pull gets
   `refreshToken`, `expiresIn` and `refreshEndpoint`, with the plain
   names of the Data Plane Signaling profile. The access token stays
   opaque ([STABILITY](../STABILITY.md)).
2. **Provider, refresh endpoint.** `POST {refreshEndpoint}` on the
   public port, beside `/data`. It reads `grant_type` and
   `refresh_token` from the form body (RFC 6749, Siglet) or from the
   query (both profiles' examples, Tractus-X EDC). It answers as RFC
   6749, 5.1 (`access_token`, `token_type`, `expires_in`,
   `refresh_token`) or 5.2 (errors).
3. **Provider, checks**, in this order:
   - the proof of ADR 0036, decision 2: `iss` = `sub` = the flow's
     consumer DID, `aud` = the provider's DID, a `kid` of that DID
     document, `exp` required, `jti` not used before;
   - the refresh token is the flow's current or previous one;
   - the flow is `STARTED`;
   - the kept memberships pass
     ([ADR 0027](0027-push-transfers-and-object-storage.md), section 7);
   - the agreement's `dateTime` constraints still hold.

   A failed membership or `dateTime` check ends the transfer, as in
   1.1. A failed proof or an unknown refresh token is refused but does
   **not** end the flow; otherwise anyone holding a leaked refresh
   token could end it. Here Portitor does not follow Tractus-X EDC.
4. **Rotation: retire on acknowledgement** (Tractus-X EDC,
   2026-08-10). Each refresh gives a new access token. A refresh with
   the current refresh token rotates it and keeps the presented one as
   "previous"; a refresh with the previous one returns the current
   refresh token and rotates nothing. Only hashes are stored, with the
   flow, in the database.
5. **Suspend and terminate** refuse both tokens. Start again works as
   ADR 0013 says.
6. **Consumer.** The consumer renews before `expiresIn` runs out. It
   reads the plain names and also the Tractus-X names
   (`https://w3id.org/tractusx/auth/...`). It gets the proof from its
   own STS (`audience` = the provider's DID, `token` = the current
   access token), sends the parameters in the body and in the query,
   and keeps the new tokens with the transfer.
   `GET /v1/transfers/{consumerPid}` shows the current data address. In
   1.12 this moves to the consumer side of the data plane, as EDC
   decided on 2026-04-09 and as Siglet does; the management API only
   shows the result.
7. **Several replicas** ([ADR 0029](0029-several-replicas.md)). The
   provider rotates with a compare-and-swap on the stored hashes, so
   two replicas never both rotate. The consumer renews under a lease on
   the transfer, so only one replica asks.

## Consequences

- Operators can set a short data token (minutes) without breaking long
  pulls. A leaked access token is then of use only until its
  `expiresIn`.
- A consumer that does not know the profile ignores the extra
  properties and works as today, until the token ends.
- A new public route on the connector (and later on the data plane
  image). It gets a line in [STABILITY](../STABILITY.md) in the code
  pull request.
- The provider's data plane needs DID resolution (ADR 0036, decision 6).
- The refresh token is a second secret in the data address. It is
  shown only with the data address (`management-api:edrs:read`,
  [ADR 0034](0034-access-tokens-on-the-management-apis.md)).
- The Token Renewal profile is a draft. When the code is written, it
  gets a row in
  [ARCHITECTURE, "Specification versions"](../ARCHITECTURE.md#specification-versions),
  as the HTTP Transfer Profile has.
- Partial transfers stay open in TD-10.

## Open for the maintainer

- **Which names the provider writes.** Recommended: the plain names
  only (the Data Plane Signaling profile, Siglet). A Tractus-X EDC
  consumer may expect the `https://w3id.org/tractusx/auth/` names;
  writing both puts the refresh token twice in the data address. To
  settle with a Tractus-X EDC consumer in the 1.12 interop run.
- **`endpointType`.** Portitor writes `https://w3id.org/idsa/v4.1/HTTP`
  (ADR 0013). The profile's schema allows only the `dspace-sig` values.
  The change, if any, belongs to ADR 0028, step 2, not to this ADR.

## Not verified

- Whether a Tractus-X EDC consumer reads the plain names.
- Siglet's check of `aud` on its refresh endpoint (ADR 0036, "Not
  verified"): its docs say `aud` = the flow id, the profile says the
  provider's DID.

## Sources

All read on 2026-12-03, at the commits in the links above. Versions of
DSP and Data Plane Signaling as in
[ARCHITECTURE, "Specification versions"](../ARCHITECTURE.md#specification-versions).
Issues of Data Plane Signaling searched for "refresh" and "token", and
of DSP for "refresh token": the only renewal work found is the profile
above.
