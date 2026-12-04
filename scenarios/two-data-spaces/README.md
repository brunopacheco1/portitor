<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# two-data-spaces: one organisation in two data spaces

One organisation offers the same datasets in two data spaces, with one
connector per data space. Changes are in its [changelog](CHANGELOG.md).

## What it is about

A data space has its own rules and its own trusted issuers, and one
Portitor connector serves one data space (ADR 0024). An organisation in
two data spaces therefore runs two connectors. It can share one identity,
and so one DID, between them, or run one identity per data space.

It asks: does one connector per data space keep the two apart, and what
does a shared DID disclose? Since 1.7 it also asks: can an
organisation's people call its management APIs with their own access
tokens, each with only the rights of their role?

![Deployment: two-data-spaces on one machine](diagrams/deployment.drawio.svg)

## Scope

In:

- Two data spaces, A and B, each with its own `portitor-issuer` and one
  consumer that trusts only that issuer.
- The organisation's two connectors, each with its own database,
  datasets file ([examples/datasets.json](../../examples/datasets.json))
  and trusted issuer.
- Two modes: `shared` (one identity for both connectors, with a
  membership of each issuer) and `separate` (one identity per data
  space).
- Access tokens on the management APIs (1.7,
  [ADR 0034](../../docs/adr/0034-access-tokens-on-the-management-apis.md)):
  Keycloak is the identity provider of three organisations, one realm
  each: `consumer-a` (consumer A's connector and identity),
  `organisation` (the organisation's connectors and identities) and
  `authority-a` (issuer A). The other components take the API key only (deprecated, [STABILITY](../../docs/STABILITY.md#stable-in-1x)).

Out, on purpose:

- One connector for several data spaces: planned after 1.0
  ([TD-03](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-03)).
- Containers, a reverse proxy, a bundle, Gaia-X: plain HTTP between
  processes on one machine.

## Components tested, and why

| Component or interface | Why it is in the story |
| --- | --- |
| `portitor-issuer`, one per data space | Each issues the memberships of its own data space. |
| `portitor-identity` of the organisation | In `shared` mode, trusts both issuers and holds a membership of each; in `separate` mode, one per data space. |
| `portitor-connector`, one per data space | Trusts only its data space's issuer, so a member of the other data space is refused. |
| A consumer in each data space (identity and connector) | Reads the catalog, negotiates, transfers and fetches the data. |
| Keycloak ([version](../../docs/ARCHITECTURE.md#specification-versions), dev mode) | The identity provider of three organisations (1.7, [ADR 0034](../../docs/adr/0034-access-tokens-on-the-management-apis.md)): access tokens for their people (`operator`, `reader`) and scripts (`portitor-scripts`), with each component's audience and the scopes of the person's role ([Users in Keycloak](../README.md#users-in-keycloak-17)). A demo setup, not production. |
| The operator consoles (oauth2-proxy and `portitor-console`) | The people of consumer A, the organisation and authority A use their components in a browser (1.7, [ADR 0035](../../docs/adr/0035-operator-console.md)): oauth2-proxy (version in [ARCHITECTURE](../../docs/ARCHITECTURE.md#specification-versions)) signs them in at Keycloak and passes each person's own token to the `portitor-console` image. |
| OpenBao (`openbao`, [version](../../docs/ARCHITECTURE.md#specification-versions), dev mode) | Keeps the signing keys of the issuers and identities in its transit engine (1.6, [ADR 0033](../../docs/adr/0033-key-custody-with-openbao.md)): one key, one least-privilege policy and one token per component. A demo setup, not production. |

## Run it

```sh
scenarios/two-data-spaces/run.sh shared
scenarios/two-data-spaces/run.sh separate
```

It builds the debug binaries and runs them as processes on ports 19070
to 19511; only OpenBao, Keycloak and the consoles run in containers (below). It needs Rust, curl,
jq, openssl, python3 and Docker or Podman. `KEEP=1` keeps the logs and,
at the end, keeps everything running until you press Enter, to try the
consoles. With `PORTITOR_TEST_DATABASE_URL`,
a PostgreSQL server whose user may create databases (as for the store
tests, [TESTING, "PostgreSQL"](../../docs/TESTING.md#postgresql)), each
component gets a database of its own there, dropped at the end; it then
needs `psql` too. Without it, each component keeps a SQLite file. It is not run by CI. Last run by
hand that passed: 2026-12-03, both modes, with the keys in OpenBao and
the Keycloak steps
([TESTING, "Two data spaces"](../../docs/TESTING.md#two-data-spaces)).

**Keys in OpenBao (1.6).** The issuers and identities sign with keys in
OpenBao ([Keys in OpenBao](../README.md#keys-in-openbao-16)). `run.sh` starts one OpenBao container (Docker or
Podman, `CONTAINER_ENGINE` as in the other scenarios) on
`127.0.0.1:19800`, and passes each process its token file.

**Users in Keycloak (1.7).** `run.sh` starts one Keycloak container on
`127.0.0.1:19880` ([Users in Keycloak](../README.md#users-in-keycloak-17))
and imports three realms. Each component of those organisations gets
`PORTITOR_OAUTH2_ISSUER` (`http://localhost:19880/realms/<realm>`:
Keycloak's hostname is fixed to the address a browser signs in at),
`PORTITOR_OAUTH2_JWKS_URL` (on `127.0.0.1`) and its own `PORTITOR_OAUTH2_AUDIENCE`
(`consumer-a-connector`, `consumer-a-identity`,
`organisation-connector`, `organisation-identity`, `issuer-a`). The two
connectors of the organisation share one audience: a token of the
organisation's operator works on both.

**The operator consoles (1.7).** Each of the three organisations has
its console ([ADR 0035](../../docs/adr/0035-operator-console.md)):
oauth2-proxy (the settings of
[examples/console/compose.yaml](../../examples/console/compose.yaml))
in front of the `portitor-console` image. The components run on
`127.0.0.1`, so both containers use the host's network (Linux only),
and the console's nginx gets a copy of `console/image/nginx.conf` that
listens on `127.0.0.1` and a port of its own. `PORTITOR_CONSOLE_IMAGE`
picks another console image.

| Console | In a browser | Components |
| --- | --- | --- |
| Consumer A (realm `consumer-a`) | <http://localhost:19881> | its connector and identity |
| The organisation (realm `organisation`) | <http://localhost:19883> | its connector and identity for data space A |
| Authority A (realm `authority-a`) | <http://localhost:19885> | issuer A |

The checks sign `operator` and `reader` in to each, the way a browser
does ([scripts/console-lib.sh](../../scripts/console-lib.sh)). With
`KEEP=1`, sign in as `operator` or `reader`; `run.sh` prints the folder
of the passwords (`keycloak/<realm>/` in its work folder).

## The steps

![The steps, as a C4 dynamic diagram](diagrams/scenario.drawio.svg)

[run.sh](run.sh) holds the steps and their checks. In both modes:

1. **Inside each data space.** The consumer reads the catalog, agrees a
   contract, starts a transfer and fetches the data.
2. **Across data spaces.** The consumer of A is refused by the
   organisation's connector for B (HTTP 401), and the other way round.
3. **People and scripts, with their own access tokens (1.7).** On
   consumer A's connector, `operator`'s token reads the catalog, starts
   a negotiation and a transfer, and sees the transfer's `dataAddress`
   (`management-api:edrs:read`), with which the data is fetched.
   `reader`'s token reads the negotiation and the transfer, but without
   `dataAddress`, and gets 403 on `POST /v1/negotiations`, with the
   missing scope in the detail. The API key still sees `dataAddress`.
   The client `portitor-scripts` (client credentials) completes the
   transfer. On consumer A's identity, `reader` reads the credentials
   and gets 403 on a credential request. Consumer A's token gets 401
   from the organisation's connector (another `iss`). Consumer A's
   connector writes an audit line with the token's `iss` and `sub` for
   the operator's negotiation, the reader's 403 and the operator's read
   of `dataAddress`. The organisation's operator reads both of its
   connectors; issuer A's reader reads the participants and gets 403 on
   a registration.
4. **`shared` only: the disclosure.** A verifier of data space A that
   asks the shared identity for `MembershipCredential` gets both
   memberships, A's and B's. This is the disclosure ADR 0024 names.

The diagrams do not show Keycloak yet.

## Findings

- **A shared DID discloses the other data space**
  ([TD-03](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-03),
  [DEPLOYING, "Two data spaces"](../../docs/DEPLOYING.md#two-data-spaces)):
  the identity presents every credential of the type asked for, so a
  verifier in A learns that the organisation is a member of B. One DID
  per data space is the documented default.
- **Keycloak's tokens fit Portitor's check once the realm sets two
  things** (1.7): `typ: at+jwt` in the header (client attribute
  `access.token.header.type.rfc9068`; Keycloak writes `JWT` without it,
  which Portitor refuses) and an audience mapper per component. The
  rest is as Keycloak sends it: `RS256`, `aud` a list, `scope` a string
  separated by spaces, `azp` in place of `client_id`
  ([DEPLOYING, "Users and roles"](../../docs/DEPLOYING.md#users-and-roles)).
