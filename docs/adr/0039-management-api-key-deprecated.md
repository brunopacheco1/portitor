<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0039: The management API key is deprecated

- Status: **Accepted** (2026-12-04, by the maintainer; proposed on
  2026-12-04).
- Date: 2026-12-04
- Scope: deprecated in the release after 1.7, removed in 2.0
  ([ROADMAP](../ROADMAP.md#for-20)). Supersedes
  [ADR 0034](0034-access-tokens-on-the-management-apis.md), decision 1,
  in part: "The API key stays for setup and for automation written
  before 1.7". The rest of ADR 0034 stands.

## Context

Each management API (connector, identity, issuer) takes the key in
`PORTITOR_MANAGEMENT_API_KEY_FILE`. Since 1.7 it also takes an OAuth 2.0
access token of the participant's identity provider (ADR 0034). The
key and a token differ:

- The key grants every right, the `dataAddress` included. A token
  grants only its scopes.
- The audit line names a token's `iss` and `sub`. For the key it says
  `actor: api-key`: the line cannot tell who acted.
- One key per component is shared by everyone who holds it. A client of
  the identity provider is one system or one person.

ADR 0034 kept the key for setup and for automation written before 1.7.
[DEPLOYING](../DEPLOYING.md#users-and-roles) keeps it as a break-glass
way in when the identity provider is down. The maintainer asked to
deprecate the key, to be removed in 2.0 (2026-12-04).

`PORTITOR_MANAGEMENT_API_KEY_FILE` is a frozen setting
([STABILITY](../STABILITY.md)): 1.x may not remove it.

## Options

- **A. Keep the key in 2.0.** Nothing changes; the key stays a way in
  that names no one.
- **B. Deprecate it now, remove it in 2.0.** The key works in 1.x; each
  component says at start that it goes.
- **C. Remove it in 1.x.** Breaks the frozen interface. Not allowed.

## Decision

Option B.

1. **In 1.x the key works as before.** The setting, its file format,
   its rights and the audit line `actor: api-key` do not change. The
   setting stays in STABILITY's list until 2.0.
2. **A warning at start.** When `PORTITOR_MANAGEMENT_API_KEY_FILE` is
   set, each component logs one `WARN` line when it opens its
   management port (`API_KEY_DEPRECATED` in
   `crates/portitor-runtime/src/management.rs`). It names the
   replacement and says the key goes in 2.0. The OpenAPI security
   scheme says the same.
3. **The replacement is an access token** (ADR 0034). A person signs
   in (authorization code grant, as the console does). A system or a
   script gets a token with the client credentials grant (RFC 6749,
   4.4) for a client of its own, with only the scopes it needs. For the
   break-glass case, the operator keeps a client with write scopes in
   the identity provider and its secret in the secret store.
4. **2.0 removes** `PORTITOR_MANAGEMENT_API_KEY_FILE`. The management
   API is then on only when the `PORTITOR_OAUTH2_*` settings are set.
   `PORTITOR_STS_CLIENT_SECRET_FILE` (the identity's STS) is not the
   management key and is not changed.

## Consequences

- Without the key, a new token needs the identity provider. While it is
  down, tokens already issued still work until they expire: a failed
  read of its keys keeps the keys read before (ADR 0034, decision 4).
  The identity provider becomes part of the management path; its
  availability is the operator's.
- Before 2.0, the scenarios, the test kit scripts (`scripts/`,
  `.github/workflows/tck.yml`) and the benchmarks that call a
  management API with the key move to access tokens.
- An operator sees the warning in each start log while the key is set.
  To silence it, leave `PORTITOR_MANAGEMENT_API_KEY_FILE` unset and use
  tokens.
