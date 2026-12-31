<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0041: Harvest datasets as JSON-LD from a file or a URL

- Status: **Accepted** (2026-12-22, by the maintainer, with the changes
  of a review; proposed on 2026-12-06)
- Date: 2026-12-06
- Scope: release 1.8. Amends
  [ADR 0020](0020-dataset-harvest.md) ("Source and copy"); answers
  part of [TD-67](../RISKS_AND_TECHNICAL_DEBTS.md#td-67).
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
so a URL on the organisation's own network needs no exception. The
same holds today for each dataset's `portitor:source`, because the
operator writes the file. With a URL that stops being true: whoever can
edit the catalogue writes `portitor:source` and the offers. Such a
person could name an internal service as a source and offer it to a
partner. Decision 5 closes that.

## Decision

1. **The document.** One JSON-LD object: a DSP `Catalog` with
   `"@context"` set to the DSP 2025-1 context URL alone (the string, or
   a list with only that string), and its datasets in `dataset`. The
   entries have the same form as in the datasets file today: offers in
   `hasPolicy`, `portitor:source`, `portitor:accessPolicy`, and **no**
   `accessService`, which the connector adds itself. A document with
   any other `@context` is refused with a message that names it; the
   copy stays as it was (ADR 0020). A repeated key is refused, as today.

   So the producer converts its catalogue to this form. A DSP catalog
   taken from another connector does not work as it is: DSP requires
   `accessService` on each distribution.
2. **The old file keeps working.** A JSON array with no `@context` is
   read as today, from a file (frozen interface,
   [STABILITY](../STABILITY.md)). The file may also hold the new form;
   the URL takes only the new form.
3. **File or URL.** A new setting, `PORTITOR_DATASETS_URL`, read at each
   run with `GET` and `Accept: application/ld+json`. It and
   `PORTITOR_DATASETS_FILE` exclude each other; both set stops the
   start.
   - `https://`; plain `http://` only with `PORTITOR_ALLOW_HTTP`, as for
     the bundle URL. Data sources may use plain `http://`; this URL may
     not, because the document carries the policies and a token travels
     with the request. For an internal certificate, see "Private CAs"
     in [DEPLOYING](../DEPLOYING.md).
   - A user name or password in the URL is refused. A query is allowed,
     but jobs and logs show the URL without it.
   - Redirects are not followed. The body limit is that of the file
     (256 MiB), the time limit that of a bundle download (120 s).
   - The URL is inside the participant, so it gets `traceparent` when
     telemetry is on (ADR 0023).
4. **Authentication to the source** (maintainer, 2026-12-06). Optional:
   a bearer token read from a file named by
   `PORTITOR_DATASETS_URL_TOKEN_FILE`, never from the environment, sent
   as `Authorization: Bearer` (RFC 6750, section 2.1) to that URL only.
   The file is read at each run, so a token can be replaced without a
   restart. The token never appears in a log, span or job run. The
   setting without a URL stops the start.
5. **Where data may come from** (maintainer, 2026-12-22). With
   `PORTITOR_DATASETS_URL`, a new setting is required:
   `PORTITOR_DATASETS_ALLOWED_SOURCES`, a list of the hosts (with port,
   when it is not the default one) and `s3://` buckets that a
   `portitor:source` may name. An entry that names another one is
   rejected, as any wrong entry. Without the setting the start stops.
   With a file the setting is optional, and without it nothing changes.
   The list is part of the rules version, so a changed list makes the
   start check the stored datasets again, with their stored source. One
   whose source is not on the list is **hidden**, not kept in its previous
   version: no new contract. Transfers under existing agreements keep
   working, as ADR 0020 says.
   *Added in 1.8, when built:* every run hides such a dataset too, not
   only the start. A replica that still has the older list may have
   written it since (principle 14).
   DEPLOYING says plainly: who can write to the catalogue decides which
   of these sources are offered, to whom and under which policy.
6. **An answer that is not complete changes nothing** (maintainer,
   2026-12-22). A run withdraws every dataset that is not in the
   source, so a partial answer must not pass for a full one. The run
   fails and the copy stays when:
   - the status is not 200, the time is up or the body is too large;
   - the answer has a `Link` header with `rel="next"` (a first page);
   - the `Catalog` has nested `catalog` entries;
   - `dataset` is missing or empty.

   So a URL cannot withdraw the last dataset; to do that, the operator
   uses a file with an empty array, which means "none" as today.

   *Added in 1.8, when built (maintainer, 2026-12-31):* the last two
   rules are about the document, so they hold for a `Catalog` in a file
   too. Only the old form, an empty array, means "none". The run also
   fails when no dataset of a `Catalog` has an `@id` that can be read:
   such a document names nothing, and would withdraw every stored dataset.
7. **What changes in the code.** A `UrlSource` behind the `DatasetSource`
   port. The port is synchronous today and the first harvest runs inside
   the start, so the port becomes asynchronous (or the body is fetched
   outside the blocking part, but after the status is read, and again
   for each new try). When the start run fails for a URL and there
   is no copy yet, the connector tries again soon, with a growing delay,
   instead of serving an empty catalog until the next interval. The
   checks, the storage and the DSP code stay the same.

   *Added in 1.8, when built (maintainer, 2026-12-31):* the port stays
   synchronous. Each try downloads on a short-lived thread of its own,
   after the status is read, and the run waits for it. The retries come
   after 5 seconds, then after twice as long each time, at most 5 minutes.
   They come when the start run failed and there is no dataset to offer,
   and end once a run reads the URL. A run that cannot read the URL and
   loses the commit to another replica writes only its job again, without a
   new download: replicas that start together would otherwise wait for a
   catalogue that hangs one after the other. A download that is going on
   when the connector stops is waited for at most 5 seconds.
8. **Several replicas** (ARCHITECTURE principle 14). Scheduled runs hold
   the lease `job`/`dataset_harvest`
   ([ADR 0029](0029-several-replicas.md), decision 6). Start runs and
   runs after a new bundle hold none: the compare-and-swap commit keeps
   them right, at the price of at least one download per replica. The
   retries of decision 7 hold no lease either; they stop as soon as any
   replica has written a copy.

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
- [TD-67](../RISKS_AND_TECHNICAL_DEBTS.md#td-67) stays open, smaller: a
  holder still converts its catalogue to DSP's form.
- `unchanged` compares the bytes of the answer. A catalogue that writes
  a time stamp or changes the order causes a full check at each run;
  DEPLOYING asks for stable output.

## Not verified

- Which catalogue product can write this form today. None is known to
  us. If a first user needs a conversion, a small script in `examples/`
  comes before any code for other contexts.
