<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# data-permits: changelog

How the scenario changed, newest first. Each entry names the Portitor
version it ran on.

## 2026-12-24, for 1.8

- The dataset has the EHDS minimum metadata, which the authority's demo
  bundle now checks with shapes of its own
  ([ADR 0040](../../docs/adr/0040-ehds-dataset-descriptions.md),
  decisions 2 and 5). What the run checks is unchanged.

## 2026-12-22, for 1.8

- The authority's demo bundle and the dataset use HealthDCAT-AP release 9
  ([ADR 0040](../../docs/adr/0040-ehds-dataset-descriptions.md),
  decision 4): the new namespace of its terms, and the profile in
  `dct:conformsTo`. What the run checks is unchanged.

## 2026-12-04, for 1.7.0

- Schuman's console says whose it is (`PORTITOR_CONSOLE_TITLE`:
  Schuman Clinical Research), and `console-check.sh` checks it.

## 2026-12-03, for 1.7.0

- `CONSOLE=1` adds Schuman Clinical Research's operator console (1.7,
  [ADR 0035](../../docs/adr/0035-operator-console.md)): Keycloak
  (`keycloak`, realm `schuman` from `examples/keycloak/realm.json` with
  `scripts/keycloak-lib.sh`), oauth2-proxy (`schuman-console-proxy`,
  pinned by digest) and `portitor-console` (`schuman-console`), in the
  Compose profile `console`. Schuman's connector and identity take that
  Keycloak's access tokens (`PORTITOR_OAUTH2_*`, set only then).
  `console-check.sh` signs in as `operator` and `reader` through
  oauth2-proxy and checks that the first negotiates, transfers and sees
  the data address, and the second sees no data address and gets 403
  with the scope it lacks. `run.sh` takes a fourth image, the console's.
  Without `CONSOLE=1` nothing changes. The diagrams do not show the
  console yet.
- Ran with `CONSOLE=1` on 2026-12-04, Podman 4.9.3, images built from
  this branch: all steps and the four console checks passed. The
  console's catalog call now sends `protocol`, which the connector
  requires though the OpenAPI file does not mark it required.

## 2026-12-01, for 1.6.0

- The authority's bundle key is in OpenBao too, its own transit key with
  one version: `scripts/demo-bundle.sh` signs with `portitor-issuer
  bundle build --openbao-key` (new setting `BUNDLE_OPENBAO_KEY`), with a
  build token that may only read and sign with it; the issuer reads it
  with `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY`. OpenBao now starts before
  the bundle is built.
- The two issuers and both identities sign with keys in OpenBao, not PEM
  files (1.6, [ADR
  0033](../../docs/adr/0033-key-custody-with-openbao.md)).
  `compose.yaml` has an `openbao` service; the tokens are Compose
  secrets. OpenBao (`quay.io/openbao/openbao` 2.7.3, pinned by digest)
  runs in dev mode, a demo setup; it starts first, and
  `scripts/openbao-lib.sh` makes one transit key (`ecdsa-p256`), one
  policy that may only read it and sign with it, and one token per
  component. Each component gets `PORTITOR_OPENBAO_URL`,
  `PORTITOR_OPENBAO_TOKEN_FILE` and `PORTITOR_OPENBAO_KEY` instead of
  its key file. Needs 1.6 images.

## 2026-11-27, for 1.4.0

- Step 3 replaces Schuman's claims at the HDAB's issuer with
  `PUT /v1/participants/{did}` (1.4,
  [TD-46](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-46)) instead of
  deleting and registering it again.
- Step 5 is now a refusal (1.4,
  [R-48](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-48)): Lux Biobank's
  connector and Schuman's identity set `PORTITOR_TRUSTED_ISSUER_TYPES`
  to trust the HDAB's issuer for `DataPermitCredential` only. Schuman's
  identity refuses to ask it for a `MembershipCredential`, so Lux
  Biobank's offer for access bodies ends `TERMINATED`. The step does not
  show Lux Biobank's own `PORTITOR_TRUSTED_ISSUER_TYPES` (Schuman holds
  no such membership to skip); unit tests cover it, and the README says
  so.
