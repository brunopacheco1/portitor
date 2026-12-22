<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0042: A dataspace registry that lists the members' DSP catalogs

- Status: **Accepted** (2026-12-22, by the maintainer; proposed on
  2026-12-06 as a registry that crawls, changed to a list after a
  review)
- Date: 2026-12-06
- Scope: release 1.8. Answers a part of
  [TD-68](../RISKS_AND_TECHNICAL_DEBTS.md#td-68): finding the members'
  catalogs. The dataspace-wide copy of datasets of maintainer decision
  D10 (1.7, [spike](../spikes/1.7-where-data-users-find-datasets.md))
  is not built in 1.8 (decision 9).
- Amends [ADR 0003](0003-component-split.md) (a fifth image) and
  [ADR 0016](0016-dsp-caller-authentication.md) (the block on internal
  addresses).
- Decisions of the maintainer. 2026-12-05: a registry in 1.8, with this
  ADR; no push. 2026-12-06: its own image; no third-party catalogue.
  2026-12-22: a **list** of the members' catalogs, not a copy of their
  datasets; this replaces the crawl decided on 2026-12-05 and
  2026-12-06.

## Context

A consumer must know each provider's DSP address to find data. The
1.7 spike kept the connector a local cache and moved a dataspace-wide
copy here.

## Why a list, not a copy

| | A copy of the members' datasets | A list of the members' catalogs (chosen) |
| --- | --- | --- |
| What a consumer gets | Every member's datasets and offers in one answer; a Portitor consumer reads at most 16 MiB and no further pages | Each member's DID and DSP address; it then asks each member's catalog |
| Hidden datasets | **Can leak.** An access policy may test a claim of the membership credential itself (ADR 0019), such as a level or role. What the registry's own membership opens, every member then sees | Cannot leak: each member answers the consumer itself |
| How old an entry can be | As old as the last crawl | Addresses only; the datasets are always the member's own |
| EDC's crawler (1.0.0-RC9) | Ignores the copied datasets and asks each member again | Follows it: this is DSP's own example of a nested catalog |
| Work | A crawler with pages and size limits, a check for other members' datasets (today's harvest check refuses them), crawl runs to show | Serving a file kept by the authority |
| Search over all datasets | Possible later | Needs the copy |
| Descriptions checked with the bundle | By the registry | By each provider's own harvest (ADR 0020) only |

## What the sources say (read 2026-12-05 and 2026-12-22)

