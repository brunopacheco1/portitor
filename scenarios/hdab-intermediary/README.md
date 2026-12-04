<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# hdab-intermediary: the HDAB pulls, counts and passes on only the counts

A health data space for secondary use, the way the European Health Data
Space (EHDS, [Regulation (EU) 2025/327](https://eur-lex.europa.eu/eli/reg/2025/327/oj))
plans it, on one machine. Changes are in its [changelog](CHANGELOG.md).

## What it is about

Lux Biobank holds synthetic genotypes. Two data users reach them by two
roads. Lux Biomedicine Lab, an EU data processor, agrees with Lux
Biobank directly and takes a copy, peer to peer: Lux Biobank pushes it
into the lab's own object storage (1.1). Schuman Clinical
Research may not see the genotypes: it applies to the health data
access body (HDAB), which grants it a data permit (EHDS Art. 68) as a
verifiable credential from the HDAB's own issuer. Schuman agrees with
the HDAB under that permit. When Schuman asks for the data, the HDAB
pulls the genotypes from Lux Biobank, counts the carriers of each
variant per population, and pushes only the counts into Schuman's own
object storage. This is way A of the
[roadmap](../../docs/ROADMAP.md#ways-to-link-data-user-hdab-and-holder-maintainer-2026-11-23),
the HDAB as intermediary, and step 3 of the health demo (1.5).

It answers the roadmap's four questions for the health data space demo
([What it answers](#what-it-answers)), and says
[where Portitor fell short](#where-portitor-fell-short).

### Who takes part

The organisations are made up. Each one is modelled on a Luxembourg
institution that could play the role. None of those institutions takes
part in or endorses this scenario. Luxembourg has not named its HDAB
yet, so the scenario calls it just "HDAB".

| Party | Role | Modelled on | Runs | `MembershipCredential` `role` | Other credentials |
| --- | --- | --- | --- | --- | --- |
| Digital Lux Trust | The authority: issues the memberships and the HealthDCAT-AP bundle | Ministry for Digitalisation | `portitor-issuer` | | |
| Lux Biobank | Health data holder: offers the genotypes | Integrated Biobank of Luxembourg (IBBL), part of LIH | `portitor-connector`, `portitor-identity`, a web server with the file | `data-holder` | |
| Lux Biomedicine Lab | Data user, peer to peer: takes a copy of the genotypes | University of Luxembourg | `portitor-connector`, `portitor-identity`, RustFS (`lab-storage`) | `data-user` | `DataProcessorCredential` `processing` = `eu` |
| HDAB | Health data access body: grants data permits, gets the genotypes and passes on only counts | Luxembourg's future HDAB | `portitor-connector`, `portitor-identity`, **its own `portitor-issuer`** (`hdab-issuer`), the pipeline | `health-data-access-body` | |
| Schuman Clinical Research | Data user: gets the counts through the HDAB | Hôpitaux Robert Schuman | `portitor-connector`, `portitor-identity`, **RustFS** (`schuman-storage`) | `data-user` | `DataPermitCredential` from the HDAB: `permitId` = `P-2026-001`, `purpose` |

The `role` values are scenario values: no specification defines them.
Digital Lux Trust's credential definitions are
[authority-credentials.json](authority-credentials.json): the
`MembershipCredential` and `DataProcessorCredential` of
[examples/issuer-credentials.json](../../examples/issuer-credentials.json),
and, on purpose for step 5, a `DataPermitCredential`. The HDAB's issuer
has only the `DataPermitCredential`
([hdab-issuer-credentials.json](hdab-issuer-credentials.json)), with
the definition and the claims (`permitId`, `purpose`) of the
[data-permits](../data-permits/README.md) scenario. The HDAB's
connector and Schuman's identity trust Digital Lux Trust for
`MembershipCredential` only and the HDAB's issuer for
`DataPermitCredential` only (`PORTITOR_TRUSTED_ISSUER_TYPES`, 1.4).

![Deployment: hdab-intermediary on one machine](diagrams/deployment.drawio.svg)

### The data and the datasets

Lux Biobank's data are the [synthetic genotypes](../../examples/genotypes/)
in `examples/genotypes/`: no real person is in them. Two datasets, by two
publishers, both in HealthDCAT-AP and checked against the data space's
release 8 bundle when each connector starts:

- Lux Biobank's **genotypes** ([datasets/biobank.json](datasets/biobank.json)),
  health categories HGPD (human genetic data) and EINS (biobanks). Two
  offers: one for access bodies (`MembershipCredential.role` =
  `health-data-access-body`, until 2027-12-31), one for EU processors
  (`DataProcessorCredential.processing` = `eu`, until 2027-06-30). Both
  name the purpose `eu-ehds:HealthcareScientificResearch` (1.4). Two
  distributions: `HttpData-PULL`, which the HDAB uses, and
  `HttpData-PUSH`, which the lab uses.
- The HDAB's **carriers of each variant per population**
  ([datasets/hdab.json](datasets/hdab.json)), health category HGPD. One
  offer, `variant-carriers:offer:permit-P-2026-001`: a member with
  `role` = `data-user`, holding the HDAB's `DataPermitCredential` with
  `permitId` = `P-2026-001` and `purpose` =
  `eu-ehds:HealthcareScientificResearch`, for that purpose (the ODRL
  `purpose`), until 2027-12-31. One distribution, `HttpData-PUSH`.
  `run.sh` adds a pilot offer with the same terms that ends a few
  minutes after the start, to show an ended offer.

The HDAB keeps its offers within its agreement with Lux Biobank (the
same purpose, an end no later) by hand: Portitor has no link between
the two ([ADR 0031](../../docs/adr/0031-agreements-that-depend-on-an-upstream-agreement.md),
Proposed; [R-39](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-39)). `steps.sh`
checks it from the agreement and the catalog (`within_upstream`), so a
change to one datasets file that breaks it fails the run.

The health category labels come from the HealthDCAT-AP code list as
[metadata101/dcat-ap](https://github.com/metadata101/dcat-ap/blob/main/resources/thesauri/theme/health-healthcategory.rdf)
copies it. The official page could not be fetched on 2026-11-28.

The HDAB's source is its pipeline, [pipeline/counts.py](pipeline/counts.py)
(Python standard library only). It runs only when the HDAB's data plane
reads it, at the start of each push to Schuman. Then it starts a
transfer from Lux Biobank under the HDAB's agreement, through the HDAB's
own management API. It pulls the genotypes, completes that transfer and
counts. For each variant it gives the people per population who carry
it. Counts from 1 to 4 show as `<5`, and a variant below 5 in every
population is left out. Nothing is kept. The pipeline stands in for a
secure processing environment (EHDS Art. 73), which this scenario does
not build.

## Scope

In:

- Two offers of one dataset, each checking another credential, and two
  agreements on it: the lab's and the HDAB's.
- A purpose as a term of the agreement (1.4,
  [ADR 0009](../../docs/adr/0009-minimal-odrl-policies.md), amendment in
  1.4): the lab's agreement carries Lux Biobank's purpose, and a request
  with another purpose is refused.
- A data permit (EHDS Art. 68) as a credential from the HDAB's own
  issuer, required by the HDAB's offer; the HDAB trusts its issuer for
  data permits only, and the authority for memberships only.
- Push transfers (1.1, [ADR 0027](../../docs/adr/0027-push-transfers-and-object-storage.md)):
  Lux Biobank sends the genotypes into the lab's own RustFS bucket, the
  HDAB sends the counts into Schuman's own RustFS bucket. The storage
  keys stay with their owners.
- A chained transfer: the HDAB's data source is a pipeline that pulls
  from Lux Biobank under the HDAB's own agreement, during the push to
  Schuman, and keeps nothing.
- Refusals: the wrong role, a missing credential, another purpose, no
  data permit, a data permit from an issuer not trusted for it, an offer
  whose end has passed, a revoked member.
- The HDAB's people (1.7,
  [ADR 0034](../../docs/adr/0034-access-tokens-on-the-management-apis.md)):
  they sign in at the HDAB's own identity provider (Keycloak) and call
  the HDAB's connector, identity and issuer with their access tokens,
  with the rights of their role. The other parties keep their API keys (deprecated, [STABILITY](../../docs/STABILITY.md#stable-in-1x)).

Out, on purpose:

- A secure processing environment (EHDS Art. 73): a fixed pipeline
  stands in.
- A real permit format: `permitId` and `purpose` are the placeholders
  of the data-permits scenario ([Where Portitor fell short](#where-portitor-fell-short)).
- A link between the HDAB's agreement with Lux Biobank and its
  agreements with data users: kept by hand
  ([ADR 0031](../../docs/adr/0031-agreements-that-depend-on-an-upstream-agreement.md), R-39).
- The HDAB negotiating on Schuman's behalf (way D,
  [ADR 0032](../../docs/adr/0032-negotiating-on-a-data-users-behalf.md),
  R-51).
- Object storage at Lux Biobank (`s3://` sources, 1.1): its file stays
  on a plain web server. The two-party scenario shows an `s3://`
  source.

## Components tested, and why

| Component or interface | Why it is in the story |
| --- | --- |
| `portitor-issuer` (Digital Lux Trust) | Registers the participants and issues their `MembershipCredential` and `DataProcessorCredential`; in step 5 replaces the lab's claims (`PUT /v1/participants/{did}`) and issues it a `DataPermitCredential`, which the HDAB must refuse; revokes the HDAB's membership in step 7. Serves the HealthDCAT-AP bundle. |
| `portitor-issuer` (the HDAB's, `hdab-issuer`) | Registers Schuman with the claims of permit P-2026-001 and issues its `DataPermitCredential`; serves the status list the HDAB's connector reads. |
| `portitor-identity`, one per participant | Holds the credentials, signs the presentations, and is the STS every DSP request needs (DCP). Schuman's trusts each issuer for its own types only. |
| `portitor-connector` as provider (Lux Biobank, the HDAB) | Harvests its datasets, checks them against the bundle (SHACL), serves its catalog, checks each offer's credential constraints at negotiation and again at each transfer. The HDAB's trusts its issuer for data permits only and skips a permit from Digital Lux Trust (`PORTITOR_TRUSTED_ISSUER_TYPES`). |
| `portitor-connector` as consumer (the lab, the HDAB, Schuman) | Reads catalogs, negotiates, requests transfers, through its management API. The HDAB is both provider and consumer. |
| The built-in data plane (HTTP pull) | The HDAB's pipeline pulls the genotypes from Lux Biobank with a token. |
| The built-in data plane (HTTP push, 1.1) | Lux Biobank's data plane sends the genotypes to the lab's receiving route; the HDAB's reads its pipeline and sends the counts to Schuman's. Each `POST /push/{consumerPid}` carries the token the consumer gave in its transfer request; the provider then completes the transfer. In the chain, the HDAB's data plane waits up to 30 s for its pipeline. |
| The consumer's receiving route (1.1) | The lab's and Schuman's connectors check the token and stream the body into their bucket (`PORTITOR_PUSH_BUCKET`) as object `{consumerPid}`; the transfer view shows `objectKey`. Without the token: 401. |
| RustFS (`rustfs/rustfs:1.0.6`), the lab's and Schuman's object storage | Buckets `lab-genotypes` and `schuman-counts`. Each connector reaches its own with the standard `AWS_ENDPOINT_URL_S3`, `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` settings. |
| Status lists | Lux Biobank and Schuman refuse the HDAB once its membership is revoked. |
| PostgreSQL (`postgres` 19) | One database and role per Portitor component, over TLS ([ADR 0029](../../docs/adr/0029-several-replicas.md)): the documented default from 1.3. A store bug that only PostgreSQL shows would show here. |
| Keycloak (`keycloak`, [version](../../docs/ARCHITECTURE.md#specification-versions), dev mode) | The HDAB's identity provider (1.7, [ADR 0034](../../docs/adr/0034-access-tokens-on-the-management-apis.md)): realm `hdab`, with the audiences `hdab-connector`, `hdab-identity` and `hdab-issuer`, the users `operator` and `reader`, and the client `portitor-scripts` ([Users in Keycloak](../README.md#users-in-keycloak-17)). A demo setup, not production. |
| The operator console (`hdab-console`, `hdab-console-proxy`) | The HDAB's people use its connector, identity and issuer in a browser (1.7, [ADR 0035](../../docs/adr/0035-operator-console.md)): oauth2-proxy (version in [ARCHITECTURE](../../docs/ARCHITECTURE.md#specification-versions)) signs them in at Keycloak and passes each person's own token to the `portitor-console` image. |
| OpenBao (`openbao`, [version](../../docs/ARCHITECTURE.md#specification-versions), dev mode) | Keeps the signing keys of the two issuers and the four identities in its transit engine (1.6, [ADR 0033](../../docs/adr/0033-key-custody-with-openbao.md)): one key, one least-privilege policy and one token per component. A demo setup, not production. |

## Run it

**It needs 1.5 images.** Each refusal check reads why the provider
ended the negotiation (`termination` in `GET /v1/negotiations`), and
steps 5 and 7 read log lines at INFO; both are new in 1.5. Lux
Biobank's offers name a purpose, which a connector before 1.4 does not
understand: it rejects the dataset at harvest; trust by credential type
(`PORTITOR_TRUSTED_ISSUER_TYPES`) is also new in 1.4. Steps 1 and 4 are
push transfers, and step 7 needs the TD-47 fix; both are new in 1.1.
Step 6 needs the access tokens of 1.7: with older images its first
call gets 401.
`compose.yaml` names the 1.5.0 release images by default, and `run.sh` stops at once with a 1.0 connector image. To try images built from source ([docs/TESTING.md, "Building the images locally"](../../docs/TESTING.md#building-the-images-locally);
with Podman, `podman build --format docker`):

```sh
scenarios/hdab-intermediary/run.sh portitor-connector:ci portitor-identity:ci portitor-issuer:ci portitor-console:ci
CONTAINER_ENGINE=podman scenarios/hdab-intermediary/run.sh portitor-connector:ci portitor-identity:ci portitor-issuer:ci portitor-console:ci
```

It needs Docker or Podman with Docker Compose, bash 4.4 or later, curl
7.75 or later (it signs the requests to the buckets with
`--aws-sigv4`), jq and openssl ([docs/TESTING.md, "Docker or Podman"](../../docs/TESTING.md#docker-or-podman)).
[run.sh](run.sh) writes the secrets into `run/`, makes the keys of the
two object storages for this run, starts the 19 containers of
[compose.yaml](compose.yaml), has Digital Lux Trust register the four
participants and issue their memberships, then runs
[steps.sh](steps.sh), the steps below, and
[console-check.sh](console-check.sh) (below). Schuman's app runs only when a
check needs it.

It takes about three minutes, most of it waiting for the pilot offer to
end (`PILOT_SECONDS=60` makes that shorter, if the machine starts the
containers fast enough). `KEEP=1` leaves everything
running, with the keys in `run/`. The management APIs are then on
`127.0.0.1`: Digital Lux Trust 18071, the HDAB's issuer 18125, Lux
Biobank 18101, the lab 18111, the HDAB 18121, Schuman Clinical Research
18131. The key of each is in `run/<party>/management.key`. The object
storages (S3 API) are on 127.0.0.1:18114 (the lab) and 18134
(Schuman), with their endpoint and keys in `run/lab/s3.env` and
`run/schuman/s3.env`, in the `AWS_*` names the AWS command line reads.
The host ports are those of data-permits, so run one at a time.

The check of the pipeline's count runs without containers:

```sh
cd scenarios/hdab-intermediary/pipeline && python3 -m unittest
```

**Keys in OpenBao (1.6).** The two issuers and the four identities sign
with keys in OpenBao, and the authority's bundle key is there too
([Keys in OpenBao](../README.md#keys-in-openbao-16)). `run.sh` starts the `openbao` service of [compose.yaml](compose.yaml).

**Users in Keycloak (1.7).** `run.sh` starts the `keycloak` service of
[compose.yaml](compose.yaml) with OpenBao, on `127.0.0.1:18140`, and
imports the realm `hdab` before the rest starts
([Users in Keycloak](../README.md#users-in-keycloak-17)). The HDAB's
connector, identity and issuer get `PORTITOR_OAUTH2_ISSUER`
(`http://localhost:18140/realms/hdab`), `PORTITOR_OAUTH2_JWKS_URL`
(`http://keycloak:8080/...`, inside the Compose network) and their own
`PORTITOR_OAUTH2_AUDIENCE`. Keycloak's hostname is fixed to
`http://localhost:18140`, the address a browser signs in at, so a
token's `iss` is the same whether it was asked on `127.0.0.1:18140` or
inside the Compose network. With `KEEP=1`, the users' passwords and the
client secrets are in `run/keycloak/hdab/`.

**The operator console (1.7).** The HDAB's people also have its console
([ADR 0035](../../docs/adr/0035-operator-console.md)): `hdab-console`
(the `portitor-console` image, set up for the HDAB's connector,
identity and issuer) behind `hdab-console-proxy` (oauth2-proxy, the
settings of [examples/console/compose.yaml](../../examples/console/compose.yaml)).
`PORTITOR_CONSOLE_IMAGE`, or the fourth image on the command line, picks
another console image. After the steps,
[console-check.sh](console-check.sh) goes the way a browser goes, with
curl: `operator` reads the HDAB's transfers (with the data address),
the transfers it provides, its credentials and its issuer's
participants, and registers and removes a participant; `reader` sees
the transfer without `dataAddress` and gets 403 with the scope it lacks.
With `KEEP=1`, open <http://localhost:18141> in a browser and sign in
as `operator` or `reader`; the passwords are in `run/keycloak/hdab/`.

## The steps

![The steps, as a C4 dynamic diagram](diagrams/scenario.drawio.svg)

Every call goes through a party's own management API. Each step
prints what it checks and stops at the first failure. Each refused
negotiation must show `termination` with `by` = `provider` and the
provider's reason, so a partner that cannot be reached does not pass
for a refusal.

1. **Lux Biomedicine Lab, peer to peer, by push.** The lab reads Lux
   Biobank's catalog and takes the offer for EU processors. Lux Biobank
   checks its `DataProcessorCredential`. The offer names a purpose,
   `https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch`
   (from the Data Privacy Vocabulary's EHDS extension, a draft), and the
   agreement carries it. The lab then asks with another
   purpose, `eu-ehds:ImproveHealthcareEducation`: the terms differ from
   the catalog's, so Lux Biobank terminates the negotiation. `steps.sh`
   creates the lab's bucket `lab-genotypes`, and the lab asks for a push
   transfer (`POST /v1/transfers` with `format` `HttpData-PUSH`). Lux
   Biobank's data plane sends the file to the lab's receiving route
   (`http://lab:8080/push/{consumerPid}`) with the lab's token, the
   lab's connector stores it in its bucket, and Lux Biobank completes
   the transfer. The transfer must be `COMPLETED`, with `objectKey`
   equal to its `consumerPid` and no data address; the object must
   equal the original. Schuman's app then posts to the same route
   without the token, and is refused (401). The offer for access bodies
   is refused to the lab, because its role is `data-user`.
2. **The HDAB.** The HDAB takes Lux Biobank's offer for access bodies,
   once. The agreement names the purpose and ends 2027-12-31. Nothing
   is pulled yet: the HDAB has no transfer.
3. **Schuman Clinical Research and Lux Biobank.** Both of Lux Biobank's
   offers are refused to Schuman Clinical Research. It is not an access
   body and holds no `DataProcessorCredential`.
4. **Schuman Clinical Research, through the HDAB, with a data permit**
   (health demo step 3). `steps.sh` first checks, for each of the HDAB's
   offers, that it ends no later than the HDAB's agreement with Lux
   Biobank, has its purpose and asks for a data permit: the limit is
   kept by hand. Schuman asks for the counts offer without a permit:
   refused. The HDAB's issuer registers Schuman with the claims of
   permit P-2026-001 and Schuman's identity asks it for the
   `DataPermitCredential`. Schuman takes the offer: the HDAB checks the
   permit. The HDAB still has pulled nothing. `steps.sh` creates
   Schuman's bucket `schuman-counts`, and Schuman asks for a push. Only
   now does the HDAB's data plane read its pipeline, which pulls from
   Lux Biobank and counts; the HDAB pushes the CSV to Schuman's
   receiving route, Schuman's connector stores it, and the HDAB
   completes the transfer. The object must equal `counts.py` run on the
   file and hold only counts: the header of the counts, then rows of a
   variant and three counts, each `0`, `<5` or 5 and more, and no
   sample id or genotype. A second push pulls again. Schuman also takes
   the pilot offer and has the counts pushed once.
5. **The lab and the permit.** The lab is a data user too, but holds no
   data permit: the HDAB refuses it (up to 1.4 it agreed, a known gap).
   Then Digital Lux Trust gives the lab a `DataPermitCredential` with
   the very claims of Schuman's permit. The HDAB trusts Digital Lux Trust
   for memberships only, so it skips that permit and refuses. `steps.sh`
   finds the reason in the HDAB's log, at INFO from 1.5
   (`credential from an issuer not trusted for its type skipped`, issuer
   `did:web:authority%3A8070`). The HDAB starts no transfer and no
   negotiation with Lux Biobank in this step: `steps.sh` compares the
   counts before and after, and still finds one negotiation with Lux
   Biobank, `FINALIZED`.
6. **The HDAB's people, with their own access tokens (1.7).** The
   HDAB's `operator` and `reader` sign in at its Keycloak. On the
   HDAB's connector the reader's catalog request to Lux Biobank is let
   in (a `POST` that only reads), and its `POST /v1/transfers` gets 403,
   with the scope it lacks in the `detail`. The operator's same request
   starts a pull under the pipeline's agreement, and its view of the
   `STARTED` transfer holds the `dataAddress`
   (`management-api:edrs:read`); the reader sees the transfer and the
   list without it, and the API key still sees it. The client
   `portitor-scripts` (client credentials) completes the transfer. On
   the HDAB's identity the reader reads the credentials and gets 403 on
   a credential request. On the HDAB's issuer the reader reads the
   participants and gets 403 on a registration; the operator registers
   a made-up participant, and `portitor-scripts` removes it. Lux
   Biobank's connector, which takes its API key only, answers the
   HDAB's token with 401. The audit lines of the HDAB's connector and
   issuer name the token's `iss` and `sub`. A completed transfer keeps
   no `dataAddress`, so this step runs while the HDAB is still a
   member, before step 7.
7. **Refusals.** Once the pilot offer has ended, a new push under it
   is refused (the HDAB's log: `transfer request is refused`, with
   Schuman's process id). Then Digital Lux Trust revokes the HDAB's
   `MembershipCredential`, and the HDAB is out of the data space. Lux
   Biobank refuses to show it its catalog: the HDAB's management API
   answers 502, with `the provider answered HTTP 401` in its `detail`.
   Schuman's connector refuses the HDAB's messages (the HDAB's log:
   `counter-party refused the message; terminating`), so a new push
   never starts. It still accepts the
   HDAB's termination of that transfer (TD-47, fixed in 1.1), so the
   transfer ends `TERMINATED` without Schuman's operator, and no
   object lands in Schuman's bucket.

The diagrams do not show Keycloak and step 6 yet.

What you see of step 4 (the ids change with each run; from the run of
2026-11-28):

```text
== 4. The HDAB's offers stay within its agreement with Lux Biobank: kept by hand, checked by this script (R-39)
variant-carriers:offer:permit-P-2026-001: ends 2027-12-31T23:59:59Z (agreement: 2027-12-31T23:59:59Z), purpose https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch (agreement: …), asks for a data permit
variant-carriers:offer:pilot: ends 2026-11-28T22:29:39Z (agreement: 2027-12-31T23:59:59Z), purpose … (agreement: …), asks for a data permit

== 4. Schuman asks for the counts without a data permit: refused
Schuman's request without a permit: TERMINATED

== 4. The HDAB grants Schuman data permit P-2026-001 (EHDS Art. 68), as a credential from its own issuer
hdab-issuer registered schuman: {"permitId":"P-2026-001","purpose":"https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch"}
{"issuer":"did:web:hdab-issuer%3A8070","types":["VerifiableCredential","DataPermitCredential"]}

== 4. Schuman takes the counts offer: the HDAB checks the permit
Schuman's agreement: FINALIZED
the HDAB has still pulled nothing

== 4. Schuman asks for a push: the HDAB's pipeline pulls and counts, the HDAB pushes the counts into Schuman's bucket
the push took 0.8 s
{"consumerPid":"urn:uuid:…","state":"COMPLETED","format":"HttpData-PUSH","objectKey":"urn:uuid:…"}
Schuman's push transfer: COMPLETED
Schuman's bucket holds schuman-counts/urn:uuid:…: 167 variants, 3843 bytes, only counts; the first lines:
chrom,pos,ref,alt,YRI_carriers,CEU_carriers,CHB_carriers
syn1,1169,C,T,33,42,50
…
the HDAB pulled the genotypes once, transfer COMPLETED

== 4. A second push: the HDAB pulls again, nothing is kept
the same counts, a second object; the HDAB pulled twice
```

## What it answers

The [roadmap](../../docs/ROADMAP.md#the-health-dataspace-demo) asks four
questions. The answers come from the run of 2026-11-28 on images built
from the 1.4 code, and were checked again on 2026-11-29 on images built
from the 1.5 code, with the checks added for 1.5 (the provider's reason
for each refusal, the pulls under the one agreement, nothing sent to
Lux Biobank in step 5, the log lines of step 7; [changelog](CHANGELOG.md)).
Each answer names what the run shows.

| Question | Answer | Evidence in the run |
| --- | --- | --- |
| Can the same data be reached through several channels (Lux Biobank's offer and the HDAB's)? | Yes. One dataset with two offers gives two agreements, and two data users get it by two roads: the lab as a copy, Schuman only as counts. | Step 1: `the lab's agreement: FINALIZED`, and the object `lab-genotypes/{consumerPid}` is byte for byte `genotypes.vcf` (265625 bytes). Step 2: `the HDAB's agreement: FINALIZED`. Step 3: both of Lux Biobank's offers `TERMINATED` for Schuman. Step 4: `schuman-counts/{consumerPid}` holds 167 variants in 3843 bytes, equal to `counts.py` on the file, with no sample id or genotype. |
| Does the HDAB negotiate with Lux Biobank for every new cohort query, or does one agreement cover them? | One agreement covers every pull; each pull is a new transfer, and Lux Biobank checks the HDAB's credentials again at each. There is no query: a push carries no parameters, so another cohort or another count needs its own dataset and offer at the HDAB. | Step 2 makes the one agreement (its id is in `run/pipeline/agreement`). Step 4: `the HDAB pulled the genotypes once` after the first push, `the HDAB pulled twice` after the second, with the same agreement (`hdab_pulls` counts the HDAB's transfers under that agreement, `GET /v1/transfers`). Step 7: after the revocation the HDAB's catalog request to Lux Biobank answers 502, with `the provider answered HTTP 401` in its `detail`, so the next pull would fail too. |
| Does the HDAB negotiate with Lux Biobank for every new access through its pipeline, or for every new data user? | Neither. Each data user agrees with the HDAB only; Lux Biobank never sees Schuman or the lab in the chain. Each access through the pipeline is one new transfer under the HDAB's one agreement. | Step 4: Schuman's permit agreement and its pilot agreement, three pushes and three pulls under the HDAB's one agreement, and still one negotiation between the HDAB and Lux Biobank, `FINALIZED` (step 2). Step 5: the lab's two requests to the HDAB are refused by the HDAB itself; the HDAB starts no transfer and no negotiation with Lux Biobank, and still has that one negotiation. Nothing in Portitor ties the HDAB's agreements to its own agreement ([R-39](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-39)). |
| Do the policies differ, can the HDAB's be less strict, and what can never be wider than what Lux Biobank allowed the HDAB (purpose, users, duration)? | They differ: Lux Biobank asks for an access body, the HDAB for a data user with its data permit. The HDAB's is less strict about who (any member with a permit, not an access body), stricter about how (a permit, a fixed purpose, only counts). Purpose and duration stay within the HDAB's agreement, but by hand only: the script checks them, Portitor does not. Users cannot be limited by Lux Biobank at all. | Step 4, `within_upstream`: both offers `ends … (agreement: 2027-12-31T23:59:59Z)` and `purpose … (agreement: …)` equal. Step 4: no permit → `TERMINATED`; with the HDAB's permit → `FINALIZED`. Step 5: no permit → `TERMINATED`; a permit from Digital Lux Trust → `TERMINATED`, the HDAB's log `credential from an issuer not trusted for its type skipped`. Step 7: the ended pilot → `TERMINATED`. |

## Where Portitor fell short

What this step needed and Portitor does not do yet. Each is an honest
gap, not a bug the run hit.

- **No link between the HDAB's agreements and its own agreement**
  ([R-39](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-39),
  [ADR 0031](../../docs/adr/0031-agreements-that-depend-on-an-upstream-agreement.md),
  Proposed). DSP and ODRL have none, and the research found no existing
  way to follow, so the limit stays by hand: the HDAB writes its offers
  inside its agreement, and only `steps.sh` checks it
  (`within_upstream`). A revoked or ended upstream agreement does not
  end the HDAB's agreements with data users; Schuman's last transfer in
  step 7 ends only because the HDAB itself is revoked.
- **"Users" cannot be limited upstream.** Lux Biobank's agreement says
  nothing of whom the HDAB may pass counts to: ODRL 2.2 has no operand
  for it that Portitor reads. Only the HDAB's own offer limits the users
  (a permit from its issuer).
- **The data permit is a placeholder.** The claims are those of the
  data-permits scenario, `permitId` and `purpose`: no data user name
  beyond the subject, no data set, no destination (the processing
  environment), no conditions. EHDS Art. 68 lists what a permit states,
  and the template of Art. 70 is still to come. The permit's end is the
  credential's `validUntil` (365 days), not tied to the offer's end.
  Nothing checks that the push goes where the permit says (way C, 1.10;
  [research](../../docs/spikes/1.4-destination-matches-permit.md)).
- **One offer per permit.** The HDAB edits its datasets file for each
  permit it grants (here one, written in advance). Its issuer keeps one
  set of claims per participant at a time.
- **The purpose is a term, not a proof**, and the DPV EHDS purposes are
  a draft, not mapped to EHDS Art. 53
  ([R-40](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-40)). The permit's
  `purpose` claim and the ODRL `purpose` are kept equal by hand.
- **The HDAB cannot negotiate on Schuman's behalf** (way D,
  [R-51](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-51),
  [ADR 0032](../../docs/adr/0032-negotiating-on-a-data-users-behalf.md),
  Proposed): it agrees with Lux Biobank for itself, so Lux Biobank never
  learns which data user the counts are for.
- **No query.** A transfer carries no parameters to the pipeline; a new
  cohort query means a new dataset and offer at the HDAB.
- **No secure processing environment** (EHDS Art. 73): a fixed pipeline
  stands in, and the HDAB's data plane waits at most 30 seconds for it
  (fixed in code). The run's push took 0.8 s.
- **Why a transfer was refused is only in the log.** From 1.5 a
  negotiation's view shows `termination`, with who ended it and the
  provider's reason
  ([TD-62](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-62)), and the HDAB
  logs at INFO why it skipped Digital Lux Trust's permit. A transfer's
  view still shows `TERMINATED` with no reason
  ([TD-81](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-81), 1.6), so
  `steps.sh` reads the refusals of step 7 in the HDAB's log
  ([TD-76](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-76)).
- **An issuer not limited by type is trusted for every type**
  ([TD-74](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-74)): the
  scenario names Digital Lux Trust in `PORTITOR_TRUSTED_ISSUER_TYPES`
  too; without that line, the HDAB would accept its data permit.

## Findings

- **No data permit before 1.4**: any member with `role` = `data-user`
  could take the HDAB's offer, the lab too. Closed in this scenario on
  2026-11-28 (step 5).
- **Pull only** (up to 1.0, [TD-10](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-10),
  answered in 1.1): the apps fetched into plain folders. From 1.1 Lux
  Biobank pushes into the lab's own bucket (step 1), and from 1.5 the
  HDAB pushes into Schuman's (step 4); no storage key crosses between
  them, only a token for one transfer.
- **A revoked party left its counter-parties waiting**
  ([TD-47](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-47), fixed in
  1.1). After the revocation, Schuman's connector refuses the HDAB's
  messages, which is right. Up to 1.0 that included the HDAB's
  termination, so Schuman's transfer stayed `REQUESTED` until Schuman
  ended it itself. From 1.1 a termination is accepted from a partner
  whose DCP token is valid and who is the transfer's counter-party, even
  without a valid membership; the transfer ends `TERMINATED` (step 7).
- **The catalog shows every offer to every member**
  ([TD-13](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-13)): Schuman
  sees offers it cannot meet. From 1.4 a dataset may have an access
  policy that hides it; this scenario does not use one, as the same
  dataset is offered to access bodies and to EU processors.

Findings from running it go into issues.
