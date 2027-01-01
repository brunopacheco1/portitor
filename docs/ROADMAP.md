<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# Roadmap

Releases are small and frequent. Each
release is usable on its own and ends with a tag, signed images and a
changelog entry. Version numbers are shared by every component (mono
repo). Each planned item lists its exit criteria, so "done" is
checkable.

## Released

What each release delivered, in one line. The details are in the
[changelog](../CHANGELOG.md) and the [ADRs](adr/README.md); the risks
and debts each release raised or closed are in
[RISKS_AND_TECHNICAL_DEBTS](RISKS_AND_TECHNICAL_DEBTS.md).

| Release | Date | Tag | What it delivered | Changelog |
|---|---|---|---|---|
| 0.0 | 2026-11-11 | none | Spike: Rust chosen after a 3-day bake-off against Quarkus native ([ADR 0002](adr/0002-technology-stack.md)); then the component split ([ADR 0003](adr/0003-component-split.md)) | none |
| 0.1 | 2026-11-12 | v0.1.0 | Repository foundations: licence and REUSE, community files, CI and security scans, signed multi-arch image with SBOM and provenance, the website, OpenSSF Best Practices registered (project 16578) | [0.1.0](../CHANGELOG.md#010---2026-11-12) |
| 0.2 | 2026-11-12 | v0.2.0 | DSP version discovery and catalog (provider), schema-checked messages, DSP TCK in CI, fuzzing; Best Practices **passing**; Scorecard from 6.7 to 7.9 | [0.2.0](../CHANGELOG.md#020---2026-11-12) |
| 0.3 | 2026-11-12 | v0.3.0 | Contract negotiation as provider and consumer in SQLite (ADR 0006), outbox with proof of delivery (ADR 0007), minimal ODRL (ADR 0009), management API; renamed to Portitor (ADR 0008) | [0.3.0](../CHANGELOG.md#030---2026-11-12) |
| 0.4 | 2026-11-13 | v0.4.0 | Transfer process and the built-in HTTP pull data plane behind Data Plane Signaling v1.0-RC4 (ADRs 0013, 0014); Compose demo; RUST-IDIOMS | [0.4.0](../CHANGELOG.md#040---2026-11-13) |
| 0.5 | 2026-11-13 | v0.5.0 | `portitor-identity` (ADR 0015); every DSP request authenticated with DCP (ADR 0016); DCP TCK; first EDC interop test; Simpl-Open spike (ADR 0017, proposed) | [0.5.0](../CHANGELOG.md#050---2026-11-13) |
| 0.6 | 2026-11-14 | v0.6.0 | `portitor-issuer` (ADR 0018); the identity asks an issuer for credentials; credential constraints in policies (ADR 0019); SHACL engine spike | [0.6.0](../CHANGELOG.md#060---2026-11-14) |
| 0.7 | 2026-11-15 | v0.7.0 | Signed schema and vocabulary bundle and our own SHACL Core engine (ADR 0005); datasets harvested into a read copy (ADR 0020); DSP messages checked against shapes | [0.7.0](../CHANGELOG.md#070---2026-11-15) |
| 0.8 | 2026-11-15 | v0.8.0 | Gaia-X: onboarding in the identity (ADR 0021) and compliance credentials in policies (ADR 0022); a Gaia-X job in CI with a local compliance service | [0.8.0](../CHANGELOG.md#080---2026-11-15) |
| 0.9 | 2026-11-15 | v0.9.0 | Operations: liveness and readiness, a `health` subcommand, traces and metrics over OTLP (ADR 0023), the website quickstart | [0.9.0](../CHANGELOG.md#090---2026-11-15) |
| 0.10 | 2026-11-16 | v0.10.0 | Supply chain: cargo-vet in CI, website trust values, upstream reports filed | [0.10.0](../CHANGELOG.md#0100---2026-11-16) |
| 0.11 | 2026-11-17 | v0.11.0 | Security hardening: a fuzz target per parser, request size limits, status list cache, retired keys for rotation, outbox retry rules, threat model review, ADR 0024 proposed | [0.11.0](../CHANGELOG.md#0110---2026-11-17) |
| 0.12 | 2026-11-20 | v0.12.0 | Interoperability and performance: strict policy reading, DSP and DCP fixes checked against EDC, benchmarks published, a panic fails one request, ADR 0025 proposed | [0.12.0](../CHANGELOG.md#0120---2026-11-20) |
| 0.13 | 2026-11-20 | v0.13.0 | API and configuration freeze ([STABILITY](STABILITY.md)); management call that reads a catalog; EDC test on 1.0.0-RC8 with Gaia-X; ADRs 0024, 0025 and 0026 accepted | [0.13.0](../CHANGELOG.md#0130---2026-11-20) |
| 0.14 | 2026-11-21 | v0.14.0 | Release candidate for 1.0: shorter documentation with [OPERATING](OPERATING.md); Roman website; EDC Issuer Service in the EDC test; CI scope and gates; CodeQL gate; OpenSSF Baseline level 1 self-assessment | [0.14.0](../CHANGELOG.md#0140---2026-11-21) |
| 1.0 | 2026-11-24 | v1.0.0 | Stable: the 0.14 release candidate, tried as v1.0.0-rc.1 on 2026-11-22; routes and settings kept until 2.0 ([STABILITY](STABILITY.md)); the demos as self-contained scenarios, with two health scenarios | [1.0.0](../CHANGELOG.md#100---2026-11-24) |
| 1.1 | 2026-11-25 | v1.1.0 | Push transfers by the Data Plane Signaling HTTP profile into the consumer's object storage; `s3://` dataset sources; the provider can always end access (provider routes, membership checked on every request, running downloads cut); suspend and start as consumer; audit line per transfer; ADR 0027 | [1.1.0](../CHANGELOG.md#110---2026-11-25) |
| 1.2 | 2026-11-26 | v1.2.0 | The built-in data plane in its own crate, `portitor-dataplane`, behind ports (no route, setting or image change); the source travels in the DPS start message's `metadata` and stays with the flow; the data plane is told once, after the transfer's write (TD-48); ADR 0028 step 1 | [1.2.0](../CHANGELOG.md#120---2026-11-26) |
| 1.3 | 2026-11-27 | v1.3.0 | Several replicas of each image on one PostgreSQL database (PostgreSQL 16 to 19); coordination through the database with leases and compare-and-swap writes, no lock in one process; SQLite deprecated (removed in 2.0); TD-08, TD-09, TD-50 to TD-58 closed; ADR 0029 | [1.3.0](../CHANGELOG.md#130---2026-11-27) |
| 1.4 | 2026-11-28 | v1.4.0 | Purpose in policies (ADR 0009); access policies per dataset and trusted issuers by credential type (ADR 0019); the identity stops presenting revoked credentials; the issuer replaces a participant's claims; the block on internal addresses, off by default (ADR 0016); TD-13, TD-20, TD-46, TD-60, TD-61, TD-70, TD-71 and R-48 closed | [1.4.0](../CHANGELOG.md#140---2026-11-28) |
| 1.5 | 2026-11-29 | v1.5.0 | Health demo step 3: the HDAB's own issuer and data permit, counts pushed to the data user's object storage, the four questions answered; ADRs 0031 and 0032 proposed (no code); no source file above 1,000 lines; why and when a negotiation ended kept; refusals logged as refusals; less catalog memory with access policies; TD-62, TD-63, TD-72, TD-75 to TD-79 closed | [1.5.0](../CHANGELOG.md#150---2026-11-29) |
| 1.6 | 2026-12-02 | v1.6.0 | Keys and credentials: the identity, issuer and bundle keys may stay in OpenBao (optional; PEM files stay the default) with no verification gap on a key change; the issuer signs outside database transactions; suspend, start again and complete a transfer as provider; why and when a transfer ended kept; the STS may listen on its own port; one type parameter per service; no STS token caching (TD-07, R-29 accepted); ADR 0033; TD-05, TD-11, TD-64, TD-81, R-42 and R-44 closed | [1.6.0](../CHANGELOG.md#160---2026-12-02) |

Older documents cite sections of this file that the table replaced, for
example "ROADMAP 0.11, Decisions on the 0.11 plan". Their full text is in
the Git history of this file, last at commit `0637b72` (2026-11-20).

### Decisions recorded here

Decisions about the plan itself that no ADR or changelog entry holds.

- **One main risk per release** (maintainer, 2026-11-14). For this
  reason the schema registry moved from 0.6 to 0.7 (2026-11-14), the
  hardening release planned as 0.10 was split into 0.10 to 0.13
  (2026-11-15), and the release candidate was split into 0.13 (code
  freeze) and 0.14 (documentation and assurance) (2026-11-20). A
  document that names "0.9 hardening" or "0.10" for key rotation or the
  Baseline self-assessment was written before these moves.
- **Repository settings** (0.1, set by the owner in GitHub). A ruleset
  on `main`: changes only through pull requests; one approval, of the latest
  push, dismissed when new commits are pushed, not tied to a code owner
  (as read from the ruleset on 2026-11-21); the
  branch up to date before merge; signed commits; required status
  checks, by name `CI gate`, `TCK gate`, `Dependencies gate`,
  `Analyze (rust)` and `Analyze (actions)` (from 0.14; [CONTRIBUTING](../CONTRIBUTING.md#required-checks)); no force
  push or deletion. Admin bypass only for merging a
  pull request, because a sole maintainer cannot approve their own
  ([R-02](RISKS_AND_TECHNICAL_DEBTS.md#r-02)). Private vulnerability
  reporting, secret scanning with push protection, Dependabot (weekly;
  tooling updates grouped, runtime dependencies separate), CodeQL. A
  `release` environment with its own secrets; releases start from a
  signed, annotated `v*` tag.
- **The EDC interop test** moved from 0.4 to 0.5, so it first ran with
  real identity (DCP) and not EDC's mock (maintainer, 2026-11-12). To
  save CI minutes it runs on pull requests that change the code and
  nightly (maintainer, 2026-11-13; [TESTING](TESTING.md#what-runs-where)).
- **Upstream reports** are part of the work: what implementing a
  specification shows is reported to its project, and the code that
  works around it links the report (maintainer, 2026-11-13). The list
  is in [RISKS_AND_TECHNICAL_DEBTS](RISKS_AND_TECHNICAL_DEBTS.md#upstream-reports).
- **Reviews before each release** since 0.4: engineering and testing,
  readability, documentation ([RELEASING](RELEASING.md#documentation-review)).
- **1.2 is step 1 of the separate data plane** (maintainer, 2026-11-25).
  Untying the built-in data plane
  ([ADR 0028](adr/0028-separate-pluggable-data-plane.md), step 1) gets
  its own release, as the
  [spike](spikes/1.x-separate-data-plane.md) asked. Done first, the
  permit checks during a transfer are written once, in the control
  plane. Every release planned from 1.2 on moved up by one: purpose and
  data permit became 1.3, and the last planned release is now 1.10.
  Documents written before this date use the old numbers.
- **1.3 is several replicas and PostgreSQL** (maintainer, 2026-11-26).
  The connector is asynchronous and its APIs are stateless; correctness
  must not depend on state held in one process
  ([ARCHITECTURE, principle 14](ARCHITECTURE.md#architecture-principles)).
  A code review on 2026-11-26 found where 1.2 does not meet this yet
  ([TD-08](RISKS_AND_TECHNICAL_DEBTS.md#td-08) and the items it links).
  That work gets its own release right after 1.2. Every release planned
  from 1.3 on moved up by one again: purpose and data permit became
  1.4, and the last planned release is now 1.11. Documents written
  before this date use the old numbers.

### Still open from released versions

- 0.9: the quickstart timed by the maintainer on a clean machine
  (target: under 15 minutes). It was an exit criterion of 0.14 and is
  still not done: one timed run, no new CI job.

The SonarQube Cloud badges of 0.10 and 0.11 are done: SonarQube Cloud
analyses `main` as its main branch (checked 2026-12-02).

## 0.14 Documentation and assurance (release candidate for 1.0; released 2026-11-21 as v0.14.0)

- Documentation simplification (maintainer, 2026-11-20): each fact has
  one home and the other files link to it. The README loses its route
  and settings tables (the OpenAPI files and DEPLOYING hold them);
  DEPLOYING is in deployment order (issuer, identity, connector) with a
  short "first deployment" path at the top
  ([TD-39](RISKS_AND_TECHNICAL_DEBTS.md#td-39)); the released sections
  of this roadmap become one table; closed risks become one line each,
  with a "top risks" box; ARCHITECTURE describes the system as it is,
  not release by release; the ADRs get an [index](adr/README.md).
  What an operator does after the first day (health, logs, metrics,
  backup, key rotation, upgrades) is its own guide,
  [OPERATING](OPERATING.md).
  DEPLOYING is for an operations team; running the demo on a laptop is
  in TESTING (maintainer, 2026-11-18). ADRs, the changelog and the
  spikes are records and are not shortened.
- A "read the code in this order" page,
  [READING-THE-CODE](READING-THE-CODE.md)
  ([R-01](RISKS_AND_TECHNICAL_DEBTS.md#r-01)), and a note in TESTING for
  the four near-copies of the negotiation and transfer logic
  ([TD-42](RISKS_AND_TECHNICAL_DEBTS.md#td-42)).
- One place that says which specification versions Portitor was checked
  against, the Gaia-X Compliance Document and ICAM version among them:
  [ARCHITECTURE, "Specification versions"](ARCHITECTURE.md#specification-versions)
  ([TD-43](RISKS_AND_TECHNICAL_DEBTS.md#td-43)).
- The EDC Issuer Service in the EDC interop test (DCP issuance). Until
  now the test had one issuer, `portitor-issuer`. Its new step 8 adds
  the Issuer Service of EDC IdentityHub 1.0.0-RC8 as a second issuer:
  `portitor-identity` gets a credential from it over DCP; the Portitor
  connector verifies that credential and reads its Bitstring Status
  List; EDC accepts the credential when Portitor's identity presents
  it; after the Issuer Service revokes a credential, its holder is
  refused. The revocation by `portitor-issuer` is now step 9
  ([TESTING](TESTING.md#a-second-issuer-the-edc-issuer-service)). No
  change to Portitor was needed. What the test showed in EDC is
  [R-46](RISKS_AND_TECHNICAL_DEBTS.md#r-46) and
  [R-47](RISKS_AND_TECHNICAL_DEBTS.md#r-47).
- A review of the CI pipeline (maintainer, 2026-11-20), and its
  changes: a pull request that changes only prose no longer builds or
  runs the tests, the TCKs and the dependency checks
  (`scripts/ci_changes.sh`); each of `CI`, `TCK` and `Dependencies`
  ends with one gate job, and only gate jobs are required checks
  ([CONTRIBUTING](../CONTRIBUTING.md#required-checks)); the path
  filters of the EDC, Gaia-X and fuzzing workflows name every file
  those tests read; the release dry run runs on the release pull
  request; a release tag must be on a commit of `main`
  ([RELEASING](RELEASING.md#releasing-a-version)); a CodeQL finding
  fails the CodeQL job.
- The four leftovers of the 0.13 release review: an item of a list
  setting may be at most 4096 bytes; the management call that reads a
  catalog answers 502 when the catalog has no `participantId` or one
  that differs from `counterPartyId`; a finalization event that a
  transfer request settled is no longer counted in
  `portitor.outbox.message.given_up`
  ([ADR 0007](adr/0007-outbox-and-proof-of-delivery.md), note of 0.14);
  the code of the catalog calls is split into smaller modules, with no
  change in behaviour. What an operator must know:
  [OPERATING, "From 0.13 to 0.14"](OPERATING.md#from-013-to-014).
- The website gets an ancient Roman theme built on the two meanings of
  *portitor*, the customs officer and the ferryman (maintainer,
  2026-11-20). An open-licence font may be stored in the repository,
  with credit.
- OpenSSF Best Practices **silver**. Its access continuity criterion is
  covered by the successor set on the maintainer's GitHub account
  (maintainer, 2026-11-20).
- OpenSSF Baseline **level 1** self-assessment, control by control, in
  `docs/SECURITY-ASSURANCE.md`, done last so it assesses the final
  state. The target stays level 1 for 1.0 (maintainer, 2026-11-20;
  [R-05](RISKS_AND_TECHNICAL_DEBTS.md#r-05)).
- Usable as it is (maintainer, 2026-11-15: 1.0 ships the release
  candidate only if what is built can be shown and used): a new user
  runs the website quickstart on a clean machine, and the docs say what
  1.0 does and does not do. The clean-machine run is one timed run by
  the maintainer ([RELEASING](RELEASING.md#releasing-a-version), step
  4). It gets no CI job of its own: `CI` already runs the Compose demo
  (`scenarios/two-party/run.sh`) that the quickstart uses.
- Before 1.0: the trademark and domain check of the name
  ([R-25](RISKS_AND_TECHNICAL_DEBTS.md#r-25)). Done on 2026-11-21: no
  trademark conflict was found, and the maintainer accepted the
  remaining risk. A second maintainer ([R-02](RISKS_AND_TECHNICAL_DEBTS.md#r-02)) does not
  block 1.0.
- Exit: Scorecard at least 8/10; the quickstart runs on a clean machine;
  the EDC interop run with step 8 passes in CI; no open CodeQL alert;
  TD-39 and TD-43 addressed; R-25 done before 1.0 (done, accepted).
- Main risk: a fact lost while cutting; each removed paragraph names
  where its facts still live.

## After 0.14 (plan approved by the maintainer, 2026-11-15)

1.0 is the 0.14 release candidate, with no new features. After it, the
1.x releases add features without breaking the 1.0 API or configuration
(semantic versioning: a breaking change waits for 2.0). As now, each
minor release is one pull request. Each feature gets an ADR before code,
and each format is taken from a specification, EDC or Simpl-Open, never
invented. Each 1.x release ships when its exit criteria pass, not on a
date.

Together, 1.0 to 1.14 are what the project intends to do in the next
twelve months, to the end of 2027 (maintainer, 2026-11-21; renumbered
2026-11-25 and 2026-11-26): 1.0 to 1.7 below, then the EHDS participant functions and
the Simpl-Open tests of "2027" (1.8 to 1.11) and the releases added on
2026-11-26 (1.12 to 1.14). What it does not intend
to do in that time is in "2027", "What Portitor does not plan to do in
this year", in "Later" and in [STABILITY, "What 1.0 does not do"](STABILITY.md#what-10-does-not-do).

The health dataspace demo (see below) grows one step at a time, in
1.1, 1.4 and 1.5. It is a manual test, run with Compose and a runbook,
not a CI job (maintainer, 2026-11-15).

### 1.0 Stable (released 2026-11-24 as v1.0.0)

- The 0.14 release candidate and the "before 1.0" items of 0.14.
- Exit: upgrade notes from 0.9 to 1.0; the website says which APIs and
  settings 1.0 keeps stable.
- Main risk: a breaking change found after the freeze.
- Shipped as 1.0.0-rc.1 (2026-11-22), then 1.0.0 with no API or
  configuration change. Before the tag, all six scenarios passed on
  Linux with the candidate and `cosign verify` passed on its images
  (2026-11-24).

### 1.1 Push to object storage (released 2026-11-25 as v1.1.0)

- Provider push to S3-compatible object storage, a second data plane
  behind the Data Plane Signaling port
  ([TD-10](RISKS_AND_TECHNICAL_DEBTS.md#td-10)). The consumer gives the
  bucket and short-lived credentials in the `dataAddress` of its transfer
  request (DSP 2025-1; Signaling v1.0-RC4 covers provider push). Neither
  specification names an S3 endpoint type, so the ADR reuses EDC's or
  Simpl-Open's ([R-38](RISKS_AND_TECHNICAL_DEBTS.md#r-38)). Each transfer
  method is its own distribution and `format` in the catalog
  (maintainer, 2026-11-13).
- Management API: suspend and start a transfer again
  ([TD-11](RISKS_AND_TECHNICAL_DEBTS.md#td-11)).
- A transfer whose provider was revoked does not stay `REQUESTED`
  forever ([TD-47](RISKS_AND_TECHNICAL_DEBTS.md#td-47); found by the
  hdab-intermediary scenario, maintainer, 2026-11-24).
- An audit log line for each data pull: flow, agreement, consumer DID
  and bytes sent. It needs no user identity
  ([ADR 0025](adr/0025-users-and-roles.md), maintainer, 2026-11-20).
- Demo step 1: the authority (issuer), Lux Biobank and Lux Biomedicine
  Lab. The lab negotiates with Lux Biobank, peer to peer, and Lux Biobank
  pushes the data to RustFS in the lab's network.
- Exit: a push transfer lands in RustFS; pull still passes the DSP TCK,
  the DCP TCK and the EDC interop test.
- Main risk: no S3 data address shared by EDC and Simpl-Open.
- Shipped in 1.1.0:
  - Push, not as planned above: no S3 address crosses between
    participants. The provider pushes over HTTP, as the Data Plane
    Signaling HTTP Transfer Profile says (`HttpData-PUSH`), and the
    consumer's connector streams the data into its own bucket
    (`PORTITOR_PUSH_BUCKET`); a dataset may also live in the provider's
    object storage (`s3://`), still pulled over `/data`
    ([ADR 0027](adr/0027-push-transfers-and-object-storage.md);
    [R-38](RISKS_AND_TECHNICAL_DEBTS.md#r-38) closed,
    [TD-10](RISKS_AND_TECHNICAL_DEBTS.md#td-10) mitigated). The
    two-party scenario pushes into RustFS, and EDC v1.0.0-RC8 asks
    Portitor to push in the EDC interop test, both in CI.
  - Suspend and start again as consumer
    ([TD-11](RISKS_AND_TECHNICAL_DEBTS.md#td-11)).
  - A termination from a revoked partner is accepted
    ([TD-47](RISKS_AND_TECHNICAL_DEBTS.md#td-47)); the
    hdab-intermediary scenario is not run on 1.1 yet.
  - The audit line `data transfer done`, for each pull, push sent and
    push received ([TD-31](RISKS_AND_TECHNICAL_DEBTS.md#td-31), first
    half).
  - Added by the maintainer on 2026-11-24 (ADR 0027, section 7): the
    provider can always end access. Management routes for the
    transfers it runs (`/v1/provided-transfers`), the consumer's
    membership checked again on every `/data` request and while a
    download runs, and running downloads cut on suspend and terminate.
  - The shared process core of "Code quality in 1.x", done before push
    as planned ([TD-42](RISKS_AND_TECHNICAL_DEBTS.md#td-42)).
  - Demo step 1: in `scenarios/hdab-intermediary`, Lux Biobank pushes
    the genotypes into the lab's own RustFS bucket. Written; to be run
    by hand with 1.1 images.

### 1.2 Untangle the data plane (ADR 0028, step 1; released 2026-11-26 as v1.2.0)

- The built-in data plane moves to its own crate, `portitor-dataplane`.
  The connector links it in as before; no route, setting or image
  changes ([ADR 0028](adr/0028-separate-pluggable-data-plane.md),
  decisions 4 and 7).
- The data plane no longer reads the control plane's stores. It asks
  the control plane through ports, among them for the membership check,
  still on every request as in 1.1.
- The source of the dataset goes to the data plane in the `metadata` of
  the DPS start message, as `portitor:source`. So a source URL changed
  by a re-harvest reaches only new transfers.
- Signals to the data plane go out after the transfer's write, recorded
  with it as the outbox records our messages, never inside the retried
  update
  ([TD-48](RISKS_AND_TECHNICAL_DEBTS.md#td-48)). The write takes a
  lease on the transfer in the database; a message for a transfer whose
  step is running gets HTTP 503 with `Retry-After`, as Eclipse EDC
  answers (maintainer, 2026-11-26: no lock in one process).
- The data plane code (1,114 lines in one file in 1.1) is split so no file is above 1,000 lines
  ([R-01](RISKS_AND_TECHNICAL_DEBTS.md#r-01)).
- Exit: all tests, the DSP and DCP TCKs and the EDC interop test pass
  unchanged; `cargo tree` shows that the data plane crate does not
  depend on the connector; the [BENCHMARKS](BENCHMARKS.md#data-plane)
  "Data plane" results are within 10 % of 1.1.
- Main risk: a change of behaviour nobody sees in the transfer service
  and the outbox.
- Tried before the tag: all six scenarios ran on the maintainer's
  Linux laptop on 2026-11-26.

### 1.3 Several replicas and PostgreSQL (released 2026-11-27 as v1.3.0)

Several containers serve one participant on one shared database
(maintainer, 2026-11-26;
[ARCHITECTURE, principle 14](ARCHITECTURE.md#architecture-principles)).

- [ADR 0029](adr/0029-several-replicas.md) "Several replicas" (Accepted
  2026-11-26) sets one pattern for all three images:
  coordination goes through the database, with compare-and-swap writes
  and leases that expire, as Eclipse EDC does with its lease columns and
  `nextNotLeased`; a busy entity answers its caller and does not block
  it (DSP: HTTP 503 with an error body, which EDC retries; a 4xx ends
  EDC's process); a cache in one process only makes things faster and
  never changes an answer.
- The PostgreSQL adapter on the same ports
  ([TD-08](RISKS_AND_TECHNICAL_DEBTS.md#td-08)): `tokio-postgres`
  behind the synchronous store ports, one SQL text for both databases,
  a PostgreSQL migration list per component that starts with the 1.3
  schema, migrations under an advisory lock, PostgreSQL 16 to 19.
  Settings `PORTITOR_DATABASE_URL` and
  `PORTITOR_DATABASE_PASSWORD_FILE`; TLS checks the server's certificate
  and host name.
- **SQLite is deprecated** (maintainer, 2026-11-26): it still works for
  one process, logs a warning at start, and a second process on the
  same file refuses to start. It is removed in 2.0
  ([below](#for-20)). PostgreSQL becomes the documented default:
  DEPLOYING, the demo, the quickstart and the scenarios.
- The gaps the 2026-11-26 code review found, closed with that pattern:
  used token ids in the database
  ([TD-09](RISKS_AND_TECHNICAL_DEBTS.md#td-09)); the dataset read copy
  ([TD-50](RISKS_AND_TECHNICAL_DEBTS.md#td-50)); the issuer's status
  lists ([TD-51](RISKS_AND_TECHNICAL_DEBTS.md#td-51)); cuts of running
  downloads and pushes ([TD-52](RISKS_AND_TECHNICAL_DEBTS.md#td-52));
  the DSP outbox ([TD-53](RISKS_AND_TECHNICAL_DEBTS.md#td-53)); pushes
  resumed only at start
  ([TD-54](RISKS_AND_TECHNICAL_DEBTS.md#td-54)); the rules bundle copy
  ([TD-55](RISKS_AND_TECHNICAL_DEBTS.md#td-55)); scheduled jobs
  ([TD-56](RISKS_AND_TECHNICAL_DEBTS.md#td-56)); the issuer's
  credential outbox ([TD-57](RISKS_AND_TECHNICAL_DEBTS.md#td-57)); the
  DID document during a key rotation
  ([TD-58](RISKS_AND_TECHNICAL_DEBTS.md#td-58)). How each is closed is
  in ADR 0029, decision 6. Two decisions differ from the first text of
  this plan (maintainer, 2026-11-26):
  - **the dataset copy:** the catalog is read from the database on each
    request, as EDC reads its catalog from its asset index, instead of a
    copy generation number that each process checks (D4, option B);
  - **the issuer's status lists:** the process that revokes signs the
    new list in the same transaction and stores it in the database,
    and every replica serves it from there, as EDC IssuerService does,
    instead of a revocation counter that makes each process sign again
    (D5).
- Not in 1.3: a tool that copies a SQLite file into PostgreSQL. It was
  planned for 1.4 and then dropped (maintainer, 2026-11-27;
  [TD-59](RISKS_AND_TECHNICAL_DEBTS.md#td-59)).
- Exit: a test runs two processes of each image on one PostgreSQL
  database, with requests spread over both, and the scenarios pass; one
  process is stopped in the middle and the other finishes its work; the
  DSP and DCP TCKs and the EDC interop test pass unchanged. The store
  tests run on SQLite and on PostgreSQL 16 and 19 in CI, and one DSP
  TCK run uses PostgreSQL. Before the tag the maintainer runs the
  scenarios on PostgreSQL on his laptop, one of them with two
  connectors behind nginx.
- Main risk: a piece of state held in one process that the review did
  not find; the two-process test is the guard.
- Tried before the tag: every scenario passed on the maintainer's Linux
  laptop on 2026-11-27 (Podman 4.9.3, commit `a1e75ee`), among them the
  two-party demo with two connectors behind nginx and
  `run-replicas.sh`; `gaiax-compliance` passed on its second run (the
  container name lookups failed in the first, the aardvark-dns problem
  in TESTING). Benchmark: [BENCHMARKS](BENCHMARKS.md#13-compared-with-12-on-sqlite-and-on-postgresql).

### 1.4 Purpose and data permit in policies (released 2026-11-28 as v1.4.0)

Scope set by the maintainer on 2026-11-27. What shipped:

- An ODRL `purpose` constraint (a left operand of the ODRL 2.2
  vocabulary), with purposes named by Data Privacy Vocabulary (DPV)
  IRIs, the vocabulary HealthDCAT-AP uses for `dpv:hasPurpose`. It is a
  term of the agreement: a request with another purpose is refused
  ([ADR 0009](adr/0009-minimal-odrl-policies.md), amendment in 1.4;
  [TD-12](RISKS_AND_TECHNICAL_DEBTS.md#td-12)). No ICUdata4EU or LNDS
  list of purposes exists to reuse
  ([R-40](RISKS_AND_TECHNICAL_DEBTS.md#r-40)).
- A data permit as a verifiable credential that policies can require.
  The data-permits scenario ran one since 1.0; what it found is fixed:
  - trusted issuers by credential type, `PORTITOR_TRUSTED_ISSUER_TYPES`
    ([R-48](RISKS_AND_TECHNICAL_DEBTS.md#r-48); the safer default waits
    for 2.0, [TD-74](RISKS_AND_TECHNICAL_DEBTS.md#td-74));
  - the issuer replaces a participant's claims with
    `PUT /v1/participants/{did}`
    ([TD-46](RISKS_AND_TECHNICAL_DEBTS.md#td-46)); claims per credential
    request are not built;
  - the identity reads the status lists of its credentials and stops
    presenting a revoked one, so one revoked permit no longer blocks the
    others ([TD-20](RISKS_AND_TECHNICAL_DEBTS.md#td-20)).
- As consumer, the connector accepts a provider's offer with credential
  constraints ([TD-11](RISKS_AND_TECHNICAL_DEBTS.md#td-11), consumer
  part); a dataset's access policy hides it from callers who do not
  meet it ([TD-13](RISKS_AND_TECHNICAL_DEBTS.md#td-13),
  [ADR 0019](adr/0019-credential-constraints.md), amendment in 1.4).
  A catalog request asks every caller for the scopes of all access
  policies, accepted for now
  ([R-50](RISKS_AND_TECHNICAL_DEBTS.md#r-50)).
- Demo step 2: the lab's agreement with Lux Biobank names a purpose; a
  wrong purpose is refused (hdab-intermediary scenario).
- Debts and risks:
  - server-side request forgery: the block on internal addresses,
    off by default in 1.x, on by default in 2.0
    ([R-17](RISKS_AND_TECHNICAL_DEBTS.md#r-17), [below](#for-20));
    a caller's token is checked before its DID is resolved (F-06);
  - negative credential constraints, documented, no code change
    ([R-43](RISKS_AND_TECHNICAL_DEBTS.md#r-43), accepted);
  - the OpenSSF Baseline level 1 self-assessment checked again; two
    GitHub settings are left to the maintainer
    ([R-05](RISKS_AND_TECHNICAL_DEBTS.md#r-05));
  - a repeated first contract request and the outbox's delivery check
    ([TD-60](RISKS_AND_TECHNICAL_DEBTS.md#td-60),
    [TD-61](RISKS_AND_TECHNICAL_DEBTS.md#td-61));
  - from the 1.3 readability review: one helper for the loops that tick
    ([TD-70](RISKS_AND_TECHNICAL_DEBTS.md#td-70)) and one shared
    database wrapper for the identity and the issuer
    ([TD-71](RISKS_AND_TECHNICAL_DEBTS.md#td-71)).
- Moved out or dropped (maintainer, 2026-11-27):
  - the Helm chart moved to
    [1.14](#114-operations-hardening-added-2026-11-26)
    ([TD-39](RISKS_AND_TECHNICAL_DEBTS.md#td-39));
  - the SQLite to PostgreSQL copy tool was dropped, as no deployment
    needs one yet; SQLite is still removed in 2.0
    ([TD-59](RISKS_AND_TECHNICAL_DEBTS.md#td-59));
  - the slower negotiation step on SQLite of 1.3: its cause was
    counted (the new commits of 1.3, not a bug) and it moved to 1.12
    with TD-40 ([TD-73](RISKS_AND_TECHNICAL_DEBTS.md#td-73));
  - the second health scenario, the HDAB as permit authority, needs a
    check that the transfer's destination matches the permit. 1.4 did
    the research only: [what the specifications say](spikes/1.4-destination-matches-permit.md).
    The scenario follows in 1.5 or later.
  - A transfer left REQUESTED when its provider is revoked was fixed in
    1.1 and is closed ([TD-47](RISKS_AND_TECHNICAL_DEBTS.md#td-47)).
- Exit, and how it was met: purpose and permit tested granted and
  refused (unit and integration tests; the hdab-intermediary and
  data-permits scenarios). data-permits runs with step 3 using `PUT`,
  step 4 passing without a deletion and step 5 a refusal. The TCKs
  stayed green: DSP 65 of 65, DCP identity 54, verifier 22, issuer 41
  and 41 with the bundle key ([TESTING](TESTING.md#dsp-conformance-tck)).
  The EDC interop test on v1.0.0-RC8 passed.
- Main risk: DPV purposes may not map one to one to the purposes of the
  EHDS (Article 53). Still open ([R-40](RISKS_AND_TECHNICAL_DEBTS.md#r-40)).
- Tried before the tag: every scenario passed on the maintainer's Linux
  laptop on 2026-11-27 (Podman 4.9.3, images built from commit
  `a6dcaee`, scenario scripts at `11d9fef`), among them the two-party demo with S3, with two
  connectors behind nginx, and `run-replicas.sh`, and the EDC interop
  test. Some runs failed first at a name lookup in the first seconds
  and passed when run again (the aardvark-dns problem;
  [TESTING](TESTING.md#docker-or-podman) has each run).
  Benchmark ([BENCHMARKS](BENCHMARKS.md#14-the-catalog-with-access-policies)):
  without access policies the catalog answers as fast as 1.3.0 (within
  6 %); an access policy on every dataset costs about 1 µs per dataset
  (10,000 datasets: 48 ms instead of 39 ms) and nearly doubles the
  provider's peak memory for 10,000 datasets
  ([TD-78](RISKS_AND_TECHNICAL_DEBTS.md#td-78)).

### 1.5 Data user and HDAB: the HDAB and Schuman Clinical Research (released 2026-11-29 as v1.5.0)

Plan approved by the maintainer on 2026-11-28 (decisions D1 to D9 of
the 1.5 plan, all as recommended). Everything below shipped, except
what is marked moved.

- The HDAB plays the health data access body towards Schuman Clinical
  Research, the data user; the lab and Lux Biobank stay a peer to peer
  agreement (maintainer, 2026-11-15). Schuman Clinical Research needs a
  data permit, issued by the HDAB (EHDS Art. 68), so the HDAB runs its
  own issuer next to the authority's.
- No secure processing environment is built: the HDAB runs a fixed
  pipeline on Lux Biobank's data that produces counts, and pushes that
  output to RustFS in Schuman Clinical Research's infrastructure
  (maintainer, 2026-11-15).
- Agreements that depend on an upstream agreement (way B): the HDAB's
  offer to Schuman Clinical Research cannot be wider than the HDAB's
  agreement with Lux Biobank (purpose, users, duration). A research ADR
  first, after reading DSP 2025-1, ODRL 2.2, EDC, Simpl-Open and
  Tractus-X. Code only if the ADR finds an existing way to follow;
  otherwise the scenario keeps the limit by hand, as step 0 does, and
  the gap is recorded ([R-39](RISKS_AND_TECHNICAL_DEBTS.md#r-39)).
  Result: [ADR 0031](adr/0031-agreements-that-depend-on-an-upstream-agreement.md)
  (accepted 2026-12-01) found no existing way, so no code.
- The HDAB negotiating on a data user's behalf (way D, maintainer,
  2026-11-23): the HDAB asks Lux Biobank for an agreement whose
  assignee is Schuman Clinical Research. Today Lux Biobank refuses it
  (the offer's assignee must be the caller, ADR 0013). A research ADR
  only, no code in 1.5 ([R-51](RISKS_AND_TECHNICAL_DEBTS.md#r-51)).
  Result: [ADR 0032](adr/0032-negotiating-on-a-data-users-behalf.md)
  (accepted 2026-12-01) found no existing way; ADR 0013 stays.
- The DPV EHDS purposes mapped to Article 53, a research note, docs
  only ([R-40](RISKS_AND_TECHNICAL_DEBTS.md#r-40);
  [note](spikes/1.5-dpv-ehds-purposes.md)).
- Demo step 3: the four questions (below) answered by running the demo,
  each with its evidence, and a note of where Portitor fell short.
- One large quality item, no change of behaviour, done first: source
  files above 1,000 lines split, `BundleHarvester::start` and
  `Pool::migrate` split, the catalog handlers in their own module
  ([TD-63](RISKS_AND_TECHNICAL_DEBTS.md#td-63)), with one error type
  for the database ([TD-72](RISKS_AND_TECHNICAL_DEBTS.md#td-72)) and
  the client constructors renamed
  ([TD-75](RISKS_AND_TECHNICAL_DEBTS.md#td-75)).
- Small fixes after the split: why and when a negotiation ended stored
  ([TD-62](RISKS_AND_TECHNICAL_DEBTS.md#td-62)); a partner's refusal
  logged as one, with its reason
  ([TD-76](RISKS_AND_TECHNICAL_DEBTS.md#td-76)); 502, not 400, when an
  issuer cannot be read ([TD-77](RISKS_AND_TECHNICAL_DEBTS.md#td-77));
  the identity's status check names an unknown status bit honestly and
  never checks a REVOKED credential again
  ([TD-79](RISKS_AND_TECHNICAL_DEBTS.md#td-79)).
- Less memory for a catalog with access policies, time-boxed to one
  day; it fit: the provider's peak for 10,000 datasets, each with an
  access policy, went from 200 MB to 143 MB
  ([TD-78](RISKS_AND_TECHNICAL_DEBTS.md#td-78),
  [BENCHMARKS](BENCHMARKS.md#15-the-catalog-checks-access-policies-while-it-reads)).
- Found during 1.5, each with a release: why and when a transfer ended
  ([TD-81](RISKS_AND_TECHNICAL_DEBTS.md#td-81), 1.6); memory after a
  harvest of datasets with access policies
  ([TD-82](RISKS_AND_TECHNICAL_DEBTS.md#td-82), 1.14).
- The catalog's scopes: no code; the 1.5 check is written into the
  entry, which stays Accepted ([R-50](RISKS_AND_TECHNICAL_DEBTS.md#r-50)).
- Moved out (maintainer, 2026-11-28): a negotiation started by the
  provider to [1.9](#19-simpl-open-tests)
  ([TD-35](RISKS_AND_TECHNICAL_DEBTS.md#td-35)); suspend as provider to
  [1.6](#16-keys-and-credentials-released-2026-12-02-as-v160)
  ([TD-11](RISKS_AND_TECHNICAL_DEBTS.md#td-11)); more ODRL operands,
  prohibitions and duties to
  [1.10](#110-data-user-and-hdab-permits-requests-and-the-spe)
  ([TD-12](RISKS_AND_TECHNICAL_DEBTS.md#td-12)); the permit scenario
  (way C, the destination check) to 1.10, after the EHDS permit
  template is adopted.
- Not in 1.5: no UI (the operator UI is in [1.7](#17-users-and-the-data-plane)).
- Exit: the four answers written in the docs with evidence; both ADRs
  Proposed for the maintainer to accept or reject; no source file above
  1,000 lines, tests not counted; the TCKs and the EDC interop test
  stay green.
- Exit, and how it was met: the four answers, each with its evidence,
  and where Portitor fell short are in the
  [hdab-intermediary README](../scenarios/hdab-intermediary/README.md#what-it-answers);
  ADRs 0031 and 0032 are Proposed; the largest source file is 957
  lines, tests not counted. `cargo test` passed on SQLite and
  PostgreSQL (1,384 tests). The TCKs stayed green: DSP 65 of 65, DCP
  identity 54, verifier 22, issuer 41 and 41 with the bundle key
  ([TESTING](TESTING.md#dsp-conformance-tck)).
- Tried before the tag: every scenario and the EDC interop test passed
  on the maintainer's Linux laptop on 2026-11-29 (Podman 4.9.3, images
  built from commit `8f34f67`). Some runs failed first at a name lookup
  and passed when run again (the aardvark-dns problem;
  [TESTING](TESTING.md#docker-or-podman) has each run). Benchmark:
  [BENCHMARKS](BENCHMARKS.md#15-the-catalog-checks-access-policies-while-it-reads).
- Main risk: our design for dependent agreements may not match what EDC
  or Simpl-Open do later.

### 1.6 Keys and credentials (released 2026-12-02 as v1.6.0)

- A signer port with an OpenBao transit adapter (P-256 signing, versioned
  keys; the private key never leaves OpenBao), optional
  ([TD-05](RISKS_AND_TECHNICAL_DEBTS.md#td-05);
  [ADR 0033](adr/0033-key-custody-with-openbao.md)). Done. Two
  maintainer decisions of 2026-12-01 shaped it: the bundle key may be
  in OpenBao too, as its own transit key, never the credential key
  (D2; ADR 0033, "The bundle key"); and the issuer signs outside
  database transactions, so a slow key store holds no transaction
  open (D4; ADR 0033, "Signing outside database transactions").
- Suspend, start again and complete a transfer as provider from the
  management API; the domain already supports it (maintainer,
  2026-11-28; [TD-11](RISKS_AND_TECHNICAL_DEBTS.md#td-11)). Done.
- Found in 1.5: why and when a transfer ended is stored, as for
  negotiations in 1.5 ([TD-81](RISKS_AND_TECHNICAL_DEBTS.md#td-81)).
  Done.
- No STS token or presentation caching: a verifier refuses a token id
  it has seen before, so the cost of DCP per request is accepted
  (maintainer, 2026-12-01;
  [TD-07](RISKS_AND_TECHNICAL_DEBTS.md#td-07),
  [R-29](RISKS_AND_TECHNICAL_DEBTS.md#r-29)). Credential schemas,
  presentation definitions and issuance policies moved to 1.14
  ([TD-14](RISKS_AND_TECHNICAL_DEBTS.md#td-14)).
- Debts and risks assigned to this release (maintainer, 2026-11-26):
  one slow holder delaying the issuer ([R-44](RISKS_AND_TECHNICAL_DEBTS.md#r-44), done); the STS on its own
  port ([R-42](RISKS_AND_TECHNICAL_DEBTS.md#r-42), done); fewer type parameters ([TD-64](RISKS_AND_TECHNICAL_DEBTS.md#td-64), done).
- Exit: a key change in OpenBao with no verification gap (tested).
- Main risk: OpenBao must stay optional.

### 1.7 Users and the data plane

Released 2026-12-04 as v1.7.0. The security release 1.7.1 followed:
serde_json updated, and a JWS with a `crit` header refused
([CHANGELOG](../CHANGELOG.md)). What 1.7 holds:

- Access tokens of the participant's own identity provider on the
  three management APIs, beside the key, with Eclipse EDC's scope
  names, and an audit line that names the caller
  ([ADR 0034](adr/0034-access-tokens-on-the-management-apis.md);
  [TD-04](RISKS_AND_TECHNICAL_DEBTS.md#td-04), [TD-31](RISKS_AND_TECHNICAL_DEBTS.md#td-31)). Done; ADR accepted
  (2026-12-04). The API key is deprecated and is removed in 2.0
  ([ADR 0039](adr/0039-management-api-key-deprecated.md), accepted
  2026-12-04); each component warns at start when it is set.
- The operator console: a fourth, optional image,
  `portitor-console`, nginx behind oauth2-proxy as the Backend for
  Frontend; each person acts with their own token, never the key
  ([ADR 0035](adr/0035-operator-console.md); maintainer decisions D7
  to D11, 2026-12-03). Done; ADR accepted (2026-12-04). No route to list the
  connector's datasets (D10): the connector is a local cache, and the
  provider page shows the harvest jobs
  ([spike](spikes/1.7-where-data-users-find-datasets.md)); a
  dataspace-wide copy is
  [TD-68](RISKS_AND_TECHNICAL_DEBTS.md#td-68), not built in 1.8
  ([ADR 0042](adr/0042-dataspace-registry.md), decision 9).
- Keycloak and the operator console in the manual scenarios
  (two-data-spaces, hdab-intermediary, data-permits with `CONSOLE=1`)
  and DEPLOYING "Users and roles". Done.
- Rate limits per client at the reverse proxy, with a tested example
  ([DEPLOYING](DEPLOYING.md#rate-limits-per-client);
  [R-45](RISKS_AND_TECHNICAL_DEBTS.md#r-45)). Done.
- Research, proposed on 2026-12-03: who calls the data plane
  ([ADR 0036](adr/0036-who-calls-the-data-plane.md),
  [TD-02](RISKS_AND_TECHNICAL_DEBTS.md#td-02)) and token renewal
  ([ADR 0037](adr/0037-token-renewal.md), [TD-10](RISKS_AND_TECHNICAL_DEBTS.md#td-10)), code
  in [1.12](#112-separate-data-plane-added-2026-11-26) together;
  opt-out and consent
  ([ADR 0038](adr/0038-opt-out-and-consent.md), [TD-15](RISKS_AND_TECHNICAL_DEBTS.md#td-15)
  and the consent part of [TD-69](RISKS_AND_TECHNICAL_DEBTS.md#td-69)), code in
  [1.9](#19-simpl-open-tests) only if a standard exists by then.
- Code quality: `Negotiator` split into one handle per topic
  ([TD-65](RISKS_AND_TECHNICAL_DEBTS.md#td-65)); a running pull holds less memory
  ([TD-45](RISKS_AND_TECHNICAL_DEBTS.md#td-45);
  [BENCHMARKS](BENCHMARKS.md#td-45-memory-per-running-pull-17)).
  Done.
- The EDC interop test on EDC's newest release candidate
  ([versions](ARCHITECTURE.md#specification-versions)). Its default
  single-use access token is new risk [R-52](RISKS_AND_TECHNICAL_DEBTS.md#r-52).
- Moved: the user-to-system test against Simpl-Open to
  [1.9](#19-simpl-open-tests), step 3.
- Exit: in data-permits with `CONSOLE=1`, a person with write scopes
  negotiates and transfers through the console, a person with read
  scopes is refused with the scope it lacks, and the audit line names
  both.
- Main risk: only Keycloak is tested as identity provider (ADR 0034,
  ADR 0035, "Not verified").

### Code quality in 1.x

From the [2026-11-18 review](reviews/2026-11-18-specifications-and-code-quality.md)
(maintainer, 2026-11-18: all of them, in 1.x). They change no behaviour,
API or setting. Each goes into the plan of a 1.x release, at most one
large item per release, so a regression is easy to trace. Each item is
a debt with a release (maintainer, 2026-11-26): files above 1,000 lines
in 1.5 ([TD-63](RISKS_AND_TECHNICAL_DEBTS.md#td-63)), simpler types in
1.6 ([TD-64](RISKS_AND_TECHNICAL_DEBTS.md#td-64)), `Negotiator` in 1.7
([TD-65](RISKS_AND_TECHNICAL_DEBTS.md#td-65), done), the Helm chart in 1.14
([TD-39](RISKS_AND_TECHNICAL_DEBTS.md#td-39); moved from 1.4 by the
maintainer, 2026-11-27). The 1.3 readability review (2026-11-26) adds
small items, suggested next to them and to be confirmed: a loop helper
and a shared database wrapper, done in 1.4 ([TD-70](RISKS_AND_TECHNICAL_DEBTS.md#td-70),
[TD-71](RISKS_AND_TECHNICAL_DEBTS.md#td-71)), one database error type in 1.5 with the file
split ([TD-72](RISKS_AND_TECHNICAL_DEBTS.md#td-72)), and more long files and functions for that
split ([TD-63](RISKS_AND_TECHNICAL_DEBTS.md#td-63)).

- One shared core for the negotiation and transfer logic, as provider
  and as consumer, in place of the four near-copies; the in-memory
  stores move out of the production code into the tests
  ([TD-42](RISKS_AND_TECHNICAL_DEBTS.md#td-42)). Done on the 1.1
  branch: `crates/portitor-dsp/src/process.rs` and
  `crates/portitor-connector/src/test_stores.rs`.
- No source file above 1,000 lines, tests not counted: `auth/dcp.rs`,
  the issuer's and the identity's `store.rs`, `dcp/bundle.rs`,
  `runtime/http.rs` and the connector's `lib.rs` are split by topic,
  and so are the long functions `BundleHarvester::start` and
  `Pool::migrate` ([R-01](RISKS_AND_TECHNICAL_DEBTS.md#r-01), [TD-63](RISKS_AND_TECHNICAL_DEBTS.md#td-63)).
- Small items from the 1.3 readability review: one `spawn_every` helper
  for the loops that tick ([TD-70](RISKS_AND_TECHNICAL_DEBTS.md#td-70)), one database wrapper for the
  identity and the issuer ([TD-71](RISKS_AND_TECHNICAL_DEBTS.md#td-71)), one error type for the
  database and the stores ([TD-72](RISKS_AND_TECHNICAL_DEBTS.md#td-72)).
- Simpler types, done in 1.6: one type parameter on each service (was
  `ProviderService<S, D, C, E>`); the macros that wrote message types
  replaced by plain code, the two left explained with their output in
  RUST-IDIOMS ([R-01](RISKS_AND_TECHNICAL_DEBTS.md#r-01), [TD-64](RISKS_AND_TECHNICAL_DEBTS.md#td-64)).
- `Negotiator` split by topic, done in 1.7: one handle each for
  negotiations, transfers as consumer and as provider, the harvest,
  other providers' catalogs and the outbox loop, in
  `crates/portitor-connector/src/handles/`
  ([R-01](RISKS_AND_TECHNICAL_DEBTS.md#r-01), [TD-65](RISKS_AND_TECHNICAL_DEBTS.md#td-65)).
- A Helm chart for the three images, next to the Compose example
  ([TD-39](RISKS_AND_TECHNICAL_DEBTS.md#td-39)).
- Exit, for each item: the unit tests, the DSP and DCP TCKs and the EDC
  interop test pass unchanged; the C4 diagrams, RUST-IDIOMS and the
  "read the code in this order" page name the new files and types. For
  the Helm chart: the demo dataspace runs from it on a local cluster,
  and DEPLOYING explains it.
- Main risk: a refactoring that changes behaviour unseen. The TCKs and
  the interop test are the guard, so no item starts while one of them
  is red.

### Research before code

Docs only: a standards check, then an ADR the maintainer accepts or
rejects. It runs beside the releases.

| Topic | Needed by |
| --- | --- |
| Several dataspaces ([TD-03](RISKS_AND_TECHNICAL_DEBTS.md#td-03)) | Accepted in 0.13 ([ADR 0024](adr/0024-several-data-spaces.md)) |
| Users and roles ([TD-04](RISKS_AND_TECHNICAL_DEBTS.md#td-04)) | Accepted in 0.13 ([ADR 0025](adr/0025-users-and-roles.md)); code done in 1.7 ([ADR 0034](adr/0034-access-tokens-on-the-management-apis.md)) |
| Who calls the data plane ([TD-02](RISKS_AND_TECHNICAL_DEBTS.md#td-02)) | [ADR 0036](adr/0036-who-calls-the-data-plane.md) proposed in 1.7; code in 1.12 |
| S3 data address | Answered in 1.1: none is needed ([ADR 0027](adr/0027-push-transfers-and-object-storage.md)) |
| Agreements that depend on an upstream agreement ([R-39](RISKS_AND_TECHNICAL_DEBTS.md#r-39)) | 1.5: [ADR 0031](adr/0031-agreements-that-depend-on-an-upstream-agreement.md) Accepted (2026-12-01); no existing way found, the limit stays by hand |
| Consent and opt-out ([TD-15](RISKS_AND_TECHNICAL_DEBTS.md#td-15)) | [ADR 0038](adr/0038-opt-out-and-consent.md) proposed in 1.7; code in 1.9, only if a standard exists |
| How schemas are published ([TD-01](RISKS_AND_TECHNICAL_DEBTS.md#td-01)) | with TD-03 |
| A dataspace's policy rules as SHACL shapes in the bundle (maintainer, 2026-11-18; [TD-32](RISKS_AND_TECHNICAL_DEBTS.md#td-32)) | 1.4 |
| Spike: how a data access application is submitted and reviewed, and how the outcome reaches the connectors, for the HDAB as permit issuer and as intermediary (maintainer, 2026-12-03; [TD-83](RISKS_AND_TECHNICAL_DEBTS.md#td-83)) | 1.10, before the permit code |
| Spike: the contract negotiation state machine written out in DSP terms, every state and every transition, and a check that the stored data matches it (maintainer, 2026-11-21) | Done 2026-11-25 ([spike](spikes/1.x-negotiation-state-machine.md)): states and stored data match DSP; gaps G1 to G6 and their next steps are in the spike; G1 and G2 done in 1.4 ([TD-60](RISKS_AND_TECHNICAL_DEBTS.md#td-60), [TD-61](RISKS_AND_TECHNICAL_DEBTS.md#td-61)), G5 and G6 in 1.5 ([TD-62](RISKS_AND_TECHNICAL_DEBTS.md#td-62)), G3 accepted ([TD-49](RISKS_AND_TECHNICAL_DEBTS.md#td-49)) |

### The health dataspace demo

Four participants and an authority (maintainer, 2026-11-15), modelled on
a health data access body (HDAB) and the ICUdata4EU ICU dataspace. The
names are made up, each modelled on a Luxembourg institution
(maintainer, 2026-11-23). The authority, Digital Lux Trust, governs the
dataspace: it runs the issuer and publishes the bundle, the minimal
trust and semantics, and grants no data access; it is not the HDAB
(maintainer, 2026-11-23). Lux Biobank, a data holder, holds genotypes.
Lux Biomedicine Lab, a data user, asks Lux Biobank directly, peer to
peer (the EHDS does not exclude it); Lux Biobank pushes the data to
object storage (RustFS) in the lab's own infrastructure. The HDAB plays
the access body towards Schuman Clinical Research, another data user:
the HDAB issues its data permit, runs a fixed pipeline on Lux Biobank's
data that produces counts, and pushes that output to RustFS in Schuman
Clinical Research's infrastructure. No secure processing environment
(SPE) is built; the pipeline stands in for one (maintainer, 2026-11-15).
The demo must answer, by running it:

- can the same data be reached through several channels (Lux Biobank's
  offer and the HDAB's)?
- does the HDAB negotiate with Lux Biobank for every new cohort query,
  or does one agreement cover them?
- does the HDAB negotiate with Lux Biobank for every new access through
  its pipeline, or for every new data user?
- do Lux Biobank's and the HDAB's policies differ, and can the HDAB's be
  less strict because its environment is safer? What can never be wider
  than what Lux Biobank allowed the HDAB (purpose, users, duration)?

Step 0 runs on v1.0.0-rc.1 as it is, with pull transfers and synthetic
genotypes, and gives the first answers:
the [hdab-intermediary](../scenarios/hdab-intermediary/README.md)
scenario (maintainer, 2026-11-23). Steps 1 to 3 update it as 1.1, 1.4
and 1.5 land.

Checked against the EHDS (Regulation (EU) 2025/327, 2026-11-15): for
secondary use a data user applies to the HDAB, which issues a data
permit (Art. 67, 68); pseudonymised data is processed only in an SPE,
and only non-personal data can be downloaded (Art. 73); most of it
applies from March 2029.

#### More health scenarios (maintainer, 2026-11-23)

Each one becomes a folder in `scenarios/`. Before the next ones are
built, the ways to set up the relationship between data user, HDAB and
data holder are compared, with pros and cons (maintainer, 2026-11-23).

| Scenario | What it shows | Runs on |
| --- | --- | --- |
| The HDAB as permit authority | The HDAB only issues the data permit; the holder checks it at negotiation and sends the data where the permit says | 1.10, after the EHDS permit template is adopted; needs a destination check ([research, 1.4](spikes/1.4-destination-matches-permit.md)) |
| The HDAB on a data user's behalf | The HDAB negotiates with the holder for a data user | not built: no delegation the holder can check exists ([ADR 0032](adr/0032-negotiating-on-a-data-users-behalf.md), accepted 2026-12-01) |
| A mixed data space | One participant runs Eclipse EDC instead of Portitor, in the health story | 1.0 |
| The holder withdraws its dataset | New negotiations fail, existing agreements keep their data (ADR 0020) | 1.0 |
| Cross-border | A data user in another Member State, with its own authority, issuer and bundle; how HealthData@EU links national nodes is read first | partly 1.0 (several trusted issuers) |
| A foreign issuer (maintainer, 2026-11-24) | Lux Biobank trusts an issuer of another Member State next to Digital Lux Trust, and what that issuer may then issue ([R-48](RISKS_AND_TECHNICAL_DEBTS.md#r-48)) | 1.0 |
| A holder without its own connector | A small holder puts its data with the HDAB, which publishes it; the legal side is read first | 1.0 |
| Opt-out | A person's opt-out of secondary use (EHDS Art. 71) changes the data before it leaves | 1.10, research first |

#### Ways to link data user, HDAB and holder (maintainer, 2026-11-23)

Six ways, compared with pros and cons in a
[design note](https://claude.ai/artifact/W9SXQmmRXXDsibZhz38c36). They are
explored one at a time, in this order; each ends with a short note of
what worked and what did not, and a demo or an ADR where it earns one
(maintainer, 2026-11-23).

| Order | Way | Who the holder checks, where the data goes | Status |
| --- | --- | --- | --- |
| 1 | A. The HDAB as intermediary | the HDAB; data to the HDAB, results to the user | done: `scenarios/hdab-intermediary` |
| 2 | F. Permit-gated peer to peer | the user's credential; data to the user (non-personal data only, EHDS Art. 73(2)) | explored on 1.0: `scenarios/data-permits`, placeholder permit claims; findings [R-48](RISKS_AND_TECHNICAL_DEBTS.md#r-48), [TD-20](RISKS_AND_TECHNICAL_DEBTS.md#td-20), [TD-46](RISKS_AND_TECHNICAL_DEBTS.md#td-46) |
| 3 | C. Permit credential, data to the SPE | the user's permit; data into the SPE the permit names | 1.10, after the permit template is adopted; needs a destination check |
| 4 | E. The trusted holder runs the SPE (EHDS Art. 72) | the user's permit; data stays, results leave | needs 1.4; the SPE is outside Portitor |
| 5 | B. Chained agreements | the HDAB; its offers held inside its agreement | 1.5: [ADR 0031](adr/0031-agreements-that-depend-on-an-upstream-agreement.md) Accepted (2026-12-01), no existing way found; the limit stays by hand ([R-39](RISKS_AND_TECHNICAL_DEBTS.md#r-39)) |
| 6 | D. The HDAB on the user's behalf | a delegation and the user's permit | 1.5: [ADR 0032](adr/0032-negotiating-on-a-data-users-behalf.md) Accepted (2026-12-01), no existing way found; stays refused (ADR 0013, [R-51](RISKS_AND_TECHNICAL_DEBTS.md#r-51)) |

## 2027: EHDS participant functions and Simpl-Open tests (planned 2026-11-21)

The maintainer asked for the roadmap to cover what a participant of an
EHDS-interoperable dataspace may need, with tests against Simpl-Open,
as about one year of work (maintainer, 2026-11-21). This section is that
year: the releases after 1.7, to the end of 2027. Like the 1.x plan, each
release ships when its exit criteria pass, not on a date, and each
feature starts with research and an ADR.

### What the sources say (read 2026-11-21)

| Fact | Source |
| --- | --- |
| For secondary use, a data user applies to the HDAB, which issues a data permit (Art. 67, 68) or answers a data request with anonymised statistics (Art. 69). Pseudonymised data is processed only in a secure processing environment (Art. 73). Most of it applies from March 2029. | Regulation (EU) 2025/327, checked 2026-11-15 |
| The HDAB keeps a national dataset catalogue (Art. 77). Article 77(4) leads to an implementing act on the minimum metadata of a dataset description. Its staff working document, sent to the Council on 6 November 2026, names HealthDCAT-AP. | [Council ST 15505/26](https://data.consilium.europa.eu/doc/document/ST-15505-2026-INIT/en/pdf) (SWD(2026) 342) |
| Datasets can carry a data quality and utility label (Art. 78); people can opt out of secondary use (Art. 71). | Regulation (EU) 2025/327 |
| HealthData@EU, the cross-border infrastructure, connects national contact points through dispatchers and eDelivery access points: "Messaging is based on ebMS3 ... and its payload-agnostic AS4 Conformance Profile", with Domibus as reference. Metadata is HealthDCAT-AP. It does not name DSP, DCP, connectors or Simpl. | [TEHDAS2 D7.3](https://tehdas.eu/wp-content/uploads/2026/05/d7.3-technical-specification-for-health-data-access-bodies-on-the-implementation-of-the-common-it-infrastructure.pdf), sections 4.1, 5.1, 6 ([ADR 0025](adr/0025-users-and-roles.md)) |
| The HealthData@EU central platform is open source (EUPL-1.2) since release 3 (March 2025). Its Health Data Dispatcher replaced the "EHDS2 Pilot connector" and talks AS4 only. | [EC Digital Building Blocks, 2025-03-27](https://ec.europa.eu/digital-building-blocks/sites/pages/viewpage.action?pageId=887383631), [code.europa.eu/healthdataeu](https://code.europa.eu/healthdataeu/healthdataeu-eu-dataset-catalogue) |
| Simpl-Open: Gdynia (4.0) released July 2026; Hamburg (4.1.0) released 2026-11-05 ([ADR 0017](adr/0017-simpl-open.md#running-a-governance-authority-locally)); Innsbruck (5.0, target Q4 2026) planned. The development status page names no DSP version, sandbox or conformance kit. Its connector is built on EDC, behind a Tier 2 gateway with mutual TLS and an "ephemeral proof". | [Development status](https://simpl-programme.ec.europa.eu/documentation/development-status), [ADR 0017](adr/0017-simpl-open.md) |

Not verified yet: D7.3 beyond its first third (an end-to-end test
framework and an ITB conformance use case are mentioned in its annexes)
and the date of the EHDS implementing acts. Each ADR below reads them
first.

So two worlds meet in a health dataspace: participants sharing data
peer to peer (DSP and DCP, where Portitor sits) and the HDAB and
HealthData@EU (AS4, applications and permits). Portitor's place is the
first, with clean hand-overs to the second.

### 1.8 Data holder: describe datasets the EHDS way

- Dataset descriptions that meet the minimum metadata of the Art. 77(4)
  implementing act, in HealthDCAT-AP, checked with its SHACL shapes
  (today release 8; 1.8 moves the demo bundle to release 9,
  maintainer, 2026-12-22). The holder sends
  the same description to the HDAB's catalogue; how it is sent depends
  on the HDAB, so the ADR first asks which national catalogues take
  DCAT-AP harvest.
- The data quality and utility label (Art. 78): a spike on the draft
  implementing act, then an ADR, before any decision (maintainer,
  2026-12-06). Never a field of our own. Done; the ADR is accepted:
  [spike](spikes/1.8-data-quality-and-utility-label.md),
  [ADR 0044](adr/0044-data-quality-and-utility-label.md).
- The minimum elements of 2026/2098 checked by a shape of our own in
  the demo bundle, on top of the HealthDCAT-AP release 9 shapes
  (maintainer, 2026-12-06 and 2026-12-22). Which elements it requires is
  in [ADR 0040](adr/0040-ehds-dataset-descriptions.md), decisions 2
  and 3.
- Debts and risks assigned to this release (maintainer, 2026-11-26):
  how schemas and vocabularies are collected ([TD-01](RISKS_AND_TECHNICAL_DEBTS.md#td-01)); more
  harvest sources, bundle expiry and bundle key
  rotation ([TD-16](RISKS_AND_TECHNICAL_DEBTS.md#td-16), [TD-67](RISKS_AND_TECHNICAL_DEBTS.md#td-67), closes [R-22](RISKS_AND_TECHNICAL_DEBTS.md#r-22)).
  Checks of other participants' catalogs, assigned here too, are not in
  1.8 ([ADR 0042](adr/0042-dataspace-registry.md), Consequences).
- Harvest sources (maintainer, 2026-12-05). Harvest stays what
  [ADR 0020](adr/0020-dataset-harvest.md) says: the connector pulls
  its own provider's datasets, each with its offers, into a read copy.
  New in 1.8: the source is JSON-LD with its `@context`, read from a
  file or a URL, chosen in the settings. No Turtle, and no catalogue
  API (CKAN, SPARQL). The URL points to a catalogue of the same
  organisation, never to a central one; offers come with the dataset,
  and the connector does not join datasets and offers. An HDAB or the
  Genome EDIC receives the descriptions of the holders it represents
  and most likely sets its own offers; how that relates to its data
  permits is for [1.10](#110-data-user-and-hdab-permits-requests-and-the-spe).
  The URL is the operator's choice, so the rule for internal
  addresses does not apply to it, as for the bundle URL
  (`crates/portitor-runtime/src/internal_addresses.rs`).
- A dataspace-wide registry (maintainer, 2026-12-05 and 2026-12-22): a
  list of the members' DSP catalogs, in its own optional image,
  `portitor-registry`
  ([ADR 0042](adr/0042-dataspace-registry.md),
  [TD-68](RISKS_AND_TECHNICAL_DEBTS.md#td-68)). A consumer finds a
  provider there and negotiates with it directly. It holds no copy of
  the datasets, offers no search and does not check the
  members' descriptions; a copy comes only when a user needs one search
  over all members, with a new ADR. **1.8 does not wait for it**
  (maintainer, 2027-01-01): if the image is not ready, it comes with the
  next release. The console shows such a list, and negotiates at the
  address a dataset's distribution names, in 1.8 in any case.
- The block on internal addresses, when on, covers calls to providers
  too (maintainer, 2026-12-22; ADR 0042, decision 10;
  [R-17](RISKS_AND_TECHNICAL_DEBTS.md#r-17)).
- Also in this release (maintainer, 2026-12-05; proposed by the 1.7
  integrator): a JWS with a `crit` header refused
  ([TD-87](RISKS_AND_TECHNICAL_DEBTS.md#td-87)), shipped earlier, in
  1.7.1; one presentation
  query for all the credentials a policy needs, so an EDC consumer
  with its default single-use token can negotiate
  ([R-52](RISKS_AND_TECHNICAL_DEBTS.md#r-52)); a check of the
  console's calls against the OpenAPI files
  ([TD-85](RISKS_AND_TECHNICAL_DEBTS.md#td-85)).
- ADRs proposed on 2026-12-06 (status in the
  [index](adr/README.md)):
  [0040](adr/0040-ehds-dataset-descriptions.md) EHDS descriptions,
  [0041](adr/0041-harvest-json-ld-from-a-file-or-url.md) harvest
  sources, [0042](adr/0042-dataspace-registry.md) registry,
  [0043](adr/0043-bundle-expiry-and-key-rotation.md) bundle expiry and
  key rotation, [0044](adr/0044-data-quality-and-utility-label.md) the
  Art. 78 label, [0045](adr/0045-one-presentation-query-per-request.md)
  one presentation query per DSP request (R-52).
- Order: research and ADRs first (EHDS descriptions, harvest
  sources, registry, bundle expiry and key rotation; a spike on the
  Art. 78 label); R-52 and
  TD-85 meanwhile, one pull request each.
- What the sources say (read 2026-12-05):
  - The Art. 77(4) act is adopted: [Implementing Regulation (EU)
    2026/2098](https://eur-lex.europa.eu/legal-content/EN/TXT/?uri=OJ%3AL_202602098)
    of 18 September 2026, applies from 26 March 2029. Its annex lists
    27 elements by name, based on HealthDCAT-AP, with no release
    number. Release 9 came out in December 2026 with a new namespace
    ([ADR 0040](adr/0040-ehds-dataset-descriptions.md) has the facts for
    release 9; those below are for release 8).
  - The HealthDCAT-AP release 8 public shapes
    ([public-shapes.ttl](https://data.health.europa.eu/healthdcat-ap/releases/release-8/html/shacl/HealthDCAT-AP_validator/config/rdf-validator/ehds/shapes/public-shapes.ttl))
    have no `sh:path` for 7 of the 27 elements (`dct:language`,
    `dct:spatial`, `dct:temporal`, `dct:provenance`,
    `prov:wasGeneratedBy`, `dct:type`, `dct:conformsTo`). The file
    imports the DCAT-AP 3.0.0 shapes, not yet read. So passing those
    shapes may not show that a description has every element.
  - HealthDCAT-AP has no property for the Art. 78 label yet. Its own
    implementing act is a draft, open for feedback until 4 January
    2027 (Have Your Say, initiative 18853).
  - In HealthDCAT-AP, `odrl:hasPolicy` sits on the Distribution and is
    optional; in DSP the offer sits on the Dataset. A central health
    catalogue describes datasets; it does not hold DSP offers.
- Exit: a description of the demo's dataset passes the HealthDCAT-AP
  release 9 shapes, and the EU ITB validator once it runs release 9 (on
  2026-12-22 it still ran release 8), and lists each minimum element of
  2026/2098 that is true for it.
- Main risk: HealthDCAT-AP changes after this release (the act links
  to its latest release, not a fixed one).

### 1.9 Simpl-Open tests

Replaces the "Simpl-Open" item of "Later": no shared sandbox exists, so
the test runs Simpl-Open locally from its public code. The plan follows
the maintainer's answers to [ADR 0017](adr/0017-simpl-open.md#maintainers-answers-2026-11-21)
(2026-11-21).

- Step 1, the protocol: a DSP-level test against Simpl-Open's connector,
  `connector-be`, in its own local mode (mocked identity attributes, no
  Tier 2 gateway). Catalog, negotiation and transfer, both directions.
  Portitor sends Simpl's JSON token only in the test build. It needs no
  governance authority and no Kubernetes. It confirms on the wire the
  DSP version `connector-be` speaks (its 1.3.0 tag notes say 2025-1).
- Step 2, the way in: a Compose file, built in this release, runs the
  governance authority components the Tier 2 handshake needs from
  Simpl-Open's published images, plus a Tier 2 gateway in front of
  Portitor. Portitor gets an x509 certificate and identity attributes
  from it and is called through that gateway. Not Simpl-Open's Helm
  install: it needs Argo CD, Kubernetes 1.33 with several add-ons and
  about 8 CPU and 32 GB RAM for the authority alone, too much for a
  local test (maintainer, 2026-11-21;
  [ADR 0017](adr/0017-simpl-open.md#running-a-governance-authority-locally)).
  The component list comes from Simpl-Open's `authority-iaa` chart when
  the file is built. Before step 2: the maintainer reviews the "trusted
  Simpl gateway" adapter again (ADR 0017, answer 3, deferred) and it
  gets its own ADR.
- Step 3, users: the user-to-system test against Simpl-Open, which has
  implemented user-to-system actions (maintainer, 2026-11-20), with the
  access tokens of 1.7 (ADR 0034); moved from 1.7.
- Consent and opt-out: the code of
  [ADR 0038](adr/0038-opt-out-and-consent.md), only if a standard for
  asking a register of decisions by persons exists by then
  ([TD-15](RISKS_AND_TECHNICAL_DEBTS.md#td-15), consent part of
  [TD-69](RISKS_AND_TECHNICAL_DEBTS.md#td-69)). The EHDS opt-out applies
  from 26 March 2029 (Art. 71 and Art. 105).
- Debts and risks assigned to this release (maintainer, 2026-11-26):
  a provider in several dataspaces ([TD-03](RISKS_AND_TECHNICAL_DEBTS.md#td-03)); Simpl-Open facts
  checked again ([R-24](RISKS_AND_TECHNICAL_DEBTS.md#r-24)); TLS inside the services, with mutual TLS
  ([TD-19](RISKS_AND_TECHNICAL_DEBTS.md#td-19)); the ADR on Simpl-Open features beyond the protocols:
  mutual TLS and the API gateway ([TD-69](RISKS_AND_TECHNICAL_DEBTS.md#td-69)).
- A negotiation started by the provider, if Simpl-Open needs it
  (moved from 1.5 by the maintainer, 2026-11-28;
  [TD-35](RISKS_AND_TECHNICAL_DEBTS.md#td-35)).
- A CI job only if the Simpl-Open stack fits a runner; otherwise a
  runbook, like the demo. Step 1 should fit; step 2 is checked once the
  Compose file exists.
- Exit: steps 1 and 2 pass, or each failure is written down with its
  cause; STABILITY says what was tested, with which Simpl-Open release.
  No upstream reports or questions: Portitor watches Simpl-Open's
  releases only (maintainer, 2026-11-17 and 2026-11-21).
- Main risk: Simpl-Open publishes and tests only its Helm install, so
  the Compose file can break with each Simpl-Open release, or a needed
  component may not run outside Kubernetes. Then step 2 waits, and the
  step that failed is written down.
- Watch, at each Simpl-Open release until 1.9 starts (maintainer,
  2026-11-21): which protocol "SSI Tier 2" (planned for Innsbruck, 5.0)
  uses between agents. Today Simpl-Open uses OpenID4VP only for people
  signing in (Tier 1, a Keycloak extension with a walt.id verifier).
  If agents move to DCP, the gateway adapter is no longer needed; if
  they move to OpenID4VP, ADR 0017 is reviewed.

### 1.10 Data user and HDAB: permits, requests and the SPE

Builds on 1.4 (data permit as credential) and 1.5 (the HDAB and Schuman Clinical Research).

- Spike first (maintainer, 2026-12-03;
  [TD-83](RISKS_AND_TECHNICAL_DEBTS.md#td-83)): how a data user's
  application is submitted and reviewed, and how the HDAB's decision
  reaches the issuer, the holder's offers and the agreements. It covers
  both health scenarios, the HDAB as permit issuer (`data-permits`) and
  as intermediary (`hdab-intermediary`), and reads the Art. 70
  application form and TEHDAS2's application system specification
  (D6.4) first. Portitor still runs no application portal.
- Data permit life cycle: validity, change and withdrawal of a permit
  (Art. 68) end the agreements and transfers that rely on it, through
  the status list Portitor already checks.
- Data request (Art. 69): the HDAB answers with anonymised statistics only;
  the policy says so and the transfer refuses anything else.
- Hand-over to a secure processing environment (Art. 73): Portitor
  pushes the data into an SPE the operator runs, and only the output
  leaves it. Portitor builds no SPE.
- The permit scenario, way C (moved from 1.5 by the maintainer,
  2026-11-28): the holder checks that a transfer's destination matches
  the permit. It waits for the EHDS permit template under Art. 70 to be
  adopted (draft implementing regulation `Ares(2026)9764418`, adoption
  due by 26 March 2027), because the draft has no DID or endpoint field
  and a destination check now would be our own format
  ([research, 1.4](spikes/1.4-destination-matches-permit.md)). Working
  answer until then: the data user negotiates with its own permit.
- More ODRL left operands, prohibitions and duties, after a check of
  what the EHDS permit and HealthData@EU use (moved by the maintainer,
  2026-11-28; [TD-12](RISKS_AND_TECHNICAL_DEBTS.md#td-12)).
- Opt-out (Art. 71): proposed in [ADR 0038](adr/0038-opt-out-and-consent.md)
  (1.7), with consent; its code is in 1.9, only if a standard exists.
- Exit: the demo's four questions run again with permits that change and
  end; the opt-out ADR is accepted or rejected.
- Main risk: national rules on opt-out differ; there may be nothing
  common to build.

### 1.11 Hand-over to HealthData@EU

Research first; code only if the ADR finds a hand-over worth building.

- How a Portitor participant meets HealthData@EU: does the HDAB need
  anything from it beyond the HealthDCAT-AP descriptions of 1.8? Read
  D7.3 in full, the central platform's code and its test framework.
- Options to weigh: none (the HDAB does it all), the HDAB harvesting
  Portitor's DSP catalog, or Portitor talking to an AS4 access point.
  AS4 is not planned: a second protocol stack is a large step and needs
  the maintainer's yes.
- Exit: the ADR, accepted or rejected; the ITB conformance tests, if
  public, run against what 1.8 publishes.
- Main risk: HealthData@EU and the dataspace protocols stay apart, so a
  bridge serves no one yet.

### 1.12 Separate data plane (added 2026-11-26)

Every risk and debt that needs work gets a release (maintainer,
2026-11-26). 1.12 to 1.14 hold what fits no earlier release.

- Steps 2 to 4 of [ADR 0028](adr/0028-separate-pluggable-data-plane.md):
  signaling over HTTP and registration, the separate image, interop with
  an outside data plane and an EDC control plane ([TD-17](RISKS_AND_TECHNICAL_DEBTS.md#td-17)). Best
  after Data Plane Signaling 1.0 is released
  ([R-06](RISKS_AND_TECHNICAL_DEBTS.md#r-06)).
- Who calls the data plane and token renewal: the code of
  [ADR 0036](adr/0036-who-calls-the-data-plane.md) and
  [ADR 0037](adr/0037-token-renewal.md), together, as both use the same
  DID-signed proof ([TD-02](RISKS_AND_TECHNICAL_DEBTS.md#td-02),
  [TD-10](RISKS_AND_TECHNICAL_DEBTS.md#td-10)); partial transfers
  (TD-10) with them.
- A data plane step that no longer runs inside the request: the
  connector records it and a worker runs it ([TD-66](RISKS_AND_TECHNICAL_DEBTS.md#td-66)).
- Asynchronous store ports, so a database call no longer blocks its
  thread ([TD-40](RISKS_AND_TECHNICAL_DEBTS.md#td-40)); with them, fewer
  commits for each negotiation step on SQLite (cause counted in 1.4,
  [TD-73](RISKS_AND_TECHNICAL_DEBTS.md#td-73)).
- Exit: the built-in data plane runs as its own image and as part of the
  connector, with the same tests; an outside data plane passes the
  interop test.
- Main risk: Data Plane Signaling changes before 1.0.

### 1.13 Gaia-X beyond 0.8 (added 2026-11-26)

- A test against the Gaia-X Lab or a production clearing house, once
  Portitor runs beyond a laptop with a public `did:web` and a CA
  certificate ([R-12](RISKS_AND_TECHNICAL_DEBTS.md#r-12)); Gaia-X-compatible DCAT descriptions and
  service offering credentials; OpenID4VCI and OpenID4VP to the
  Compliance Dispatcher when its wallet flow ships ([R-14](RISKS_AND_TECHNICAL_DEBTS.md#r-14)); label
  levels 1 to 3; the registration number notary; trust anchors from the
  Gaia-X Registry; a legal person credential signed by another signer
  ([TD-21](RISKS_AND_TECHNICAL_DEBTS.md#td-21)).
- The Gaia-X binding checked again against what Gaia-X then publishes
  ([R-11](RISKS_AND_TECHNICAL_DEBTS.md#r-11)); EDC asked how it would accept Gaia-X compliance
  credentials ([R-10](RISKS_AND_TECHNICAL_DEBTS.md#r-10)).
- Exit: one run against a real Gaia-X service, or each failure written
  down with its cause.
- Main risk: it needs a public deployment that does not exist yet.

### 1.14 Operations hardening (added 2026-11-26)

- OTLP logs export, gRPC and compression ([TD-29](RISKS_AND_TECHNICAL_DEBTS.md#td-29)).
- Less memory after a harvest of datasets with access policies, found
  by the 1.5 benchmark ([TD-82](RISKS_AND_TECHNICAL_DEBTS.md#td-82)).
- No dataset that changed rules refuse stays in the catalog when replicas
  are restarted one by one
  ([TD-91](RISKS_AND_TECHNICAL_DEBTS.md#td-91)).
- Credential schemas, presentation definitions and issuance policies, if
  a target dataspace needs them (moved from 1.6, maintainer, 2026-12-01;
  [TD-14](RISKS_AND_TECHNICAL_DEBTS.md#td-14)).
- A Helm chart for the three images, next to the Compose example
  ([TD-39](RISKS_AND_TECHNICAL_DEBTS.md#td-39); moved from 1.4,
  maintainer, 2026-11-27). Its exit is in
  [Code quality in 1.x](#code-quality-in-1x).
- What the runs of 1.3 to 1.13 showed in operation, each recorded as a
  debt first.
- The first yearly risk review: every item with no release is read
  again ([how](RISKS_AND_TECHNICAL_DEBTS.md#how-to-keep-this-file-up-to-date)).
- Exit: logs reach an OTLP collector; the review is written in the risks
  file.
- Main risk: few; the list grows with what operators report.

### What Portitor does not plan to do in this year

- Run an HDAB, a national contact point or an application portal for
  data users.
- Build a secure processing environment.
- Speak AS4 or run a Domibus access point, unless the 1.11 ADR is
  accepted.
- Define its own metadata, label or permit format: each comes from the
  EHDS acts, HealthDCAT-AP, DCP, EDC or Simpl-Open.

## Later (not planned for a release yet)

One item: checks of other participants' catalogs against the bundle
([TD-16](RISKS_AND_TECHNICAL_DEBTS.md#td-16)), out of 1.8 since
[ADR 0042](adr/0042-dataspace-registry.md), only if a user needs it
(maintainer, 2026-12-22).
Every other risk, debt and improvement that needs work has a release
(maintainer, 2026-11-26). What used to be here moved:

- the SQLite to PostgreSQL copy tool to 1.4; then dropped (maintainer,
  2026-11-27; [TD-59](RISKS_AND_TECHNICAL_DEBTS.md#td-59));
- harvest sources, the registry, bundle expiry and
  bundle key rotation to 1.8 ([TD-16](RISKS_AND_TECHNICAL_DEBTS.md#td-16), [TD-67](RISKS_AND_TECHNICAL_DEBTS.md#td-67),
  [TD-68](RISKS_AND_TECHNICAL_DEBTS.md#td-68));
- the separate data plane (steps 2 to 4), the asynchronous data plane
  step and asynchronous store ports to 1.12 ([TD-17](RISKS_AND_TECHNICAL_DEBTS.md#td-17),
  [TD-66](RISKS_AND_TECHNICAL_DEBTS.md#td-66), [TD-40](RISKS_AND_TECHNICAL_DEBTS.md#td-40));
- Gaia-X beyond 0.8 to 1.13 ([TD-21](RISKS_AND_TECHNICAL_DEBTS.md#td-21));
- Simpl-Open features beyond the protocols: the ADR on mutual TLS and
  the gateway in 1.9, consent code in 1.9 only if a standard exists
  (moved from 1.7; [TD-69](RISKS_AND_TECHNICAL_DEBTS.md#td-69));
- agreement revision stays with consent ([TD-15](RISKS_AND_TECHNICAL_DEBTS.md#td-15)).

The "lease on every write" option of 2026-11-26 is dropped: the outbox
loop of 1.3 ([TD-53](RISKS_AND_TECHNICAL_DEBTS.md#td-53)) covers it. A new idea is recorded in the
risks file as a debt with a release, not here.

## For 2.0

Changes that break the 1.x interface ([STABILITY](STABILITY.md)), so
they wait for 2.0. No date.

- Remove SQLite and the setting `PORTITOR_DB_FILE`; PostgreSQL is then
  the only database (maintainer, 2026-11-26;
  [ADR 0029](adr/0029-several-replicas.md)).
- An issuer named in `PORTITOR_TRUSTED_ISSUERS` but not in
  `PORTITOR_TRUSTED_ISSUER_TYPES` is trusted for `MembershipCredential`
  only, not for every type (maintainer, 2026-11-27;
  [TD-74](RISKS_AND_TECHNICAL_DEBTS.md#td-74)).
- The block on internal addresses is on by default
  (`PORTITOR_BLOCK_INTERNAL_ADDRESSES`; maintainer, 2026-11-27;
  [R-17](RISKS_AND_TECHNICAL_DEBTS.md#r-17)).
- Remove the management API key and the setting
  `PORTITOR_MANAGEMENT_API_KEY_FILE`; the management APIs take access
  tokens only (maintainer, 2026-12-04;
  [ADR 0039](adr/0039-management-api-key-deprecated.md)). The
  scenarios, the test kit scripts and the benchmarks move to access
  tokens first.

## Technical debt

Known open questions and shortcuts, kept with the risks in
[RISKS_AND_TECHNICAL_DEBTS.md](RISKS_AND_TECHNICAL_DEBTS.md), the single
list: what each is, what is in place now and what comes next. The open
questions the maintainer asked to investigate:

- [How schemas and vocabularies are collected and stored](RISKS_AND_TECHNICAL_DEBTS.md#td-01) (TD-01)
- [Who calls the data plane, and with which credentials](RISKS_AND_TECHNICAL_DEBTS.md#td-02) (TD-02)
- [A provider in several dataspaces, each with its own rules](RISKS_AND_TECHNICAL_DEBTS.md#td-03) (TD-03)
- [User to system authentication and authorisation, governed per dataspace](RISKS_AND_TECHNICAL_DEBTS.md#td-04) (TD-04)
- [Key custody and key rotation](RISKS_AND_TECHNICAL_DEBTS.md#td-05) (TD-05)

The other technical debts (TD-06 onwards) and the risks (R-01 onwards)
are listed there too, with their status and target release.
