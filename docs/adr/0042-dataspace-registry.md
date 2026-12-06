<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0042: A dataspace registry that crawls the members' DSP catalogs

- Status: **Proposed** (2026-12-06)
- Date: 2026-12-06
- Scope: release 1.8. Answers
  [TD-68](../RISKS_AND_TECHNICAL_DEBTS.md#td-68) and the
  dataspace-wide copy of datasets of maintainer decision D10 (1.7,
  [spike](../spikes/1.7-where-data-users-find-datasets.md)).
- Decisions already taken by the maintainer (2026-12-05): a registry in
  1.8, with this ADR; it **pulls** (crawls) the members' DSP catalogs
  and checks them with the bundle; no push. 2026-12-06: its own image,
  which serves the copy itself; no third-party catalogue (CKAN was
  considered, see "Options not taken").

## Context

A consumer must know each provider's DSP address to find data. The
1.7 spike kept the connector a local cache and moved a dataspace-wide
copy here.

## What the sources say (read 2026-12-05)

| Fact | Source |
| --- | --- |
| DSP 2025-1 defines no replication or discovery: "The discovery protocol adopted by a particular Dataspace defines how a Consumer discovers Catalog Services." Queries are run against the results of catalog requests, cached by the client. | [catalog.protocol.md at 2025-1-err2](https://github.com/eclipse-dataspace-protocol-base/DataspaceProtocol/blob/2025-1-err2/specifications/catalog/catalog.protocol.md), "Replication Protocol", "Queries and Filter Expressions" |
| A **Catalog Broker** is "a Consumer that has trusted access to 1..N upstream Catalog Services" and serves them as one Catalog Service; it "SHOULD honor upstream access control requirements". | same, "Catalog Brokers" |
| A catalog may differ per caller: it "MAY be dynamically generated for a request based on the requesting Participant's credentials". | same, "Security" |
| A root `Catalog` must have `participantId`; nested catalogs (`catalog`) are allowed, and the schema does not forbid `participantId` on them. | [catalog-schema.json](https://github.com/eclipse-dataspace-protocol-base/DataspaceProtocol/blob/2025-1-err2/artifacts/src/main/resources/catalog/catalog-schema.json), `nested-catalog.json` |
| EDC's Federated Catalog crawls each target's DSP catalog with a participant context's own DCP identity, every 60 s by default; targets come from a `TargetNodeDirectory`, "in the simplest of cases ... backed by a static file". Its query API is EDC's own management API, not DSP. | [EDC federated catalog architecture](https://github.com/eclipse-edc/FederatedCatalog/blob/main/docs/developer/architecture/federated-catalog.architecture.md); `CatalogCrawlerConfiguration` in [eclipse-edc/Connector](https://github.com/eclipse-edc/Connector) |
| Simpl-Open and the Gaia-X XFSC Federated Catalogue take signed pushes from providers, not DSP. | Simpl-Open Architecture D1.3.4 v0.1; [XFSC fc_openapi.yaml](https://github.com/eclipse-xfsc/federated-catalogue) |

## Decision (proposed)

1. **A Catalog Broker, as DSP names it.** The registry is a DSP
   consumer that asks each member's catalog and serves the copy as one
   DSP catalog. A consumer reads it with the same catalog request it
   sends to a provider; the console and the management API need no new
   route to show it.
2. **Its own image, `portitor-registry`** (maintainer, 2026-12-06).
   Optional, run by the authority beside the issuer, with its own
   participant identity (a `portitor-identity`, like any participant).
   It amends [ADR 0003](0003-component-split.md): a fifth image, after
   the optional console. It links the domain crates (`portitor-dsp`,
   `portitor-dcp`, `portitor-shacl`, `portitor-bundle`,
   `portitor-runtime`) and never `portitor-connector`; CI checks that
   with `cargo tree`, as for `portitor-dataplane`.
3. **The checks move to a shared crate first.** The DSP and ODRL check
   of an entry (`crates/portitor-connector/src/harvest/check.rs`) and
   the bundle rules (`crates/portitor-connector/src/bundle_harvest.rs`)
   live in the connector today. They move, unchanged, to a crate both
   binaries link (a new `portitor-catalog`, or `portitor-bundle`), in
   their own pull request before the registry.
4. **Its own identity sees only what every member may see.** The
   registry's participant holds the membership credential and nothing
   else. A dataset that a provider shows only to holders of some other
   credential (`portitor:accessPolicy`, ADR 0019) is then not in the
   copy, so the copy never shows a member what its provider would not.
   This is how it "honors upstream access control". A registry entry
   grants nothing: the consumer still asks the provider, whose catalog
   and offers decide.
5. **Who may read it.** Members only: the same DCP check as any
   Portitor catalog (ADR 0016), with the membership credential.
6. **The served form.** The root catalog is the registry's
   (`participantId` = the registry's DID). Each member is one nested
   `Catalog` with its own `participantId` (DSP's term) and one
   `service` entry, a `DataService` whose `endpointURL` is the member's
   DSP address; its datasets keep their offers as the member served
   them. So a consumer has what it needs to negotiate with the provider
   directly. No field of our own.
7. **The members.** In 1.8, a members file kept by the authority: one
   entry per member, its DID and DSP address (as EDC's static target
   directory). Listing members from the issuer's records, and DSP
   addresses from `CatalogService` entries in DID documents (DSP allows
   it), is later; it needs the identity to publish that entry.
8. **The check.** Each dataset passes the same DSP, ODRL and bundle
   checks as a harvested one (ADR 0020, ADR 0005). A dataset that fails
   is left out and named in the crawl run, as a harvest run does.
9. **Runs, staleness, replicas.** One crawl round at a time, under a
   lease in the database (ARCHITECTURE principle 14, as
   `job`/`dataset_harvest`), every hour by default. Each round is a job
   run with its errors. A member that cannot be reached keeps its last
   copy for 24 hours by default, then is left out. A stale entry is
   safe: the provider refuses an offer it no longer has.
10. **Search.** In 1.8 the registry serves the whole copy. DSP leaves
   filter expressions to each implementation; a filter is added only
   when a standard one exists or a scenario needs it.

## Options not taken

- **A role of the connector.** Fewer images, and the connector already
  has the parts; but a catalogue is a different job from mediating
  contracts, and the authority would run a connector with no datasets
  of its own (maintainer, 2026-12-06: own image).
- **An existing catalogue (CKAN, piveau) for search and UI.** CKAN 2.12
  with ckanext-dcat v2.4.5 has a HealthDCAT-AP profile and an RDF
  harvester (checked 2026-12-06), but no catalogue product reads a DSP
  catalog, which needs a DCP token; a crawler of ours would still be
  needed, plus a members-only login for the catalogue, and CKAN is
  AGPL-3.0 (maintainer, 2026-12-06: no third-party catalogue).
- **EDC's Federated Catalog.** Crawls DSP with DCP, but needs an EDC
  runtime with its own identity, and its query API is EDC's management
  API, not DSP.
- **Crawling with the caller's token (forwarding each query).** A DCP
  token is bound to its audience, the registry, so it cannot be
  forwarded to providers.
- **Filtering at query time with the caller's credentials.** The
  registry cannot evaluate each provider's catalog filter; DSP does not
  publish it.
- **Push.** No new write API (maintainer, 2026-12-05).

## Consequences

- A scenario adds a registry to a small dataspace and shows a consumer
  finding a provider's dataset through it.
- A new image to build, sign, scan and release, with its SBOM, like
  the others ([RELEASING](../RELEASING.md)).
- New settings (members file, interval, how long an unreachable member
  is kept) and the registry's routes get lines in
  [STABILITY](../STABILITY.md).
- [TD-68](../RISKS_AND_TECHNICAL_DEBTS.md#td-68) closes; listing members
  from the issuer becomes a new debt.

## Not verified

- Whether EDC's catalog client reads `participantId` on a nested
  catalog and follows its `DataService`. The interop test must check it.
- Whether the moved checks fit one crate with the bundle code, or need
  their own; decided in that pull request.
