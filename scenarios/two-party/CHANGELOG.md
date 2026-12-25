<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# two-party: changelog

How the scenario changed, newest first. Each entry names the Portitor
version it ran on. The repository's [CHANGELOG](../../CHANGELOG.md) has
the release notes these come from.

## 2026-12-24, for 1.8

- The datasets have the EHDS minimum metadata, which the demo bundle now
  checks with shapes of its own
  ([ADR 0040](../../docs/adr/0040-ehds-dataset-descriptions.md),
  decisions 2 and 5). `cancer-registry-extract` is `NON_PUBLIC` (before:
  `RESTRICTED`) and structured. `bed-occupancy` still fails, with more
  violations. The steps are unchanged.

## 2026-12-23, for 1.8

- `run.sh` waits for the two connectors before the first catalog request.
  It waited only for the issuer and the identities, so on a fast start
  that request failed ("catalog request before the key change").

## 2026-12-22, for 1.8

- The authority's demo bundle and the demo datasets use HealthDCAT-AP release 9
  ([ADR 0040](../../docs/adr/0040-ehds-dataset-descriptions.md),
  decision 4): the new namespace of its terms, and the profile in
  `dct:conformsTo`. What the run checks is unchanged.

## 2026-12-04, for 1.7.0

- `run-replicas.sh`, new step 7: access tokens (ADR 0034) on both
  consumer connector processes. The consumer's identity provider is a
  static key set (`127.0.0.1:18271`), and the script signs RS256 tokens
  with `openssl`: write and read-only scopes, a changed signature, the
  audit line of a refusal, and a second signing key read by each
  process on its own.

## 2026-12-01, for 1.6.0

- The authority's bundle key is in OpenBao too, its own transit key with
  one version: `scripts/demo-bundle.sh` signs with `portitor-issuer
  bundle build --openbao-key` (new setting `BUNDLE_OPENBAO_KEY`), with a
  build token that may only read and sign with it; the issuer reads it
  with `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY`. OpenBao now starts before
  the bundle is built.
- The issuer and both identities sign with keys in OpenBao, not PEM
  files (1.6, [ADR
  0033](../../docs/adr/0033-key-custody-with-openbao.md)).
  `compose.yaml` has an `openbao` service; the tokens are Compose
  secrets. OpenBao (`quay.io/openbao/openbao` 2.7.3, pinned by digest)
  runs in dev mode, a demo setup; it starts first, and
  `scripts/openbao-lib.sh` makes one transit key (`ecdsa-p256`), one
  policy that may only read it and sign with it, and one token per
  component. Each component gets `PORTITOR_OPENBAO_URL`,
  `PORTITOR_OPENBAO_TOKEN_FILE` and `PORTITOR_OPENBAO_KEY` instead of
  its key file. Needs 1.6 images. `run-local.sh` and `run-replicas.sh`
  keep PEM files.
- `run.sh` checks a key change in OpenBao while the data space runs (the
  1.6 exit criterion): the provider identity's key is rotated, the
  consumer reads the catalog every second until the new version signs
  (none may fail), the DID document lists both versions, and a
  negotiation after it is `FINALIZED`. For a short run the provider's
  identity has `PORTITOR_OPENBAO_SIGNING_DELAY_SECONDS=20` and every
  component `PORTITOR_DID_CACHE_SECONDS=10`. It runs before `steps.sh`,
  which ends with the consumer's membership revoked.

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
- `steps.sh` reads the newest harvest run that read the datasets file
  (`outcome` other than `unchanged`): a connector that starts later on
  the same database, as a second replica does, finds the file
  unchanged.
- `run-replicas.sh` (new, run by CI): two processes of each component
  on one database each, behind `scripts/round-robin-proxy.py`. It stops
  a process in the middle of a negotiation, a transfer and a credential
  delivery, checks that the other one finishes, then runs `steps.sh`
  with every request spread over both. On this date the credential
  delivery and the steps passed; the negotiation and the transfer
  finished only after the stopped process started again, as the DSP
  outbox still waits for its lease
  ([TD-53](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-53)).
- `replicas.yaml` (new): the provider as two connectors behind nginx,
  for the test before a release. `run.sh` follows the logs of every
  provider service for the audit lines.
- Ran with images built from the 1.3 code, Docker 29.9.3 and Docker
  Compose 5.7.1 on Linux: `run.sh`, and `run.sh` with `replicas.yaml`,
  passed.

## 2026-11-26, for 1.2.0

