<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# AGENTS.md

Instructions for AI coding agents working on Portitor, a dataspace
connector. Humans should read `CONTRIBUTING.md`; this file adds what an
agent needs to work safely and in line with the project.

## What this project is

A small connector that implements the Eclipse Dataspace Protocol (DSP
2025-1), the Decentralized Claims Protocol (DCP v1.0.1) and the Gaia-X
Trust Framework (Danube). It must interoperate with Eclipse EDC and
Simpl-Open. Read these first:

- `docs/ARCHITECTURE.md`: components, deployment order, **architecture
  principles** (every change must respect them), and "Specification
  versions": the one table of the specification and test kit versions
  Portitor is checked against. Do not state a version anywhere else;
  link to that table.
- `docs/adr/`: decisions, indexed in `docs/adr/README.md`. Do not
  reverse an accepted ADR in code; propose a new ADR instead, and add
  its row to the index.
- `docs/ROADMAP.md`: what belongs in which release. Do not pull work
  forward without being asked.
- `docs/READING-THE-CODE.md`: the order to read the code in, and one
  request followed from the route to the outbox. Update it when you
  rename or move a file or function it names.
- `docs/RISKS_AND_TECHNICAL_DEBTS.md`: the single list of risks and
  debts. A closed item is one line in its "Closed" table and keeps its
  anchor; never reuse an id.

## Repository layout

Mono repo, one version. Each component is a module (a crate in the Cargo
workspace) and can ship as its own image. The split into images is
decided in ADR 0003 (`portitor-connector`, `portitor-identity`, `portitor-issuer`).
Today's crates:

- `crates/portitor-dsp`: DSP message types (plain JSON, schema-checked).
- `crates/portitor-dcp`: DCP v1.0.1: self-issued tokens, did:web, JWS (ES256, PS256 only), credentials and presentations (VC 1.1 and 2.0 JWT), messages, scopes, status lists; `x509` (P-256 key of a PEM chain), `gaiax` and `gaiax_sign` (Gaia-X credentials, JCS digests, compliance answer check; ADRs 0021, 0022).
- `crates/portitor-time`: `xsd:date` and `xsd:dateTime` parsing, shared by ODRL policies and credentials.
- `crates/portitor-dps`: Data Plane Signaling v1.0-RC4: data flow messages, state machine, and the two ports between control plane and data plane.
- `crates/portitor-shacl`: our own SHACL Core subset (ADR 0005) on Oxigraph's RDF crates: loads shapes and code lists, turns JSON-LD into RDF with local contexts only, validates. Pure, no I/O; refuses SHACL terms it does not implement.
- `crates/portitor-runtime`: adapters shared by the binaries: outbound HTTP (`http/connect.rs`: the connector that refuses internal addresses), the rule for internal addresses (`internal_addresses.rs`), did:web resolution with a cache, status lists read and cached (`status_lists.rs`), the management API key, SQLite files and migrations, the identity's and issuer's store on their database (`component_store.rs`), logging and shutdown, the system clock, the health checks (`health.rs`), what happens on a panic (`panics.rs`: HTTP 500 for a handler, supervised background tasks; start a long-running task with `spawn_supervised`, not `tokio::spawn`, and a periodic one with `spawn_every`), and traces and metrics with OpenTelemetry (`telemetry.rs`, `telemetry/`).
- `crates/portitor-dataplane`: the built-in data plane (ADR 0028, step 1, 1.2): HTTP pull (`GET /data/{flowId}`), the push sender, object storage, running-flow cuts and the audit line, behind the Data Plane Signaling `DataPlane` port. It asks the control plane through its own ports (`AccessGate` for the membership check) and must not depend on `portitor-connector` (CI checks it with `cargo tree`).
- `crates/portitor-connector`: the connector binary (HTTP adapter and routes), one image (ADR 0003). Harvests datasets into a read copy (ADR 0020) and pulls the authority's signed bundle the same way (`bundle_harvest.rs`: `BundleHarvester`, `BundleCopy`, no rollback). Links the data plane in (`data_plane.rs`) and implements its `AccessGate` (`flow_membership.rs`).
- `crates/portitor-bundle`: adapter crate for the authority's signed bundle on a participant's side, reusable by any service: `source.rs` (`BundleSource` port, `UrlSource`, `FolderSource`, `PORTITOR_BUNDLE_*` settings) and `store.rs` (`BundleStore` port, `CacheFolder`: disk cache and version in use). How schemas are collected and stored is technical debt (`docs/RISKS_AND_TECHNICAL_DEBTS.md`, TD-01).
- `crates/portitor-verifier`: adapter crate for the caller check of a DSP request with DCP (ADR 0016), shared by every component that answers DSP requests (ADR 0042, decision 3): `lib.rs` (the ports `CallerVerifier` and `Prover`, `Caller`, `PendingCaller`), `dcp.rs` (`DcpVerifier`), `sts.rs` (the STS client), `dcp_settings.rs` (`AuthSettings`), `own_identity.rs` (the readiness check of our own identity). A component must run the **whole** check (`verify`, or `check_token` and then `complete`) before it trusts a caller. It must not depend on `portitor-connector`.
- `crates/portitor-identity`: the identity component binary (ADR 0015): DID document, STS, credential service (presentation, Storage and offer APIs), management API, SQLite store, X.509 certificate chain and Gaia-X onboarding (ADR 0021); its own image.
- `crates/portitor-issuer`: the issuer component binary (ADR 0018), run once per dataspace by its authority: DID document, DCP issuer service (metadata, credential requests and status), delivery outbox, status lists, management API, SQLite store; its own image. Also the offline `portitor-issuer bundle` commands (`bundle_command.rs`): `build` signs a schema and vocabulary bundle, `renew` the pointer to the newest one, `sign` a bundle again with a new key (ADR 0043); and the read-only bundle routes.
- `examples/`: example datasets, data and credential definitions, and the sources of the HealthDCAT-AP demo bundle (`examples/bundle/`).
- `scenarios/`: one folder per scenario (a small data space, a story and its checks), each with a README, diagrams and a changelog (`scenarios/README.md`).
- `docs/`: architecture, ADRs (with an index), roadmap, risks and technical debts, the reading guide for the code, security assurance, releasing.
- `site/`: the project website (added in 0.1).

