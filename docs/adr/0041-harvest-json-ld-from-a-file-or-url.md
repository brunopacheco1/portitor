<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0041: Harvest datasets as JSON-LD from a file or a URL

- Status: **Proposed** (2026-12-06)
- Date: 2026-12-06
- Scope: release 1.8. Amends
  [ADR 0020](0020-dataset-harvest.md) ("Source and copy"); answers
  [TD-67](../RISKS_AND_TECHNICAL_DEBTS.md#td-67).
- Decisions already taken by the maintainer (2026-12-05): the source is
  JSON-LD, from a file or a URL, chosen in the settings; no Turtle and
  no catalogue API (CKAN, SPARQL). The URL points to a catalogue of the
  same organisation, never to a central one. Offers come with each
  dataset; the connector does not join datasets and offers.

## Context

Harvest is the connector pulling its own provider's datasets, each with
its offers, into a read copy (ADR 0020). Today the only source is
`PORTITOR_DATASETS_FILE`: a JSON array of DSP `Dataset` objects without
`@context`. An organisation that keeps its descriptions in its own
catalogue must copy them to a file on the connector's disk.

Three facts limit the choice (checked 2026-12-06):

- The catalog's `@context` is the DSP 2025-1 context URL alone, and
  datasets write every term outside its prefixes as a full IRI
  (ADR 0005, maintainer, 2026-11-14). The DSP check reads each entry
  in that compact form (`crates/portitor-connector/src/harvest/check.rs`).
- Portitor's only JSON-LD crate, `oxjsonld` 0.2.7, turns JSON-LD into
  RDF and RDF into JSON-LD. It has no compaction or framing algorithm
  (its `JsonLdProfile` only names those forms). So turning a document
  with any other `@context` into DSP's compact form needs code we do not
  have.
- Contexts are never fetched: the SHACL engine takes them only from a
  local map (`crates/portitor-shacl/src/jsonld.rs`).

URLs the operator chooses are never checked against the rule for
internal addresses (`crates/portitor-runtime/src/internal_addresses.rs`),
so a URL on the organisation's own network needs no exception.

## Decision (proposed)

1. **The document.** A JSON-LD document with `"@context"` set to the
   DSP 2025-1 context URL alone, and either a `Catalog` whose `dataset`
   holds the datasets, or an array of `Dataset` objects. The entries
   have the same form as in the datasets file today (offers in
   `hasPolicy`, `portitor:source`, `portitor:accessPolicy`). A document
   whose `@context` is anything else is refused with a message that
   names it; the copy stays as it was (ADR 0020). This is valid JSON-LD
   that any JSON-LD processor reads, and it is what a DSP catalog
   response looks like, so a catalogue that can write DSP's form needs
   no conversion.
2. **The old file keeps working.** A file that is a JSON array with no
   `@context` is read as today (frozen interface,
   [STABILITY](../STABILITY.md)).
3. **File or URL.** A new setting, `PORTITOR_DATASETS_URL`, an `http://`
   or `https://` URL, read at each run with `GET` and
   `Accept: application/ld+json`. It and `PORTITOR_DATASETS_FILE`
   exclude each other; both set stops the start. `http://` follows the
   rule of the other operator URLs (`PORTITOR_ALLOW_HTTP`). The size
   limit of the file (256 MiB) applies to the body; a timeout and a
   status other than 200 fail the run and keep the copy. The URL is
   inside the participant, like its data sources, so it gets
   `traceparent` when telemetry is on (ADR 0023,
   [DEPLOYING](../DEPLOYING.md)).
4. **Authentication to the source** (maintainer, 2026-12-06). Optional:
   a bearer token read from a file named by
   `PORTITOR_DATASETS_URL_TOKEN_FILE`, never from the environment, sent
   as `Authorization: Bearer` (RFC 6750, section 2.1) to that URL only.
   The file is read at each run, so a token can be replaced without a
   restart. The token never appears in a log, span or job run.
5. **One more adapter, nothing else changes.** A `UrlSource` behind the
   existing `DatasetSource` port, in the connector crate; checks,
   storage and the DSP code are unchanged.
6. **Several replicas** (ARCHITECTURE principle 14): a harvest run
   already holds the lease `job`/`dataset_harvest` in the database
   ([ADR 0029](0029-several-replicas.md), decision 6); the URL source
   changes nothing there.

## Options not taken

- **Any `@context`, compacted to DSP's.** Needs a JSON-LD compaction
  algorithm: our own (a large, risky piece of code) or a new crate.
  Later, if a catalogue cannot write DSP's form.
- **Turtle.** Same problem, plus framing the graph back into JSON
  (maintainer, 2026-12-05: no).
- **A central catalogue as the source.** Central health catalogues
  describe datasets but hold no DSP offers: in HealthDCAT-AP release 8
  `odrl:hasPolicy` is optional and sits on the Distribution (maintainer,
  2026-12-05: never a central one).

## Consequences

- An organisation serves its descriptions from its own catalogue over
  HTTP; the connector needs no shared disk.
- The new settings get a line in [STABILITY](../STABILITY.md) and
  [DEPLOYING](../DEPLOYING.md#dataset-harvest).
- [TD-67](../RISKS_AND_TECHNICAL_DEBTS.md#td-67) closes; any `@context`
  stays open as a smaller debt.
