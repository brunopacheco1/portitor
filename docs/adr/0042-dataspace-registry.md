<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0042: A dataspace registry that lists the members' DSP catalogs

- Status: **Accepted** (2026-12-22, by the maintainer; proposed on
  2026-12-06 as a registry that crawls, changed to a list after a
  review); corrected on 2027-01-01, before any code
  ([what changed](#corrected-on-2027-01-01))
- Date: 2026-12-06
- Scope: release 1.8, or the next one: 1.8 does not wait for the registry
  (maintainer, 2027-01-01). The console change and decision 10 are in 1.8
  in any case; both are of use without a registry. Answers a part of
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
  2026-12-06. 2027-01-01: the list and its own image stay, although EDC
  1.0.0's crawler does not follow it; who is listed; the format of the
  members file.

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
| EDC's crawler (1.0.0) | Not checked | Reads the list and skips every member: a nested catalog of another participant "can be crawled as a node of its own". RC9 still followed it |
| EDC's management API (1.0.0) | Not checked | Hands on the list as it came |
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
| EDC 1.0.0's crawler fetches a nested catalog only if it names no participant or the one of the crawled node. It would ask a nested catalog without `participantId` with the node's DID, so leaving the member out does not help: the member refuses a token made for another DID. | `DspCatalogFetcher` in the sources of `catalog-crawler-core` 1.0.0 on [Maven Central](https://repo1.maven.org/maven2/org/eclipse/edc/catalog-crawler-core/1.0.0/), read 2027-01-01 |
| EDC's Federated Catalog crawls each target's DSP catalog with a participant context's own DCP identity, every 60 s by default; targets come from a `TargetNodeDirectory`, "in the simplest of cases ... backed by a static file". Its query API is EDC's own management API, not DSP. | [EDC federated catalog architecture](https://github.com/eclipse-edc/FederatedCatalog/blob/main/docs/developer/architecture/federated-catalog.architecture.md); `CatalogCrawlerConfiguration` in [eclipse-edc/Connector](https://github.com/eclipse-edc/Connector) |
| Simpl-Open and the Gaia-X XFSC Federated Catalogue take signed pushes from providers, not DSP. | Simpl-Open Architecture D1.3.4 v0.1; [XFSC fc_openapi.yaml](https://github.com/eclipse-xfsc/federated-catalogue) |

## Decision

1. **A list, served as a DSP catalog.** The registry serves one DSP
   catalog with a nested catalog per listed member, and no datasets. A consumer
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
   (`portitor-dsp`, `portitor-dcp`), `portitor-runtime` and
   `portitor-verifier` (decision 3), never `portitor-connector`; CI checks that with `cargo tree`, as for
   `portitor-dataplane`.
3. **The caller check moves to a crate of its own first** (done:
   `portitor-verifier`, after DCP's name for the party that checks
   credentials). The membership
   check of a caller (`crates/portitor-connector/src/auth/dcp.rs` with the
   folder `auth/dcp/`, its settings, the token service client, the caller
   types of `auth.rs`, and the check of our own identity in `health.rs`)
   lived in the connector until 1.7. It is in an adapter crate that both
   binaries link, moved in its own pull request before the registry. The checks,
   answers, settings and log texts are the same; the crate, the imports
   and the log target changed. Not `portitor-runtime`: the identity and the
   issuer link it, and would get a verifier, and `portitor-dsp`, that they
   do not use.
4. **Who may read it.** Members only, for the catalog and the dataset
   request: the DCP check of ADR 0016, with the membership credential. The
   version endpoint is open, as in the connector. The registry does the **whole** check before it
   reads the message. It must not copy the connector's order for its
   catalog routes, where only the token is checked first and the
   membership later
   ([ADR 0045](0045-one-presentation-query-per-request.md)): without the
   second half, anyone with a DID would read the list. A test on each
   of the two routes uses a valid token without a membership credential. Every member
   gets the same list. An entry grants nothing: the consumer
   still asks the provider, whose catalog and offers decide.
5. **The served form.** The root catalog is the registry's
   (`participantId` = the registry's DID, and one `service` with the
   registry's own DSP address: DSP's text requires a data service in
   every catalog, though its example leaves it out at the root). Each
   member is one nested `Catalog` in the form of DSP's example: its own
   `participantId` (the member's DID), one `service` entry whose `endpointURL` is the member's
   DSP address, and a distribution with the format `Catalog` that points
   to it. No field of our own. The ids, which the schema requires: a
   service's `@id` is its `endpointURL`; the root catalog's is the
   registry's DSP address and `/catalog`, as the connector's; a nested
   catalog's is the root catalog's, `#` and the member's DID, as the registry
   does not know the id a member gives its catalog. With no members there
   is no `catalog` entry, because the schema asks for at least one item.

   The members are listed in the file's order. EDC sends its `QuerySpec`
   as the filter of every catalog request, and its crawler asks again
   with a higher `offset` while an answer holds 100 or more entries. So
   the registry starts the list at that `offset`; past the end there is
   no `catalog` entry. `limit` and sorting are ignored, as the connector
   does today; a filter with expressions gets 400. Ignoring `limit`
   matters: EDC's management API sends 50 when nobody asked for a limit,
   so the members after the 50th would be missing without a word.
6. **The members file.** Kept by the authority, named by
   `PORTITOR_REGISTRY_MEMBERS_FILE`: a JSON array with one entry per
   member, in the words the list serves:

   ```json
   [{"participantId": "did:web:hospital.example",
     "endpointURL": "https://hospital.example/dsp/2025-1"}]
   ```

   - **Who is listed:** members that offer datasets and agree to be shown
     to every other member. This is a rule for the authority, not code. So
     the list is not a list of all members, and a member that is not in it
     is still a member.
   - An address must be `https://`, plain `http://` only with
     `PORTITOR_ALLOW_HTTP`, without a user name, query or fragment.
   - The file is read at start; a change needs a restart. The start stops
     at a file that cannot be read, an unknown key, a wrong entry, a DID or
     an address named twice (two spellings of one DID are one DID), and the
     registry's own DID or address, which would send a reader round in a
     circle. An empty array is allowed, with a warning.
   - At start the log says how many members the file has and its SHA-256,
     so that an operator can compare replicas.
7. **Later, with a first user.** Members from the issuer's records, and
   DSP addresses from the `service` entries of DID documents (DSP allows
   it; the identity does not publish them yet). When the registry
   ships, this becomes a debt.
8. **Several replicas** (ARCHITECTURE principle 14). The list comes from
   the file, so all replicas with the same file answer the same. The
   database holds only the used token ids, so a token is accepted once
   across replicas. No crawl, no lease, no scheduled job. While a changed
   file is rolled out, replicas answer different lists for a moment; that
   is accepted.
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
| 1. Find the members | Consumer to **registry** | `POST /v1/catalog/request` with the registry's address and DID. The registry checks the membership and answers one nested `Catalog` per listed member: its `participantId` (the provider's DID) and the `endpointURL` of its `service` (the provider's DSP address) |
| 2. Choose a dataset | Consumer to **provider** | The same catalog request, with that address and DID. The provider answers the datasets and offers this consumer may see |
| 3. Negotiate | Consumer to **provider** | `POST /v1/negotiations` with `counterPartyAddress` = the `endpointURL` of the data service that the dataset's distribution names in `accessService` (for a Portitor member, the same address as in step 2), `counterPartyId` = the provider's DID, the dataset's id and the offer as it was served. The provider checks the consumer's credentials and the offer's policy, and decides |
| 4. Transfer | Consumer to **provider** | As for any agreement |

- **No new call.** Both management calls exist and take these members
  today, and the catalog call hands on a nested catalog as it came.
- **Trust.** The consumer trusts the registry for the **addresses** of the
  DIDs it lists, not for who is a member: the credential says that. Only the provider's DID can send the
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
- **The console changes** (in 1.8; built). In 1.7 it reads only
  the datasets at the top of a catalog, so for a registry it would show
  "The provider offers you no datasets". Now it shows the nested
  catalogs as a list of members; choosing one sends the catalog request
  of step 2, with that member's address and DID. In 1.7 it also negotiates
  at the address the catalog was read from. Now it uses the address of
  step 3: `accessService` is the id of an entry in the catalog's
  `service`, or the data service itself. EDC 1.0.0 sends the data service
  itself, with an id that is not in `service`, so an object is read before
  an id is looked up. That is the address it shows
  before a negotiation. Without such an address there is no button to
  negotiate, and the page says why.
- **The scenario shows it end to end:** find the provider in the
  registry, negotiate and transfer with the provider, and the registry
  sees neither.

## Options not taken

- **A copy of the members' datasets.** See the table above and
  decision 9.
- **A role of the connector.** Fewer images, and the connector already
  has the parts; but a catalogue is a different job from mediating
  contracts, and the authority would run a connector with no datasets
  of its own (maintainer, 2026-12-06: own image; confirmed 2027-01-01,
  knowing that the own image is, by estimate, about half of the work).
- **The list as a file on a web server.** Less work, but a consumer
  needs a second client for it, and "members only" needs another login.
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

- **What the authority runs:** beside the issuer, the registry and a
  `portitor-identity` for it, with a DID of its own, a key, a database for
  each of the two and two public host names. The issuer's DID cannot
  serve: the caller check needs a credential service in the DID document.
- **A member joins, moves or leaves** in two places: at the issuer and in
  the members file. OPERATING gets one procedure for it, with revoking the
  credentials before editing the list. A revoked member stays in the list
  until someone edits the file. Once the others have read the new status
  list, it can no longer read the member list or finish a contract with a
  Portitor member, but they still find it. The list says
  where a member is; the credential says whether it is one.
- **The registry is not on the path of a contract or of data.** While it
  is down nobody finds new providers; negotiations, transfers and known
  addresses go on. Neither the connector nor the console keeps the last
  list.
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

## Checked before the code (2027-01-01)

A hand-written list in the form of decision 5, served by a plain web
server without a caller check, read by a Portitor connector (`main` at
`c4ab4a7`) and by EDC 1.0.0's control plane with its IdentityHub:

- it is valid against DSP's `catalog-schema.json` with 0, 3 and 250
  members;
- both management APIs gave it back byte for byte; 250 members are 148 kB,
  and a Portitor consumer reads at most 16 MiB;
- with only the DID and the address from the list, Portitor negotiated
  with EDC and EDC with Portitor; both negotiations ended `FINALIZED`.

## Not verified

- The caller check of a registry: the experiment had none. The DCP
  verifier test kit and the EDC interop test run against the real one.
- EDC's crawler was read in its source (1.0.0), not run. It gets no
  members from the list, so no test runs it; the interop test reads the
  list through EDC's management API.
- Whether a DID and an address are enough for a person who looks for a
  provider. No user has said so yet, and no first user is named. A name
  can be added later as an optional key.

## Corrected on 2027-01-01

Before any code, the decisions were compared with the code and with EDC
1.0.0, released after this ADR was written.

- **EDC's crawler does not follow the list any more.** That was one reason
  for a list and one against a plain file. The other reasons stand: hidden
  datasets cannot leak, the datasets are always the member's own, and it is
  far less work than a copy.
- **Decision 3** said the caller check moves "unchanged" and left the crate
  open.
- **Decision 4** said "the same check as any Portitor catalog", which since
  ADR 0045 is done in two halves.
- **New:** the ids in the list, the format and checks of the members file,
  who is listed, what the authority runs, members that leave, and what
  happens while the registry is down.