## Commands

Run these before proposing a change; all must pass.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
reuse lint
cargo deny check
cargo vet --locked
```

## Rules

- **Specs are the source of truth.** Cite the spec section (DSP, DCP, Data
  Plane Signaling, Gaia-X) for any protocol behaviour you add. Do not guess
  field names; copy them from the spec or its JSON Schemas.
- **Verify facts.** Do not state versions, library capabilities or spec
  rules from memory; check the source and link it in the pull request.
- **Hexagonal architecture** ([ADR 0004](docs/adr/0004-hexagonal-architecture.md)):
  protocol rules go in domain crates with no I/O; anything external is a
  port (trait) with an adapter. Never import axum, sqlx or an HTTP client
  in a domain crate.
- **Types at boundaries.** New message types get a dedicated Rust type
  and a schema test. No `serde_json::Value` outside parsing code.
- **No `unsafe`, no `unwrap()`** outside tests (enforced by lints).
- **Crypto:** use `ring` only. Never add an algorithm to the allow-list,
  and never accept `alg: none`, without an ADR.
- **Dependencies:** justify each new crate in the pull request; it must
  have an Apache-2.0-compatible licence.
- **Licensing (REUSE):** every new file has an SPDX header, or is listed in
  `REUSE.toml`. Copied third-party files keep their licence and a note of
  their source.
- **Plain code.** The maintainer reads Rust now and then. Use full
  names, prefer a `match` or a loop to a long closure chain, and comment
  any pattern that hides the intent. Patterns in use are explained in
  `docs/RUST-IDIOMS.md`; add a pattern there when you introduce one.
- **Small changes.** One concern per pull request; update `CHANGELOG.md`
  under *Unreleased* and the docs it affects.
- **Commits** are signed; `main` changes only through reviewed pull
  requests. Never force-push `main`, never disable a check or skip a test to
  get green.
- **Frozen interface** (from 0.13): never remove or rename an HTTP
  route or an environment variable listed in `docs/STABILITY.md`. A new
  one gets a line there in the same pull request. The
  `frozen_interface` tests of the three binaries check both.
- **Several replicas** (ARCHITECTURE principle 14): for every change,
  ask "does this still hold with two containers on one database?".
  Never make correctness depend on a lock in one process, a copy in
  memory, or a recovery that runs only at start. Coordinate through the
  database (compare-and-swap, leases that expire); a busy entity
  answers its caller and does not wait. A cache in one process may only
  make things faster.
- **Telemetry** ([ADR 0023](docs/adr/0023-observability.md)):
  OpenTelemetry code goes only in `crates/portitor-runtime/src/telemetry*`.
  A new metric is a function in `telemetry/metrics.rs` with fixed
  attribute values, never ids, URLs or untrusted input. No token, key,
  header, body or path with ids in a span field. Send `traceparent` only
  to services inside the participant (its own STS, data sources and datasets URL).
- **Secrets:** never commit keys or tokens. Test keys live only in
  `tests/fixtures/` and are named `test-only-*`.

## Writing style

Docs are short and plain: simple words, short sentences, facts with sources.
One fact has one home: write it once and link to it from the other
files.
