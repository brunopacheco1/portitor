<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# edc-interop: changelog

How the scenario changed, newest first. Each entry names the Portitor
version it ran on. Before 2026-11-24 it was `scripts/edc-interop.sh`
with `interop/edc/`; the repository's [CHANGELOG](../../CHANGELOG.md)
has those entries in full.

## 2026-12-24, for 1.8

- The datasets have the EHDS minimum metadata, which the authority's demo
  bundle now checks with shapes of its own
  ([ADR 0040](../../docs/adr/0040-ehds-dataset-descriptions.md),
  decisions 2 and 5). What the run checks is unchanged.

## 2026-12-22, EDC 1.0.0, for 1.8

- EDC v1.0.0, the first final release (before: RC9): `edcVersion` and the
  Gradle verification metadata written again; the image tags follow.
  `NoneSignalingAuthorizationExtension` follows a changed interface, and
  the service endpoints of the two DID documents have URIs as ids
  ([TESTING](../../docs/TESTING.md#from-rc9-to-100)).
- Gradle 9.9.4, Java 21.0.13.1 and Jackson 2.23.1 for the EDC runtimes;
  gx-compliance v2.17.0.

## 2026-12-22, for 1.8

- New check in step 6: EDC asks for the Portitor provider's catalog from
  the offset after the last dataset and must get none (`offset` in EDC's
  `QuerySpec`, which Portitor ignored before).
- The authority's demo bundle and the datasets use HealthDCAT-AP release 9
  ([ADR 0040](../../docs/adr/0040-ehds-dataset-descriptions.md),
  decision 4): the new namespace of its terms, and the profile in
  `dct:conformsTo`. What the run checks is unchanged.

## 2026-12-07, for 1.8

- `edc.iam.accesstoken.jti.validation` is no longer set: the IdentityHub
  takes each access token once, its default, and the Portitor provider
  asks for a caller's credentials once per request (ADR 0045, R-52).
  Steps 7 and 8, whose offers need more than the membership, now check
  that.
- Step 8g: when Portitor finds EDC's presented credential revoked, it
  refuses EDC with 404, as EDC does, and no longer sends a termination
  message: a presentation with a revoked credential is invalid as a
  whole (ADR 0045).

## 2026-12-04, for 1.7

- EDC v1.0.0-RC9 (before: RC8): `edcVersion` and the Gradle
  verification metadata written again; the image tags follow.
- `edc.feature.vault=hashicorp` in the control plane's, the
  IdentityHub's and the Issuer Service's settings: RC9 loads its Vault
  extensions only with it.
- `edc.iam.accesstoken.jti.validation=false` in the IdentityHub's
  settings: RC9 takes an access token once by default, and a Portitor
  provider queries twice with one token when a policy needs more
  credentials (README, "Findings").
- What the run checks is unchanged.

## 2026-12-01, for 1.6.0

- The authority's bundle key is in OpenBao too, its own transit key with
  one version: `scripts/demo-bundle.sh` signs with `portitor-issuer
  bundle build --openbao-key` (new setting `BUNDLE_OPENBAO_KEY`), with a
  build token that may only read and sign with it; the issuer reads it
  with `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY`. OpenBao now starts before
  the bundle is built.
- The Portitor issuer and identity sign with keys in OpenBao, not PEM
  files (1.6, [ADR
  0033](../../docs/adr/0033-key-custody-with-openbao.md)).
  `compose.yaml` has an `openbao` service; the tokens are Compose
  secrets. OpenBao (`quay.io/openbao/openbao` 2.7.3, pinned by digest)
  runs in dev mode, a demo setup; it starts first, and
  `scripts/openbao-lib.sh` makes one transit key (`ecdsa-p256`), one
  policy that may only read it and sign with it, and one token per
  component. Each component gets `PORTITOR_OPENBAO_URL`,
  `PORTITOR_OPENBAO_TOKEN_FILE` and `PORTITOR_OPENBAO_KEY` instead of
  its key file. Needs 1.6 images. The Portitor identity's Gaia-X
  certificate is issued for the public key read from OpenBao. The EDC
  components keep their keys (the `vault` service), and the EDC
  participant's Gaia-X onboarding is still signed with its key file.

## 2026-11-26, for 1.3.0

- The Portitor components keep their state in PostgreSQL (1.3,
  [ADR 0029](../../docs/adr/0029-several-replicas.md)): `compose.yaml`
  has a `database` service (`postgres` 19, pinned by digest) with one
  database and role per Portitor component (EDC keeps its state in
  memory), made by
  `examples/postgres/init-databases.sh`. `run.sh` writes a test CA, the
  server's certificate and one password per component into
  `run/database/` (`scripts/demo-database.sh`); the components connect
  with TLS, checking the certificate and the host name, and read their
  password from a Compose secret. Images before 1.3 ignore
  `PORTITOR_DATABASE_URL` and keep their SQLite file. The steps are
  unchanged.
  Not run with the change yet.

## 2026-11-24, for 1.1.0

- Step 6 adds a push transfer (`HttpData-PUSH`, ADR 0027 section 1),
  EDC consumer, Portitor provider, under the step's agreement: EDC asks
  its data plane for the receiving address and sends it in its transfer
  request; Portitor `POST`s the dataset there and completes the
  transfer. The run checks `COMPLETED` on both sides and that the bytes
  received equal `data/portitor-provider.csv`.
- The Portitor dataset `portitor-interop` gains an `HttpData-PUSH`
  distribution. The EDC data plane is registered for `HttpData-PUSH`
  too, and `runtimes/dataplane` names the push address (endpoint type
  `https://w3id.org/dspace-sig/profile/http-push`, a bearer token),
  and keeps what arrives at once. Portitor waits until EDC reports the
  transfer started before it pushes (README, "Findings").
- Needs 1.1.0 Portitor images: push came in 1.1.

## 2026-11-24, on 1.0.0-rc.1

- Moved to `scenarios/edc-interop/`, with this README and changelog. It
  takes the Gaia-X compliance service from
  `examples/gaiax/compliance.yaml`. What it checks is unchanged.

## 2026-11-22, 1.0.0-rc.1

- Test-only: Jackson 2 at 2.22.3 and the Gradle Shadow plugin at 9.6.1
  in the EDC runtimes, closing 17 advisories.

## 2026-11-21, 0.14.0

- Step 8: a second issuer, the EDC Issuer Service, issues the
  `InteropTestCredential` to both participants; each provider requires
  it; it revokes EDC's credential at the end. The revocation by
  `portitor-issuer` becomes step 9.

## 2026-11-20, 0.13.0

- EDC v1.0.0-RC8 (before: RC7).
- Gaia-X compliance: Portitor's onboarding, a Portitor offer for
  compliant participants, EDC refused without a compliance credential
  and admitted with one. The participants become
  `did:web:portitor.gaiax.test` and `did:web:edc.gaiax.test`.

## 2026-11-15, 0.7.0

- The HealthDCAT-AP bundle: EDC reads a Portitor dataset with full-IRI
  metadata, negotiates and transfers it.

## 2026-11-14, 0.6.0

- `portitor-issuer` is the data space's authority; EDC IdentityHub asks
  it for its credential. The test signs the Identity API's tokens
  itself.

## 2026-11-13, 0.5.0

- First version: Portitor against an EDC v1.0.0-RC7 control plane, data
  plane and IdentityHub. Credentials checked, catalog, negotiation and
  pull transfer both ways, revocation both ways. In CI on pull requests
  and nightly.