- The permits' purpose is the DPV EHDS IRI
  `https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch`
  instead of `scientific-research`, and the two permit offers add an
  ODRL `purpose` constraint with that value.
- Step 4: Schuman's identity reads the status lists of its credentials
  (1.4, [TD-20](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-20);
  `PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS=2` on `schuman-identity`).
  The script waits until the identity shows the revoked permit as
  `REVOKED`; the transfer under P-2026-002 then works without deleting
  the permit by hand, and the one under P-2026-001 is refused. Lux
  Biobank logs no reason for that refusal, so the script checks what the
  logs show: Schuman's connector logs Lux Biobank's 400 for the transfer
  request, and Lux Biobank's log has no `credential refused` (it never
  saw the revoked permit). The step diagram says so.
- The README says it needs 1.4 images; `compose.yaml` keeps the 1.3.0
  release images as defaults until 1.4 is released.
- Ran on 2026-11-27 with images built from commit `0ff97b5` (1.4 before
  the tag), rootless Podman 4.9.3, Pop!\_OS 24.04: every step passed.

## 2026-11-26, for 1.3.0

- The Portitor components keep their state in PostgreSQL (1.3,
  [ADR 0029](../../docs/adr/0029-several-replicas.md)): `compose.yaml`
  has a `database` service (`postgres` 19, pinned by digest) with one
  database and role per component, made by
  `examples/postgres/init-databases.sh`. `run.sh` writes a test CA, the
  server's certificate and one password per component into
  `run/database/` (`scripts/demo-database.sh`); the components connect
  with TLS, checking the certificate and the host name, and read their
  password from a Compose secret. Images before 1.3 ignore
  `PORTITOR_DATABASE_URL` and keep their SQLite file. The steps are
  unchanged.
- Ran with images built from the 1.3 code, Docker 29.9.3 and Docker
  Compose 5.7.1 on Linux: passed.

## 2026-11-26, for 1.2.0

- `compose.yaml` names the 1.2.0 release images by default.

- The README gives the release numbers of the roadmap as renumbered for
  1.2 and again on 2026-11-26, when 1.3 became "Several replicas and
  PostgreSQL": purpose, the data permit and the fixes of
  [R-48](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-48),
  [TD-20](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-20) and
  [TD-46](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-46) are planned for
  1.4 (was 1.2). Nothing else changed; the scenario was not run again.

## 2026-11-25, for 1.1.0

- `compose.yaml` takes the 1.1.0 release images by default. The
  scenario itself is unchanged; it does not use the 1.1 features.

## 2026-11-24, for 1.0.0

- `compose.yaml` takes the 1.0.0 release images by default. The
  scenario itself is unchanged; its last run was on 1.0.0-rc.1, whose
  code 1.0.0 keeps.

## 2026-11-24, on 1.0.0-rc.1

- On its own: its own `compose.yaml`, `run.sh` and datasets, and only
  what it needs (Digital Lux Trust, the HDAB's issuer, Lux Biobank,
  Schuman Clinical Research: 8 containers instead of 14). The lab, the
  HDAB's connector and its pipeline are gone. So step 5 no longer
  revokes the HDAB's membership: the HDAB is not a participant here.
  Lux Biobank's dataset has only the offers this scenario uses.
- Moved to `scenarios/data-permits/`, with its own README and this
  changelog; steps 7 to 11 of the health demo are now steps 1 to 5.
- First version, the same day: the HDAB's own issuer grants permits
  P-2026-001 and P-2026-002 as `DataPermitCredential`s (placeholder
  claims `permitId` and `purpose`); Lux Biobank has one offer per
  permit; one revoked permit blocks the other until deleted; an issuer
  trusted for permits can issue memberships too.
- Findings: R-48, TD-46, and TD-20 made wider.

## Next

- 1.2: a published permit format, if the EHDS template is out, and an
  ODRL `purpose` constraint.
- 1.1 and 1.2: the data sent where the permit says (push and a
  destination check), the "HDAB as permit authority" scenario of the
  roadmap.
