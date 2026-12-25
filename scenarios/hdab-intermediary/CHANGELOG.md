<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# hdab-intermediary: changelog

How the scenario changed, newest first. Each entry names the Portitor
version it ran on.

## 2026-12-24, for 1.8

- The datasets have the EHDS minimum metadata, which the authority's demo
  bundle now checks with shapes of its own
  ([ADR 0040](../../docs/adr/0040-ehds-dataset-descriptions.md),
  decisions 2 and 5). What the run checks is unchanged.

## 2026-12-22, for 1.8

- The authority's demo bundle and the datasets use HealthDCAT-AP release 9
  ([ADR 0040](../../docs/adr/0040-ehds-dataset-descriptions.md),
  decision 4): the new namespace of its terms, and the profile in
  `dct:conformsTo`. What the run checks is unchanged.

## 2026-12-04, for 1.7.0

- The console says whose it is: `hdab-console` sets
  `PORTITOR_CONSOLE_TITLE` to `HDAB`, and `console-check.sh` checks it.
- The HDAB's operator console (1.7,
  [ADR 0035](../../docs/adr/0035-operator-console.md)): `compose.yaml`
  has `hdab-console` and `hdab-console-proxy` (oauth2-proxy, pinned by
  digest) on `127.0.0.1:18141`; `run.sh` takes a fourth image, the
  console's, and runs the new `console-check.sh` after the steps.
  Keycloak's hostname is now `http://localhost:18140`, so a browser can
  sign in, and the realm is imported before the rest starts, so
  oauth2-proxy finds its client secret.
- New step 6, the HDAB's people with their own access tokens (1.7,
  [ADR 0034](../../docs/adr/0034-access-tokens-on-the-management-apis.md));
  the refusals are now step 7. `compose.yaml` has a `keycloak` service
  (`quay.io/keycloak/keycloak`, pinned by digest, dev mode,
  `127.0.0.1:18140`), and the HDAB's connector, identity and issuer get
  the `PORTITOR_OAUTH2_*` settings. `run.sh` imports the realm `hdab`
  from `examples/keycloak/realm.json` with `scripts/keycloak-lib.sh`.
  Step 6 makes one more pull under the pipeline's agreement; steps 4
  and 5 count pulls before it. Needs 1.7 images. The diagrams do not
  show Keycloak yet.

## 2026-12-01, for 1.6.0

- The authority's bundle key is in OpenBao too, its own transit key with
  one version: `scripts/demo-bundle.sh` signs with `portitor-issuer
  bundle build --openbao-key` (new setting `BUNDLE_OPENBAO_KEY`), with a
  build token that may only read and sign with it; the issuer reads it
  with `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY`. OpenBao now starts before
  the bundle is built.
- The two issuers and the four identities sign with keys in OpenBao, not
  PEM files (1.6, [ADR
  0033](../../docs/adr/0033-key-custody-with-openbao.md)).
  `compose.yaml` has an `openbao` service; the tokens are Compose
  secrets. OpenBao (`quay.io/openbao/openbao` 2.7.3, pinned by digest)
  runs in dev mode, a demo setup; it starts first, and
  `scripts/openbao-lib.sh` makes one transit key (`ecdsa-p256`), one
  policy that may only read it and sign with it, and one token per
  component. Each component gets `PORTITOR_OPENBAO_URL`,
  `PORTITOR_OPENBAO_TOKEN_FILE` and `PORTITOR_OPENBAO_KEY` instead of
  its key file. Needs 1.6 images.

## 2026-11-29, for 1.5.0: stronger checks

- Each refused negotiation must show `termination` with `by` =
  `provider` and the provider's reason (`constraint not satisfied: …`,
  or `the offer's terms differ from the catalog`), new in 1.5
  ([TD-62](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-62)): a partner
  that cannot be reached no longer passes for a refusal. The catalog
  refusal of step 6 must be a 502 whose `detail` names Lux Biobank's
  401.
