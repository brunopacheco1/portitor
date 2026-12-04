<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# two-data-spaces: changelog

How the scenario changed, newest first. Each entry names the Portitor
version it ran on.

## 2026-12-04, for 1.7.0

- Each console says whose it is (`PORTITOR_CONSOLE_TITLE`: Consumer A,
  The organisation, Authority A), checked after the sign-in.
- The operator consoles of consumer A, the organisation and authority A
  (1.7, [ADR 0035](../../docs/adr/0035-operator-console.md)): oauth2-proxy
  (pinned by digest) and the `portitor-console` image in the host's
  network, on `localhost:19881`, `19883` and `19885`; a new check signs
  the people in through each. Keycloak's hostname is now
  `http://localhost:19880`, the address a browser signs in at. `KEEP=1`
  now also waits for Enter before it stops everything.

## 2026-12-03, for 1.7.0

- Access tokens on the management APIs (1.7,
  [ADR 0034](../../docs/adr/0034-access-tokens-on-the-management-apis.md)).
  `run.sh` starts a Keycloak container (`quay.io/keycloak/keycloak`,
  pinned by digest, dev mode) on `127.0.0.1:19880` and imports three
  realms from `examples/keycloak/realm.json` with
  `scripts/keycloak-lib.sh`: `consumer-a`, `organisation` and
  `authority-a`. Their components get the `PORTITOR_OAUTH2_*`
  settings. New step 3 checks an operator's and a reader's tokens, a
  service account's token, the API key, a token of another
  organisation and the audit lines; the disclosure step is now 4. The
  diagrams do not show Keycloak yet.

## 2026-12-01, for 1.6.0

- The issuers and identities sign with keys in OpenBao, not PEM files
  (1.6, [ADR 0033](../../docs/adr/0033-key-custody-with-openbao.md)).
  `run.sh` starts an OpenBao container on `127.0.0.1:19800` (so it needs
  Docker or Podman now) and passes each process its token file. OpenBao
  (`quay.io/openbao/openbao` 2.7.3, pinned by digest) runs in dev mode,
  a demo setup; it starts first, and `scripts/openbao-lib.sh` makes one
  transit key (`ecdsa-p256`), one policy that may only read it and sign
  with it, and one token per component. Each component gets
  `PORTITOR_OPENBAO_URL`, `PORTITOR_OPENBAO_TOKEN_FILE` and
  `PORTITOR_OPENBAO_KEY` instead of its key file.

## 2026-11-26, for 1.3.0

- With `PORTITOR_TEST_DATABASE_URL` each component keeps its state in a
  database of its own on that PostgreSQL server (1.3,
  [ADR 0029](../../docs/adr/0029-several-replicas.md);
  `scripts/test-databases.sh`), dropped at the end; without it, a
  SQLite file as before. The checks are unchanged. Both modes passed on
  PostgreSQL 16 with the 1.3 code.

## 2026-11-24, on 1.0.0-rc.1

- Moved from `scripts/two-data-spaces.sh` to
  `scenarios/two-data-spaces/run.sh`, with this README and changelog.
  What it checks is unchanged.

## 2026-11-20, 0.13.0

- First version: one organisation in two data spaces with one connector
  each (ADR 0024), in two modes, `shared` and `separate`. Run by hand,
  both modes passed.
