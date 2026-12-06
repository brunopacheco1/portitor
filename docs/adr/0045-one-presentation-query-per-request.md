<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0045: One presentation query per DSP request

- Status: **Proposed** (2026-12-06)
- Date: 2026-12-06
- Scope: release 1.8. Answers
  [R-52](../RISKS_AND_TECHNICAL_DEBTS.md#r-52). Amends
  [ADR 0016](0016-dsp-caller-authentication.md) (where the caller's
  credentials are checked) and
  [ADR 0019](0019-credential-constraints.md) (when the credentials of a
  policy are asked for).
- Decisions already taken by the maintainer (2026-12-06): R-52 is in
  1.8; a design before code.

## Context

As provider, Portitor asks the caller's Credential Service for
presentations twice in one DSP request, with the same access token:

1. The middleware `require_caller`
   (`crates/portitor-connector/src/auth.rs`) runs before the handler has
   read the message. It queries the configured scopes (membership,
   `check_credentials_of` in `auth/dcp.rs`).
2. The handler then needs the scopes of a policy and calls
   `CallerVerifier::credentials`, which queries again
   (`more_credentials`) when the policy needs a scope outside the
   configured ones. Three handlers do so: the catalog (dataset access
   policies, `catalog.rs`), the contract request and the `ACCEPTED`
   event (`negotiation.rs`), and the transfer request (`transfer.rs`).

EDC IdentityHub accepts an access token once, so an EDC consumer with
its defaults fails at the second query.

## What the sources say (read 2026-12-06)

| Fact | Source |
| --- | --- |
| DCP: the access token is "an opaque string" for the verifier; nothing on reusing it. Credential Service access control is "implementation-specific". For scopes the client may not have, the service "MUST return `HTTP 2xx`" with fewer entries. | DCP v1.0.1 (commit `27175bc`), `base.protocol.md` "Verifiable Presentation Access Token"; `verifiable.presentation.protocol.md` "Credential Service Security", "Scopes" |
| IdentityHub RC9: `edc.iam.accesstoken.jti.validation` defaults to `true` and checks the `jti` of the access token, so one token serves one query. A reused token gets HTTP 401. A credential the holder lacks is left out of a 200 answer. | IdentityHub `v1.0.0-RC9`, `DefaultServicesExtension.java`, `CredentialQueryResolverImpl.java` |
| EDC RC9, provider side: one query per request, **after** the message is read and the policy found. `ProtocolTokenValidatorImpl.verify` takes the policy and derives the scopes from it plus the configured default scopes. A contract request uses the offer's policy (`fetchValidatableOffer`, then `verifyRequest`); later negotiation messages the last offer; a transfer the agreement; a catalog request no policy (default scopes only). | EDC Connector `v1.0.0-RC9`, `ProtocolTokenValidatorImpl.java` lines 57 to 77, `ContractNegotiationProtocolServiceImpl.java` lines 101 to 103 (checked by the integrator), `TransferProcessProtocolServiceImpl.java`, `CatalogProtocolServiceImpl.java` |
| EDC RC9, consumer side: the scopes of the access token come from the offer's or agreement's policy with the consumer's own scope mapping; for a catalog request, the default scopes and `additionalScopes` from the management call. | `DspHttpRemoteMessageDispatcherImpl.java`, `CatalogAdditionalScopesExtractor.java` |

## Decision (proposed)

1. **Two steps, one query.** The middleware checks only the token
   (ADR 0016 steps 1 and 2: the self-issued ID token, its DID document,
   its `jti`) and passes on a *checked token*, not a caller. The
   credentials (steps 3 to 5, with the membership) are checked once,
   with the scopes of the request: the configured scopes, the policy's
   scopes and the linked scopes (`with_linked_scopes`). This is EDC's
   order.
2. **The scopes of each request.**

   | Request | Scopes beyond the configured ones |
   | --- | --- |
   | Catalog and dataset request | Those of every dataset access policy, as asked today (one query instead of two) |
   | Contract request (new or counter) | `request_scopes` of the offer, as today |
   | Negotiation event `ACCEPTED` | Those of the offer under negotiation, as today |
   | Transfer request | Those of the agreement, as today |
   | Any other DSP route | None |

   Only the moment of the query moves; what is asked for does not, so
   ADR 0019's evaluation is unchanged.
3. **No route can skip the membership.** A handler gets a `Caller` only
   from the one function that queries and checks (a type that only that
   function builds). Routes of the last row get theirs from a layer
   that queries the configured scopes before the handler runs, as
   today. A test lists every DSP route with its row of the table and
   fails when a route is missing, as the `frozen_interface` tests do.
4. **The termination exception stays** (TD-47; ADR 0016, amended in
   1.1): a caller whose credentials fail still reaches a transfer
   termination, marked as without membership.
5. **Errors keep their codes.** A query that cannot be made now gives
   503 (the catalog's `CatalogError`, the middleware's problem body), a
   refused one 401 or 404 as today. A 401 from the Credential Service
   for a reused token is not temporary. A credential the holder does
   not return is a claim not held: the policy decides (ADR 0019).
6. **`CallerVerifier::credentials` goes.** Its "second query" path
   (`more_credentials`) is removed; the TCK verifier and the test
   doubles follow.
7. **Interop test.** The edc-interop scenario turns
   `edc.iam.accesstoken.jti.validation` back on (its default) and runs
   an offer that needs two credential queries today.

## Options not taken

- **Ask for every scope the connector ever checks, in the middleware.**
  One query, no handler change; but it asks every caller for
  credentials no request needs (data minimisation), and an EDC
  consumer's token is scoped to what it expects, so extra scopes come
  back empty anyway.
- **Keep the first query's credentials for the process** and skip the
  second. Works only when the later message needs nothing new, which is
  not so for a contract request after a catalog request.

## Consequences

- The DSP routes change inside, not outside: same paths, same answers.
  No frozen route or setting changes.
- A request is checked once more slowly for a bad caller: its token is
  valid but its membership fails only after the message is read. The
  message size limit and the token check still come first.
- R-52 closes when 1.8 ships; TESTING's note on RC9 is updated.

## Not verified

- Whether another credential service (Simpl-Open's) also refuses a
  reused access token.
- Whether an EDC consumer's token, scoped by its own mapping of the
  offer, always covers the scopes a Portitor provider derives from the
  same offer. The interop test checks the demo's offers only.