| Fact | Source |
| --- | --- |
| DSP 2025-1 defines no replication or discovery: "The discovery protocol adopted by a particular Dataspace defines how a Consumer discovers Catalog Services." Queries are run against the results of catalog requests, cached by the client. | [catalog.protocol.md at 2025-1-err2](https://github.com/eclipse-dataspace-protocol-base/DataspaceProtocol/blob/2025-1-err2/specifications/catalog/catalog.protocol.md), "Replication Protocol", "Queries and Filter Expressions" |
| A **Catalog Broker** is "a Consumer that has trusted access to 1..N upstream Catalog Services" and serves them as one Catalog Service; it "SHOULD honor upstream access control requirements". | same, "Catalog Brokers" |
| A catalog may differ per caller: it "MAY be dynamically generated for a request based on the requesting Participant's credentials". | same, "Security" |
| A nested catalog may name only a member's catalog, not hold its datasets: a `service` entry with the `endpointURL`, and a distribution with the format `Catalog` that points to it. | same tag, example [nested-catalog.json](https://github.com/eclipse-dataspace-protocol-base/DataspaceProtocol/blob/2025-1-err2/artifacts/src/main/resources/catalog/example/nested-catalog.json) |
| A root `Catalog` must have `participantId`; nested catalogs (`catalog`) are allowed, and the schema does not forbid `participantId` on them. | [catalog-schema.json](https://github.com/eclipse-dataspace-protocol-base/DataspaceProtocol/blob/2025-1-err2/artifacts/src/main/resources/catalog/catalog-schema.json), `nested-catalog.json` |
| EDC's Federated Catalog crawls each target's DSP catalog with a participant context's own DCP identity, every 60 s by default; targets come from a `TargetNodeDirectory`, "in the simplest of cases ... backed by a static file". Its query API is EDC's own management API, not DSP. | [EDC federated catalog architecture](https://github.com/eclipse-edc/FederatedCatalog/blob/main/docs/developer/architecture/federated-catalog.architecture.md); `CatalogCrawlerConfiguration` in [eclipse-edc/Connector](https://github.com/eclipse-edc/Connector) |
| Simpl-Open and the Gaia-X XFSC Federated Catalogue take signed pushes from providers, not DSP. | Simpl-Open Architecture D1.3.4 v0.1; [XFSC fc_openapi.yaml](https://github.com/eclipse-xfsc/federated-catalogue) |

## Decision

1. **A list, served as a DSP catalog.** The registry serves one DSP
   catalog with a nested catalog per member, and no datasets. A consumer
   reads it with the same catalog request it sends to a provider; the
   management API needs no new route. The console needs a change ("How a
   consumer negotiates"). The registry answers DSP's catalog request,
   dataset request and version endpoints. It has no datasets, so every
   dataset request gets 404 with a `CatalogError`, after the same caller
   check. It has no negotiation or transfer endpoints.
2. **Its own image, `portitor-registry`.** Optional, run by the
   authority beside the issuer, with its own participant identity (a
   `portitor-identity`, like any participant): it needs one to ask a
   caller for credentials (DCP). It links the domain crates it needs
   (`portitor-dsp`, `portitor-dcp`) and `portitor-runtime`, never
   `portitor-connector`; CI checks that with `cargo tree`, as for
   `portitor-dataplane`.
3. **The caller check moves to a shared crate first.** The membership
   check of a caller (`crates/portitor-connector/src/auth/dcp.rs`, with
   the token service client beside it) lives in the connector today. It
   moves, unchanged, to a crate both binaries link, in its own pull
   request before the registry. The check of the ID token is already in
   `portitor-runtime`.
4. **Who may read it.** Members only: the same DCP check as any
   Portitor catalog (ADR 0016), with the membership credential. Every
   member gets the same list. An entry grants nothing: the consumer
   still asks the provider, whose catalog and offers decide.
5. **The served form.** The root catalog is the registry's
   (`participantId` = the registry's DID, and one `service` with the
   registry's own DSP address: DSP's text requires a data service in
   every catalog, though its example leaves it out at the root). Each
   member is one nested `Catalog` in the form of DSP's example: its own
   `participantId` (the member's DID), one `service` entry whose `endpointURL` is the member's
   DSP address, and a distribution with the format `Catalog` that points
   to it. No field of our own. With no members there is no `catalog`
   entry, because the schema asks for at least one item.

   The members are listed in the file's order. EDC sends its `QuerySpec`
   as the filter of every catalog request, and its crawler asks again
   with a higher `offset` while an answer holds 100 or more entries. So
   the registry starts the list at that `offset`; past the end there is
   no `catalog` entry. `limit` and sorting are ignored, as the connector
   does today; a filter with expressions gets 400.
6. **The members file.** Kept by the authority: one entry per member,
   its DID and its DSP address (as EDC's static target directory). An
   address must be `https://`, plain `http://` only with
   `PORTITOR_ALLOW_HTTP`. The file is read at start; a change needs a
   restart. A file that cannot be read, a wrong entry or a DID named
   twice stops the start.
7. **Later, with a first user.** Members from the issuer's records, and
   DSP addresses from the `service` entries of DID documents (DSP allows
   it; the identity does not publish them yet). When 1.8 ships, this
   becomes a debt.
8. **Several replicas** (ARCHITECTURE principle 14). The list comes from
   the file, so all replicas with the same file answer the same. The
   database holds only the used token ids, so a token is accepted once
   across replicas. No crawl, no lease, no scheduled job.
9. **No copy and no search in 1.8.** A copy comes only when a user needs
   one search over all members, with a new ADR. That ADR must first
   solve what the review found: hidden datasets that leak through the
   registry's own membership, answers larger than a consumer reads, and
   a check that accepts other members' datasets.
10. **The block on internal addresses covers calls to providers.** An
    address from a registry is chosen by another party (ADR 0016,
    amendment of 1.4), and the management API cannot tell it from a
    typed one. So with `PORTITOR_BLOCK_INTERNAL_ADDRESSES=true`, calls to
    providers follow the same rule as calls to consumers, and a provider
    on the own network goes into `PORTITOR_INTERNAL_ADDRESSES_ALLOWED`.
    This changes something only for operators who turned the block on.
    It is an exception to [STABILITY](../STABILITY.md), which says a
    variable keeps its meaning and a working configuration keeps working
    in 1.x: with the block on, a provider on a private address needs a
    new entry in the allowed list. The code change says so there and in
    the CHANGELOG, and corrects
    [DEPLOYING](../DEPLOYING.md#internal-addresses), which says today
    that provider addresses are never checked.

## How a consumer negotiates

The registry is for **finding** providers. It takes no part in a
contract: it never receives a negotiation, a transfer or data, and it
cannot accept an offer for a provider.

| Step | Who talks to whom | What happens |
| --- | --- | --- |
| 1. Find the members | Consumer to **registry** | `POST /v1/catalog/request` with the registry's address and DID. The registry checks the membership and answers one nested `Catalog` per member: its `participantId` (the provider's DID) and the `endpointURL` of its `service` (the provider's DSP address) |
| 2. Choose a dataset | Consumer to **provider** | The same catalog request, with that address and DID. The provider answers the datasets and offers this consumer may see |
| 3. Negotiate | Consumer to **provider** | `POST /v1/negotiations` with `counterPartyAddress` = the `endpointURL` of the data service that the dataset's distribution names in `accessService` (for a Portitor member, the same address as in step 2), `counterPartyId` = the provider's DID, the dataset's id and the offer as it was served. The provider checks the consumer's credentials and the offer's policy, and decides |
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
  token included ([R-53](../RISKS_AND_TECHNICAL_DEBTS.md#r-53)). So the
  members file is as sensitive as the issuer's list of members, its
  addresses are `https://`, and the console shows the address and the DID
  before a negotiation. Comparing the address with the provider's DID
  document comes with decision 7.
- **The console must change** (in scope for 1.8). Today it reads only
  the datasets at the top of a catalog, so for a registry it would show
  "The provider offers you no datasets". It must show the nested
  catalogs as a list of members; choosing one sends the catalog request
  of step 2, with that member's address and DID. Today it also negotiates
  at the address the catalog was read from. It must use the address of
  step 3: `accessService` is the id of an entry in the catalog's
  `service`, or the data service itself. That is the address it shows
  before a negotiation.
- **The scenario shows it end to end:** find the provider in the
  registry, negotiate and transfer with the provider, and the registry
  sees neither.

## Options not taken

- **A copy of the members' datasets.** See the table above and
  decision 9.
- **A role of the connector.** Fewer images, and the connector already
  has the parts; but a catalogue is a different job from mediating
  contracts, and the authority would run a connector with no datasets
  of its own (maintainer, 2026-12-06: own image).
- **The list as a file on a web server.** Less work, but a consumer
  needs a second client for it, EDC's crawler cannot read it, and
  "members only" needs another login.
- **An existing catalogue (CKAN, piveau) for search and UI.** CKAN 2.12
  with ckanext-dcat v2.4.5 has a HealthDCAT-AP profile and an RDF
  harvester (checked 2026-12-06), but no catalogue product reads a DSP
  catalog, which needs a DCP token; a crawler of ours would still be
  needed, plus a members-only login for the catalogue, and CKAN is
  AGPL-3.0 (maintainer, 2026-12-06: no third-party catalogue).
- **EDC's Federated Catalog.** Crawls DSP with DCP, but needs an EDC
  runtime with its own identity, and its query API is EDC's management
  API, not DSP.
- **Push.** No new write API (maintainer, 2026-12-05).

## Consequences

- A consumer asks each member in turn. With many members that is many
  requests, and there is no search over all of them.
- Nobody checks members' descriptions for the dataspace. Each Portitor
  provider checks its own at harvest; a consumer does not check what a
  provider serves
  ([TD-16](../RISKS_AND_TECHNICAL_DEBTS.md#td-16) stays open for that).
- A scenario adds a registry to a small dataspace and shows a consumer
  finding a provider through it.
- A new image to build, sign, scan and release, with its SBOM, like
  the others ([RELEASING](../RELEASING.md)).
- The members file setting and the registry's routes get lines in
  [STABILITY](../STABILITY.md) and [DEPLOYING](../DEPLOYING.md).
- [TD-68](../RISKS_AND_TECHNICAL_DEBTS.md#td-68) gets smaller, not
  closed: there is no search over all members.

## Not verified

- That EDC's crawler reads `participantId` on a nested catalog and
  follows its `DataService`: read in its source (1.0.0-RC9,
  `DspCatalogFetcher`), not run. There, one member that does not answer
  makes the whole registry's crawl fail. The interop test must check it,
  with more than 100 members.
- Which crate takes the caller check (`portitor-runtime` or a new one);
  decided in that pull request.