- `compose.yaml` names the 1.2.0 release images by default.

- The README says purpose and data permits come in 1.4 (was 1.2), as the
  roadmap was renumbered for 1.2 and again on 2026-11-26, when 1.3
  became "Several replicas and PostgreSQL". Nothing else changed; the
  scenario was not run again.

## 2026-11-24, for 1.1.0

- Step 5 suspends the first transfer through the consumer's management
  API, checks that the token is refused while it is `SUSPENDED`, starts
  it again and fetches the file again with the same token
  ([TD-11](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-11)).
- Step 5 also checks the provider's audit line, `data transfer done`,
  for each of the two fetches
  ([TD-31](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-31)). `steps.sh`
  takes the provider's log file as `PROVIDER_LOG`: `run-local.sh` passes
  the connector's log, `run.sh` follows `compose logs provider` into
  `run/provider.log`.
- These steps need 1.1.0 images; `compose.yaml` now names the 1.1.0
  release images by default. CI passes the images it builds and runs
  with `S3=1`.
- Two steps at the end (ADR 0027): the provider ends the members'
  transfer through its new management route
  (`POST /v1/provided-transfers/{providerPid}/termination`) and the
  token is refused at once; then the issuer revokes the consumer's
  `MembershipCredential`, its next request for data is refused (401)
  and the provider ends that transfer. `run-local.sh` passed on
  2026-11-24 with debug binaries built from the 1.1 branch.
- Object storage (ADR 0027), off by default: `S3=1` for `run.sh` (the
  compose profile `s3`, a `rustfs/rustfs:1.0.6` service) or
  `RUSTFS=<binary>` for `run-local.sh`. The members' dataset then comes
  from the provider's bucket, and a push transfer of
  `hospital-admissions` lands in the consumer's bucket, checked with
  its audit line and a refused request without the token. The provider
  reads its datasets from `run/datasets.json`, which `run.sh` writes.
  `run-local.sh` passed with these steps on 2026-11-24 against a small
  S3 stand-in, not RustFS itself; `S3=1 run.sh` was not run.

## 2026-11-24, for 1.0.0

- `compose.yaml` takes the 1.0.0 release images by default. The
  scenario itself is unchanged; its last run was on 1.0.0-rc.1, whose
  code 1.0.0 keeps.

## 2026-11-24, on 1.0.0-rc.1

- Moved to `scenarios/two-party/`, with a README, diagrams and this
  changelog. The scripts have the names every scenario uses:
  `demo-compose.sh` is `run.sh`, `demo-steps.sh` is `steps.sh`, and
  `demo.sh` is `run-local.sh`. What it checks is unchanged.

## 2026-11-23, on 1.0.0-rc.1

- Moved from `scripts/demo.sh`, `scripts/demo-compose.sh`,
  `scripts/demo-steps.sh` and `examples/compose/` into one folder.

## 2026-11-20, 0.13.0

- Runs with Podman as well as Docker (`CONTAINER_ENGINE`), with bash
  4.4 or later.

## 2026-11-15, 0.9.0

- The Compose version starts each component once those it needs are
  healthy (the images' `health` subcommand).
- An optional observability stack (OpenTelemetry Collector, Jaeger,
  Prometheus), with `EXTRA_COMPOSE`.
- It became the website's quickstart.

## 2026-11-15, 0.7.0

- The authority builds, signs and serves the HealthDCAT-AP demo bundle;
  the provider follows it and offers `examples/healthdcat-datasets.json`.
  The catalog shows `dct:conformsTo`; `bed-occupancy` is rejected with a
  SHACL report.
- The restricted dataset is transferred under its
  `MembershipCredential` constraint.

## 2026-11-14, 0.6.0

- `portitor-issuer` is the authority: it registers both participants,
  each identity asks it for its credentials, and it revokes them.
- A second credential type: the consumer's `DataProcessorCredential` is
  checked by an offer, and a new transfer is refused once it is revoked.
- Offers for members only and for auditors (a claim the credentials do
  not have).

## 2026-11-13, 0.5.0

- DCP: each participant has its own `portitor-identity` with a
  `MembershipCredential`; a catalog request without a token gets 401.

## 2026-11-13, 0.4.0

- A Compose version: provider, consumer and a web server for the data.
- A pull transfer: the file is fetched, checked and the transfer
  completed.

## 2026-11-12, 0.3.0

- First version, `scripts/demo.sh`: two connectors on one machine agree
  a contract and refuse changed terms. CI runs it on every pull request.
