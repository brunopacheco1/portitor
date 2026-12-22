<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0042: A dataspace registry that crawls the members' DSP catalogs

- Status: **Proposed** (2026-12-06, revised 2026-12-22: how a consumer
  negotiates, and the open question below)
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

## For the maintainer to decide: a copy, or a list

A review (2026-12-22) found problems with the copy, and a smaller form
that the first text did not compare.

| | A copy of the members' datasets (decisions 1 to 10) | A list of the members' catalogs |
| --- | --- | --- |
| What a consumer gets | Every member's datasets and offers in one answer; a Portitor consumer reads at most 16 MiB and no further pages | Each member's DID and DSP address; it then asks each member's catalog |
| Hidden datasets | **Can leak.** An access policy may test a claim of the membership credential itself (ADR 0019), such as a level or role. What the registry's own membership opens, every member then sees | Cannot leak: each member answers the consumer itself |
| How old an entry can be | An hour; 24 hours when the member is down | Addresses only; the datasets are always the member's own |
| EDC's crawler (1.0.0-RC9) | Ignores the copied datasets and asks each member again | Follows it: this is DSP's own example of a nested catalog |
| Work | A crawler with pages and size limits, a check for other members' datasets (today's harvest check refuses them), crawl runs to show | Serving a file kept by the authority |
| Search over all datasets | Possible later | Needs the copy |

Both forms need the image of decision 2 with its own participant
identity, and the membership check of a caller
(`crates/portitor-connector/src/auth/dcp.rs`) moved to a crate both
binaries link; the check of the ID token is already in
`portitor-runtime`.

The recommendation is the list in 1.8, and the copy later if a user
needs one search over all members. It changes the maintainer's choice of
2026-12-05 and 2026-12-06 (a registry that crawls).

- **With the list,** decisions 2, 5, 6 (without datasets) and 7 stay; of
  decision 3 only the caller check moves; decisions 1 (the crawl), 4, 8,
  9 and 10 fall away.
- **With the copy,** decisions 3, 4, 6, 8, 9 and 10 must change first.

Also to decide, for both forms: the block on internal addresses (see
"How a consumer negotiates"), because it changes behaviour after the
freeze.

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
   sends to a provider; the management API needs no new route. The
   console needs a change ("How a consumer negotiates").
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
   copy. This is how it "honors upstream access control". It is **not
   enough**: a policy may also test a claim of the membership
   credential, which the registry's own may meet and a member's may not
   (see "For the maintainer to decide"). A registry entry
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

## How a consumer negotiates

The registry is for **finding** data. It takes no part in a contract: it
never receives a negotiation, a transfer or data, and it cannot accept
an offer for a provider. The steps are the same for the copy and the
list; only step 2 differs.

| Step | Who talks to whom | What happens |
| --- | --- | --- |
| 1. Find | Consumer to **registry** | `POST /v1/catalog/request` with the registry's address and DID. The registry checks the membership and answers one nested `Catalog` per member: its `participantId` (the provider's DID) and the `endpointURL` of its `service` (the provider's DSP address) |
| 2. Choose | Consumer | With the copy: a dataset and its offer are in that nested catalog. With the list: the consumer sends the same catalog request to the provider's address and picks there |
| 3. Negotiate | Consumer to **provider** | `POST /v1/negotiations` with `counterPartyAddress` = the `endpointURL` of the data service that the dataset's distribution names in `accessService` (for a Portitor member, the same address as in the registry), `counterPartyId` = that `participantId`, the dataset's id and the offer as it was served. The provider checks the consumer's credentials and the offer's policy, and decides |
| 4. Transfer | Consumer to **provider** | As for any agreement |

- **No new call.** Both management calls exist and take these members
  today, and the catalog call hands on a nested catalog as it came.
- **Trust.** The consumer trusts the registry for which DIDs are members
  **and for their addresses**. Only the provider's DID can send the
  agreement, so nobody else becomes the other party; and another
  participant's connector refuses a token made for a different DID. But
  the direct HTTP answer is not signed, and the token does not cover the
  message or its callback address. A hostile server at a wrong address
  could show a false catalog, or relay the messages and read them, a data
  token included. So the members file is as sensitive as the issuer's
  list of members, its addresses are `https://`, and the console shows
  the address and the DID before a negotiation. Comparing the address
  with the provider's DID document comes with the later step of
  decision 7. When this ADR is accepted, the rest goes to RISKS.
- **Internal addresses** (to decide). An address from a registry is
  chosen by another party (ADR 0016, amendment of 1.4), and the
  management API cannot tell it from a typed one. Today the block on
  internal addresses does not cover calls to providers, because the
  operator types their addresses. Proposed: with
  `PORTITOR_BLOCK_INTERNAL_ADDRESSES=true`, calls to providers follow the
  same rule as calls to consumers, and a provider on the own network goes
  into `PORTITOR_INTERNAL_ADDRESSES_ALLOWED`. This amends ADR 0016 and
  changes something only for operators who turned the block on.
- **An old offer.** The provider refuses an offer it no longer has, and
  the consumer asks the provider's catalog for the current one.
- **The console must change** (in scope for 1.8). Today it reads only
  the datasets at the top of a catalog, so it would show "The provider
  offers you no datasets"; and it negotiates with the address typed in
  the form, which would be the registry's. It must show the nested
  catalogs, and take the DID from the one the dataset is in and the
  address from the dataset's data service, as in step 3.
- **The scenario shows it end to end:** find in the registry, negotiate
  and transfer with the provider, and the registry sees neither.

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

- That EDC's crawler reads `participantId` on a nested catalog and
  follows its `DataService`: read in its source (1.0.0-RC9,
  `DspCatalogFetcher`), not run. There, one member that does not answer
  makes the whole registry's crawl fail. The interop test must check it.
- Whether the moved checks fit one crate with the bundle code, or need
  their own; decided in that pull request.
