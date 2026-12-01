<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# two-party: a provider and a consumer

The smallest data space Portitor makes. Changes are in its
[changelog](CHANGELOG.md).

## What it is about

An authority, a provider and a consumer. The consumer authenticates with
the Decentralized Claims Protocol (DCP), reads a catalog checked against
a HealthDCAT-AP bundle, agrees contracts and pulls a file. Changed
terms, a missing claim and a revoked credential are refused. It asks:
do the three components work together end to end, on every change? It
is also the [quickstart](https://bruno.pacheco.lu/portitor/#try) on the
website.

## Scope

In:

- Joining the data space: the authority registers both participants,
  each identity asks for its credentials (`MembershipCredential`, and a
  `DataProcessorCredential` for the consumer).
- DSP calls authenticated with DCP, and one refused without a token.
- The provider's datasets harvested and checked against the signed
  HealthDCAT-AP bundle; one dataset rejected by SHACL.
- Contract negotiation with credential constraints (ADR 0019), a pull
  transfer, its suspension and start again (1.1), its completion, and a
  refusal after revocation.
- The provider's audit line for each pull (`data transfer done`, 1.1).
- With object storage turned on (1.1, ADR 0027): a source in the
  provider's RustFS bucket (`s3://`), and a push transfer into the
  consumer's bucket.
- In Compose, each component's state in its own database on one
  PostgreSQL server, over TLS (1.3,
  [ADR 0029](../../docs/adr/0029-several-replicas.md)); `run-local.sh`
  keeps SQLite files.
- Several replicas (1.3): `run-replicas.sh` runs two processes of each
  component on one database each, stops one in the middle of its work
  and checks that the other finishes it, then runs the steps with every
  request spread over both; `replicas.yaml` runs the Compose provider as
  two connectors behind nginx.

Out, on purpose:

- More than one provider or consumer, and chained transfers: see the
  health scenarios ([index](../README.md)).
- Purpose or data permits (1.4).
- Push to an endpoint other than a Portitor consumer's receiving route.
- Gaia-X compliance and other connectors: the Gaia-X and EDC interop
  tests cover them ([TESTING](../../docs/TESTING.md)).

## Components tested, and why

| Component or interface | Why it is in the story |
| --- | --- |
| `portitor-issuer` (the authority) | Registers the participants, issues and revokes credentials, builds and serves the bundle: a data space cannot start without it. |
| `portitor-identity`, one per participant | Holds the credentials, signs presentations, and is the STS that every DSP request needs (DCP). |
| `portitor-connector` as provider | Harvests and checks its datasets, serves the catalog, checks offers at negotiation and transfer, serves the data. |
| `portitor-connector` as consumer | Reads the catalog, negotiates and transfers, through its management API. |
| The built-in data plane (HTTP pull) | Serves the file with a token, refused while the transfer is suspended and once it is complete, and writes an audit line for each pull. |
| Status lists | The provider sees the revoked `DataProcessorCredential`, and later the revoked `MembershipCredential`, at once (`PORTITOR_STATUS_LIST_CACHE_SECONDS=0`). |
| The provider's management API for its transfers | Lists the transfers it runs as provider and ends one; access ends at once. |
| PostgreSQL (`postgres` 19, in Compose) | One database and role per component (`examples/postgres/init-databases.sh`), reached over TLS with a test CA made for each run: the documented default from 1.3. |
| OpenBao (`openbao` 2.7.3, dev mode) | Keeps the signing keys of the issuer and both identities in its transit engine (1.6, [ADR 0033](../../docs/adr/0033-key-custody-with-openbao.md)): one key, one least-privilege policy and one token per component. Its key change is the check of 1.6's exit criterion (below). |
| `scripts/round-robin-proxy.py` and nginx (replica runs only) | Spread the requests over two processes of a component, as a load balancer would: no answer may depend on which process got the request. |
| RustFS (`rustfs/rustfs:1.0.6`), with object storage on | One S3 store for both participants: the provider reads a source from bucket `provider-data`, the consumer stores pushed data in bucket `consumer-push`. |

## Run it

![Deployment: the Compose version](diagrams/deployment.drawio.svg)

```sh
scenarios/two-party/run.sh             # Docker or Podman, the release images
scenarios/two-party/run-local.sh       # binaries on this machine, built in debug
```

It takes a few seconds once the images are there. CI runs both on every
pull request, with the binaries and images it has just built. The
Compose run starts a PostgreSQL server too, with one database per
component; `run-local.sh` keeps SQLite files.

Several replicas (1.3,
[TESTING, "Several replicas"](../../docs/TESTING.md#several-replicas)
and ["Two connectors behind nginx"](../../docs/TESTING.md#two-connectors-behind-nginx)):

```sh
PORTITOR_TEST_DATABASE_URL='postgresql://portitor@localhost:5432/postgres?sslmode=disable' \
  scenarios/two-party/run-replicas.sh            # two processes of each component; CI runs it
EXTRA_COMPOSE=scenarios/two-party/replicas.yaml \
  scenarios/two-party/run.sh portitor-connector:ci portitor-identity:ci portitor-issuer:ci
```

`run-replicas.sh` takes about two minutes: each stopped process leaves
its leases, which last 30 seconds, before the other process takes the
work over.
[TESTING, "Two connectors"](../../docs/TESTING.md#two-connectors) says
what each script sets up, how to use your own images, keep the
containers running (`KEEP=1`) and add the observability stack.

The object storage steps are off by default: they start one more
container, RustFS. Turn them on (connector images from 1.1 on; CI runs
them):

```sh
S3=1 scenarios/two-party/run.sh                  # starts the compose profile s3 (RustFS)
RUSTFS=/path/to/rustfs scenarios/two-party/run-local.sh   # a rustfs 1.0.6 binary
```

Each run makes the store's keys for itself and passes them to both
connectors as `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, with
`AWS_ENDPOINT_URL_S3`; the consumer also gets
`PORTITOR_PUSH_BUCKET=consumer-push`. [s3-datasets.jq](s3-datasets.jq)
changes the demo datasets: `cancer-registry-extract` comes from
`s3://provider-data/cancer-registry-extract.csv`, and
`hospital-admissions` also offers `HttpData-PUSH`.

**Keys in OpenBao (1.6).** The issuer and both identities sign with keys
in OpenBao ([ADR
0033](../../docs/adr/0033-key-custody-with-openbao.md)). In Compose,
`run.sh` starts the `openbao` service of [compose.yaml](compose.yaml)
and writes each token to `run/openbao/<service>.token`, mounted as a
Compose secret. OpenBao starts first; then
[scripts/openbao-lib.sh](../../scripts/openbao-lib.sh) makes in it, for
each of them, a transit key (`ecdsa-p256`, not exportable), a policy
that may only read that key and sign with it, and a token with only that
policy. No private key of a Portitor component is written to disk. The
authority's bundle key is there too, as its own transit key with one
version: the bundle is built with `portitor-issuer bundle build
--openbao-key`, with a token that may only read that key and sign with
it, and the issuer's policy may also read it
(`PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY`). `run-local.sh` and
`run-replicas.sh` run processes without containers and keep PEM key
files. This is a demo setup, not production: OpenBao runs in dev mode
(in memory, unsealed, plain HTTP, a root token made for the run), and
each token is written once, not renewed by OpenBao Agent. The production
setup is in [DEPLOYING, "Key in
OpenBao"](../../docs/DEPLOYING.md#key-in-openbao-optional). Images
before 1.6 cannot use a key in OpenBao: name 1.6 images until the
compose file's defaults are 1.6.

## The steps

![The steps, as a C4 dynamic diagram](diagrams/scenario.drawio.svg)

Before them, the Compose run (`run.sh`) checks a key change in OpenBao
while the data space runs, the exit criterion of 1.6
([ADR 0033](../../docs/adr/0033-key-custody-with-openbao.md)). The
provider's identity signs with a new key version once it is 20 seconds
old (`PORTITOR_OPENBAO_SIGNING_DELAY_SECONDS`), and every component
reuses a DID document for 10 seconds (`PORTITOR_DID_CACHE_SECONDS`),
less than that delay:

- Before: the provider's DID document lists one key, the one its STS
  signs with, and a catalog request works.
- The operator rotates the provider identity's key in OpenBao (`bao
  write -f transit/keys/provider-identity/rotate`, with the root
  token). Until the new version signs, the consumer reads the
  provider's catalog every second; none may fail. Each needs the
  consumer's identity to verify the provider's signature. The DID
  document lists both versions before the new one signs.
- After: the new version signs, both versions are listed, and a
  negotiation is `FINALIZED`.

[steps.sh](steps.sh) checks, in this order:

1. A catalog request without a token is refused (401).
2. One made through the consumer's management API
   (`POST /v1/catalog/request`, for which the connector gets a token
   from its STS) is answered. Under the plain DSP `@context`, the two
   valid datasets carry `dct:conformsTo` with the release 8 profile and
   their metadata as full IRIs, and `bed-occupancy` is missing. The
   provider's `GET /v1/harvest-jobs/{id}` shows it rejected by the
   `shacl` check with its SHACL report.
3. The `hospital-admissions` offer copied from the catalog negotiates to
   `FINALIZED`; the same offer id without its constraint is
   `TERMINATED`.
4. The restricted `cancer-registry-extract` offer for members (the
   `memberOf` claim of the demo `MembershipCredential`, ADR 0019) is
   `FINALIZED`; its offer for auditors, a `role` claim the demo
   credential does not have, is `TERMINATED`.
5. A transfer under the first agreement: the script fetches the file
   with the token and checks it equals
   `examples/data/hospital-admissions.csv`. It suspends the transfer
   (`POST /v1/transfers/{consumerPid}/suspension`) and checks that the
   token is refused (401) while it is `SUSPENDED`, then starts it again
   (`POST /v1/transfers/{consumerPid}/start`) and fetches the file again
   with the same token. The provider's log (`PROVIDER_LOG`) must hold
   one audit line, `data transfer done`, for each of the two fetches:
   the agreement, the consumer's DID, the file's size in `bytes` and
   `outcome` `complete`. Then it completes the transfer and checks that
   the token is refused afterwards, and transfers the restricted dataset
   under the members' agreement.
6. A second credential type (ADR 0019): the `hospital-admissions` offer
   for EU processors checks the consumer's `DataProcessorCredential`;
   it negotiates to `FINALIZED` and a transfer starts. The issuer
   revokes that credential (`POST /v1/credentials/{id}/revoke`), and a
   new transfer request under the same agreement is `TERMINATED`.
7. The provider ends a transfer on its own (ADR 0027): its management
   API lists the members' transfer of step 5
   (`GET /v1/provided-transfers`) and terminates it
   (`POST /v1/provided-transfers/{providerPid}/termination`, 202). The
   token is refused at once (401), and the consumer's transfer is
   `TERMINATED`.
8. Membership checked again on every data request (ADR 0027): a new
   transfer under the first agreement, and its data fetched. The issuer
   revokes the consumer's `MembershipCredential`; the next request for
   the data is refused (401), and the provider ends the transfer
   (`TERMINATED`). The provider sees the revocation at once, because its
   status list cache is 0.

With object storage on, `steps.sh` also:

- creates the buckets `provider-data` and `consumer-push` and uploads
  the provider's source, before step 1; the members' transfer of step 5
  then fetches its data from the provider's bucket;
- before step 7, requests a push transfer (`HttpData-PUSH`) under the
  first agreement. The provider sends the file to the consumer's
  receiving route (`/push/{consumerPid}`), which stores it in
  `consumer-push`. The transfer must be `COMPLETED` with `objectKey`
  and no data address, the object must equal the file, and the
  provider's log must hold a `complete` audit line with its size. A
  request to the receiving route without the token is refused (401).

## Findings

None recorded yet. A finding from a run goes here, linked to its risk
or debt in [RISKS_AND_TECHNICAL_DEBTS](../../docs/RISKS_AND_TECHNICAL_DEBTS.md).
