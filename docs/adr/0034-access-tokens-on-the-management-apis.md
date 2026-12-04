<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0034: Access tokens on the management APIs

- Status: **Accepted** (2026-12-04, by the maintainer; proposed on
  2026-12-03). Decision 1 **superseded in part by
  [ADR 0039](0039-management-api-key-deprecated.md)** (2026-12-04): the
  API key is deprecated and removed in 2.0; the rest stands.
- Date: 2026-12-03
- Scope: release 1.7
  ([ROADMAP](../ROADMAP.md#17-users-and-the-data-plane)). The code ADR
  that [ADR 0025](0025-users-and-roles.md) asked for (decision 2,
  option B). Answers [TD-04](../RISKS_AND_TECHNICAL_DEBTS.md#td-04) and
  the audit part of [TD-31](../RISKS_AND_TECHNICAL_DEBTS.md#td-31).
  Adds `RS256` for access tokens only, which the rules of AGENTS.md
  ("Crypto") allow only with an ADR.

## Context

Until 1.6 each management API (connector, identity, issuer) has one
key, and the key holder may do everything. ADR 0025 decided that a
person or an application of the participant signs in at the
participant's own identity provider and calls the API with its own
access token, with Eclipse EDC's settings and scope names as the
model. 0.13 already reserved what this needs: HTTP 403 in the three
OpenAPI files, opaque bearer values, an optional `dataAddress`
([STABILITY](../STABILITY.md)).

## What the sources say (checked 2026-12-03)

| Source | What it says |
|---|---|
| [RFC 9068](https://www.rfc-editor.org/rfc/rfc9068.html), 2.1 | The header `typ` of a JWT access token is `at+jwt` (`application/at+jwt` is also allowed by RFC 7515's rules for media types) |
| [RFC 6749](https://www.rfc-editor.org/rfc/rfc6749.html), 4.4 | The client credentials grant: a client asks for a token with its own credentials, for resources under its own control; no person is involved |
| RFC 9068, 2.2 | `sub`: for a grant with no resource owner, such as client credentials, it SHOULD name the client application |
| RFC 9068, 4 | The resource server checks: `typ`; `iss` matches the issuer exactly; `aud` holds its own identifier; the signature with the issuer's keys and an `alg` it expects, never `none`; `exp`. It "MUST" refuse a token that fails one of them |
| RFC 9068, 2.2 | Claims `iss`, `exp`, `aud`, `sub`, `client_id`, `iat`, `jti` are required; `scope` (RFC 8693, 4.2) is a list separated by spaces |
| [RFC 6750](https://www.rfc-editor.org/rfc/rfc6750.html), 3.1 | `invalid_token` is 401; `insufficient_scope` is 403 |
| Keycloak 26.8.2, checked on 2026-12-03 with real tokens, its source and its documentation ([DEPLOYING, "Keycloak"](../DEPLOYING.md#keycloak)) | Header `typ` is `JWT` by default and `at+jwt` with the client attribute `access.token.header.type.rfc9068` = `true`; `alg` is `RS256` on a new realm; `aud` holds only what mappers add, a string for one value and a list for several; `scope` is one string separated by spaces; the client is in `azp`, with no `client_id` |
| EDC `v1.0.0-RC7` (read for ADR 0025) | Settings `edc.iam.oauth2.issuer`, `edc.iam.oauth2.jwks.url`, `edc.iam.oauth2.jwks.cache.validity` (default 5 minutes); scopes `management-api[:<resource>]:read\|write\|admin`, `identity-api:...`, `issuer-admin-api:...`; `write` includes `read` |

## Decision

1. **Two ways in, one header.** `Authorization: Bearer <value>`. The
   value is the API key, which keeps every right, or an access token.
   A component accepts tokens when `PORTITOR_OAUTH2_ISSUER`,
   `PORTITOR_OAUTH2_JWKS_URL` and `PORTITOR_OAUTH2_AUDIENCE` are set
   (all three, or none); `PORTITOR_OAUTH2_JWKS_CACHE_SECONDS` (default
   300) is how long the keys are kept. The names follow EDC's. The
   management API is on when the key file is set, the token settings
   are set, or both. With neither, the port serves the health checks
   only, as before.
   **People and systems** both call with a token, and the check is the
   same. A person gets one by signing in (authorization code grant, as
   the console does, ADR 0035). A system of the participant (an
   application that negotiates and fetches data, a scheduled job) gets
   one with the client credentials grant (RFC 6749, 4.4) for a client
   of its own; its `sub` is then that client (RFC 9068, 2.2), so the
   audit line names the system. The API key stays for setup and for
   automation written before 1.7; a token is the way for a new system,
   as only a token says who acted. Traffic between participants (DSP,
   DCP) does not use the management APIs and is not changed.
2. **The token check** (`crates/portitor-oauth2`, no I/O) follows RFC
   9068, 4: `typ`, when present, is `at+jwt` or `application/at+jwt`;
   `iss` is exactly the issuer; `aud` holds the audience (required);
   `exp` and `nbf` with one minute of leeway; the signature with a key
   of the JWK Set. `sub` is required, for the audit line. `client_id`,
   `iat` and `jti` are not checked: Portitor does not use them, and
   Keycloak puts the client in `azp`.
3. **Algorithms:** `ES256`, `PS256` and `RS256`. `RS256` is Keycloak's
   default and the algorithm most identity providers sign with. It is
   accepted for access tokens only (`Jws::parse_allowing`); DCP tokens,
   credentials and bundles keep `ES256` and `PS256` (`Jws::parse`).
   `none` and the HMAC algorithms have no variant in `Alg`, so they
   cannot be allowed by mistake.
4. **Keys:** read from `PORTITOR_OAUTH2_JWKS_URL` and kept per process
   for the cache time. A token signed with a key id not in the copy
   reads the keys again. The keys are read at most once every 10
   seconds, counted from the last try (worked or not), by one task at
   a time; a token with an unknown key id in between gets 401. A read
   that fails keeps the old keys, so a known key id still works while
   the identity provider is down. Only signature keys
   (`use` absent or `sig`) of type EC P-256 or RSA are kept; others are
   skipped. If there are no keys at all, the call gets 503.
5. **Scopes, EDC's grammar** `<api>[:<resource>]:read|write|admin`:
   `management-api` (connector), `identity-api` (identity),
   `issuer-admin-api` (issuer). `GET` needs `read`; every other method
   needs `write`, except the two connector calls that only ask a
   provider (`POST /v1/catalog/request`, `POST
   /v1/catalog/dataset/request`), which need `read`. With a non-empty
   `additionalScopes`, these two need `write`: the scopes go into the
   token our STS makes for the provider, so the provider may read more
   of our credentials with it. Handing out our credentials is a change
   made on the participant's behalf, not a read; a reader must not be
   able to do it. The route's level cannot see the body, so the handler
   checks it, answers 403 as the route check does, and the call is
   audited. `write` includes `read`. `admin` is taken as `write`: EDC's `admin` crosses
   participant contexts, and a Portitor component has one participant.
   Values outside the grammar (`openid`, `profile`) are ignored.
6. **The data address** of a transfer is shown to the API key and to a
   token with `management-api:edrs:read` (EDC's name for an endpoint
   data reference); other callers get the transfer without
   `dataAddress`, as STABILITY allows since 0.13. A scope for the whole
   API does not give it: reading data is a separate right.
7. **Answers:** 401 (with `WWW-Authenticate: Bearer`) for no value, a
   wrong key or an invalid token, with one text for every case; the
   reason goes to the audit line only. 403 for a valid token without
   the scope; its detail names the scope needed (RFC 6750, 3.1), so
   the console can show it.
8. **Audit line** (TD-31): target `portitor::audit`, message
   `management call`, for every call that changes something, every
   refused call and every read that returned a `dataAddress`. Fields:
   `component`, `method`, `route` (the route's pattern), `processIds`
   (from the path), `result`, `actor` (`api-key`, `token` or `none`),
   `issuer` and `subject`, `dataAddress`, `reason`. Never the key or
   the token. `reason` is a fixed word (`issuer`, `expired`, `scope`,
   ...), never a text the caller sent; `processIds` is left out when
   the caller had no valid key or token, as anyone can put any text in
   a path. It goes to stdout with the other logs and is not
   exported to OpenTelemetry (ADR 0023). The fields are listed in
   STABILITY.
9. **Several replicas** ([ADR 0029](0029-several-replicas.md)): nothing
   is stored. Each process keeps its own copy of the keys; two
   replicas check a token the same way.

## What a deployment must set at the identity provider

The decisions above take each claim from a specification. An identity
provider must be told to send them:

- `aud`: the value of `PORTITOR_OAUTH2_AUDIENCE`. In Keycloak, an
  audience mapper on the client scope or the client.
- `typ: at+jwt` in the header, or no `typ`. Keycloak writes `JWT` by
  default; a client attribute switches it to `at+jwt`.
- `scope`: client scopes named as in decision 5.

[DEPLOYING, "Users and roles"](../DEPLOYING.md#users-and-roles) has a
worked Keycloak example; the manual scenarios use it.

## Consequences

- A second way into each management API. It is off unless the three
  settings are set, and the key keeps working unchanged.
- One new domain crate, `portitor-oauth2` (pure, no new external
  dependency), and a fuzz target `oauth2_access_token` for its parsers.
- The three OpenAPI files describe 403 as answered, not reserved.
- ADR 0035 (the operator console) builds on this: the console never
  holds the API key, it forwards the person's token.

## Not verified

- Identity providers other than Keycloak (Entra ID writes `scp`, not
  `scope`; such a provider needs a mapper or is not supported).
