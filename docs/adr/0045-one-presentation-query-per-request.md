<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0045: One presentation query per DSP request

- Status: **Accepted** (2026-12-22, by the maintainer; proposed on
  2026-12-06)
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
   | Catalog request | Those of every dataset access policy, as asked today (one query instead of two) |
   | Dataset request | Those of that dataset's access policy, as today |
   | Contract request (new or counter) | `request_scopes`: those of the offer and of its dataset's access policy, as today |
   | Negotiation event `ACCEPTED` | Those of the offer under negotiation, as today |
   | Transfer request | Those of the agreement, as today |
   | Any other DSP route | None |

   What is asked for does not change, so ADR 0019's evaluation is
   unchanged. Who is asked does: see "Who learns the credential types".
3. **No route can skip the membership.** A handler gets a `Caller` only
   from the one function that queries and checks (a type that only that
   function builds). Routes of the last row get theirs from a layer
   that queries the configured scopes before the handler runs, as
   today. A test lists every DSP route with its row of the table and
   fails when a route is missing, as the `frozen_interface` tests do.
   Before that function has run, a handler may read the message and the
   store to find the scopes. It writes nothing: a transfer request
   settles a finalization on its way (ADR 0007, TD-44) only after the
   check.
4. **The termination exception stays** (TD-47; ADR 0016, amended in
   1.1): a caller whose credentials fail still reaches a transfer
   termination, marked as without membership.
5. **The codes stay, some answers change.** A query that cannot be made
   now gives 503, a refused one 401 (catalog) or 404. A 401 from the
   Credential Service for a reused token is not temporary. A credential
   the holder does not return is a claim not held: the policy decides
   (ADR 0019). "What changes for a caller" lists the differences.
6. **`CallerVerifier::credentials` goes.** Its "second query" path
   (`more_credentials`) is removed; the TCK verifier and the test
   doubles follow.
7. **Interop test.** The edc-interop scenario turns
   `edc.iam.accesstoken.jti.validation` back on (its default) and runs
   an offer that needs two credential queries today.

## What changes for a caller

With two queries, a failed second one fell back to the credentials of
the first. With one query there is nothing to fall back to.

| Case | Up to 1.7 | With this decision |
| --- | --- | --- |
| The Credential Service refuses the query because of a policy scope, or presents one invalid credential (for example revoked) next to a valid membership | Catalog: the caller sees the datasets with no access policy. Contract and transfer request: the policy decides without the credential | The caller is refused: 401 on the catalog, 404 elsewhere, as on every other route (DCP v1.0.1, 5.4.3, step 8) |
| The Credential Service does not answer when the policy's credentials are asked for | Catalog: 503. Contract and transfer request: the policy fails, so the process ends | 503 everywhere: the caller may try again |
| 503 on the two catalog routes | A problem document, or a `CatalogError` when the second query failed | A problem document when the token could not be checked, a `CatalogError` when the credentials could not |
| A caller with a valid token but no membership sends a bad message | 401 or 404 | 400 with the reason: the message is read first |

The first row matters for old EDC versions: IdentityHub 0.14.0 to 0.17.0
refuses a whole query that asks for more than its token allows (0.18.0
and later leave the credential out). One dataset with an access policy
then costs their catalog requests every dataset, unless their token
covers the policy's scopes (`additionalScopes`). Portitor is tested
with 1.0.0-RC9 only.

## Who learns the credential types

The policy's scopes now go to the Credential Service of any caller with
a valid token, before its membership is known. So anyone with a
`did:web` can learn:

- which credential types the access policies use (catalog request);
- for an id it already knows or guesses, whether a hidden dataset exists
  whose policy needs a type beyond the configured ones (dataset and
  contract request).

It does not learn values, dataset ids or contents.
[R-50](../RISKS_AND_TECHNICAL_DEBTS.md#r-50) accepted the first point
for members only. One query and single-use tokens leave no way to check
the membership first, and EDC has the same order: it sends an offer's
policy scopes before it knows the caller's credentials.
**Decided** (maintainer, 2026-12-22): accepted for non-members too. The
reasons of R-50 hold: the types are named in the dataspace's credential
definitions.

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

- No frozen route or setting changes. Some answers do: see "What
  changes for a caller".
- Members and non-members learn the policies' credential types: see
  "Who learns the credential types".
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