- The README's answers are checked: `hdab_pulls` counts only the
  transfers under the HDAB's agreement with Lux Biobank; three pulls
  after the pilot push; one negotiation of the HDAB with Lux Biobank,
  `FINALIZED`, at the end of steps 4 and 5; no new transfer or
  negotiation with Lux Biobank in step 5. In step 6 the HDAB's log must
  show its refusal of the push under the ended pilot (`transfer request
  is refused`) and Schuman's refusal of its message (`counter-party
  refused the message; terminating`,
  [TD-76](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-76)).
- The HDAB's connector runs at the default log level: from 1.5 the line
  `credential from an issuer not trusted for its type skipped` is INFO.
- Needs 1.5 images. Passed on 2026-11-29, first try, with images built
  from commit `8f34f67` (Podman 4.9.3), in 167 seconds.

## 2026-11-28, for 1.5 (health demo step 3)

- The limit on the HDAB's offer stays by hand: no specification or
  product links two agreements
  ([ADR 0031](../../docs/adr/0031-agreements-that-depend-on-an-upstream-agreement.md),
  Proposed).
- The HDAB runs its own `portitor-issuer`, `hdab-issuer`
  (`did:web:hdab-issuer%3A8070`, management API on 127.0.0.1:18125),
  and grants Schuman Clinical Research data permit P-2026-001 (EHDS
  Art. 68) as a `DataPermitCredential`, with the definition and claims
  of the data-permits scenario (`permitId`, `purpose`;
  [hdab-issuer-credentials.json](hdab-issuer-credentials.json)). The
  HDAB's counts offer, now `variant-carriers:offer:permit-P-2026-001`,
  asks for that permit, its purpose and the ODRL `purpose`. The HDAB's
  connector and Schuman's identity trust Digital Lux Trust for
  `MembershipCredential` only and the HDAB's issuer for
  `DataPermitCredential` only (`PORTITOR_TRUSTED_ISSUER_TYPES`).
- The counts are pushed (1.1, ADR 0027) into Schuman's own object
  storage, `schuman-storage` (`rustfs/rustfs:1.0.6`, S3 API on
  127.0.0.1:18134, bucket `schuman-counts`); `run.sh` makes its keys for
  each run (`run/schuman/s3.env`). The HDAB's dataset has one
  `HttpData-PUSH` distribution. `schuman-app` no longer fetches the
  counts; it only runs checks. The pipeline is unchanged: it runs when
  the HDAB's data plane reads it, at the start of each push.
- Lux Biobank's offer for access bodies names the purpose
  `eu-ehds:HealthcareScientificResearch`. Step 4 checks, in
  `steps.sh` (`within_upstream`), that each of the HDAB's offers ends no
  later than its agreement with Lux Biobank, has the same purpose and
  asks for a data permit: the limit stays by hand, as in step 0
  ([R-39](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-39)).
- New refusals: Schuman without a permit (step 4); the lab without a
  permit (step 5, which closes the gap step 5 showed up to 1.4); the
  lab with a `DataPermitCredential` from Digital Lux Trust, an issuer
  not trusted for that type (step 5, checked in the HDAB's log at
  debug level for `portitor_connector::auth::dcp`). Digital Lux Trust
  can issue a data permit on purpose
  ([authority-credentials.json](authority-credentials.json)). Step 6's
  last transfer is a push, and no counts land.
- The README answers the demo's four questions with the evidence of a
  run, and has a section "Where Portitor fell short". The diagrams show
  the HDAB's issuer, Schuman's storage and the push.
- Needs 1.4 images (`PORTITOR_TRUSTED_ISSUER_TYPES`).
- Ran on 2026-11-28 with the images `localhost/portitor-connector:1.4-local`,
  `portitor-identity:1.4-local` and `portitor-issuer:1.4-local` (built
  from the 1.4 code), rootless Podman 4.9.3, Docker Compose 5.7.2,
  Pop!\_OS 24.04: every step passed. Two earlier runs failed in the
  first minute, before step 1, when Digital Lux Trust could not resolve
  `biobank-identity` (`client error (Connect)`, the aardvark-dns problem
  of [TESTING](../../docs/TESTING.md#docker-or-podman)); a third was
  stopped from outside.

## 2026-11-27, for 1.4.0

- Lux Biobank's offer for EU processors names a purpose (1.4,
  [ADR 0009](../../docs/adr/0009-minimal-odrl-policies.md), amendment in
  1.4): `https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch`.
  The lab's agreement carries it. A new check in step 1: the lab asks
  with another purpose (`eu-ehds:ImproveHealthcareEducation`) and Lux
  Biobank terminates the negotiation, as the terms differ from the
  catalog's. Needs 1.4 images: an older Lux Biobank rejects the offer at
  harvest.
- Step 1 checks that the lab's agreement names that purpose (`eq`), not
  only prints it. Step 5's title no longer says data permits come in
  1.2: they exist since 1.4 (data-permits scenario), this scenario does
  not ask for one.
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
  PostgreSQL": the data permit and purpose come in 1.4 (was 1.2), a link
  between agreements in 1.5 (was 1.3;
  [R-39](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-39)). Nothing else
  changed; the scenario was not run again.

## 2026-11-24, for 1.1.0

- Step 1 by push (ADR 0027), the way `scenarios/two-party` does with
  `S3=1`: the lab runs its own object storage, `lab-storage`
  (`rustfs/rustfs:1.0.6`, S3 API on 127.0.0.1:18114), and its connector
  gets `AWS_ENDPOINT_URL_S3`, `AWS_ACCESS_KEY_ID`,
  `AWS_SECRET_ACCESS_KEY` and `PORTITOR_PUSH_BUCKET=lab-genotypes`.
  `run.sh` makes the keys for each run (`run/lab/s3.env`). Lux Biobank's
  genotypes also offer `HttpData-PUSH`. `steps.sh` creates the bucket,
  asks for a push transfer, waits for `COMPLETED` with `objectKey` and
  no data address, reads the object back and compares it with
  `genotypes.vcf`, and checks that the lab's receiving route refuses a
  request without the token (401, from Schuman's app). `lab-app` and
  `run/lab/storage` are gone. The diagrams show the push; the scenario
  diagram's messages after step 1 are renumbered, and its last message
  shows the TD-47 ending.
- The scenario now needs 1.1 connector images. `compose.yaml` names
  the 1.1.0 release images by default; `run.sh` stops before starting
  anything when the connector image is 1.0.
- Not run yet: written without a container engine. Scripts checked with
  `bash -n`, `compose.yaml` parsed as YAML, the diagrams rendered.
- Step 6: the HDAB's termination of Schuman's last transfer is now
  accepted (TD-47, fixed in 1.1), so `steps.sh` waits for `TERMINATED`
  instead of finding the transfer `REQUESTED` and ending it from
  Schuman's side. Not run yet on 1.1: the change follows the connector's
  tests of TD-47.

## 2026-11-24, for 1.0.0

- `compose.yaml` takes the 1.0.0 release images by default. The
  scenario itself is unchanged; its last run was on 1.0.0-rc.1, whose
  code 1.0.0 keeps.

## 2026-11-24, on 1.0.0-rc.1

- On its own: its own `compose.yaml`, `run.sh`, datasets and pipeline,
  without the HDAB's issuer of data-permits. Lux Biobank trusts only
  Digital Lux Trust, and its dataset has only the two offers this
  scenario uses. The genotypes moved to `examples/genotypes/`. What it
  checks is unchanged.
- Moved to `scenarios/hdab-intermediary/`, with its own README and this
  changelog.

## 2026-11-23, on 1.0.0-rc.1

- First version: steps 1 to 6. The lab peer to peer; the HDAB's
  agreement with Lux Biobank; Schuman refused by Lux Biobank; Schuman's
  counts through the HDAB's pipeline, which pulls only during Schuman's
  fetch; the known gap of step 5; an ended pilot offer and the HDAB's
  revoked membership. A manual test, not run in CI (maintainer,
  2026-11-15).
- Finding: a revoked party leaves its counter-parties' transfers
  `REQUESTED`.

## Next

- The HDAB's offers tied to its own agreement by Portitor, if the
  research on R-39 finds a way to follow.
- The HDAB on a data user's behalf (way D, R-51): research only.
