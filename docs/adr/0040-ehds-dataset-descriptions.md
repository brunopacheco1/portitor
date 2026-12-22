<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0040: Dataset descriptions with the EHDS minimum metadata

- Status: **Proposed** (2026-12-06, revised 2026-12-22 after a review)
- Date: 2026-12-06
- Scope: release 1.8
  ([ROADMAP](../ROADMAP.md#18-data-holder-describe-datasets-the-ehds-way)).
  Builds on ADR 0005 (schema and vocabulary bundle) and ADR 0020
  (dataset harvest). The data quality and utility label (Art. 78) is
  not decided here: a spike comes first (maintainer, 2026-12-06).
- Decisions already taken by the maintainer: the minimum elements are
  checked by a shape of our own in the demo bundle, on top of the
  HealthDCAT-AP shapes (2026-12-06); those are the shapes of
  **release 9** (2026-12-22; release 8 before that).
- Still for the maintainer to confirm: decision 3 (two elements the act
  asks for that our shape does not require of every dataset; this
  changes the "18 required" of 2026-12-06) and decision 6 (what the EU
  validator gets, and when it counts).

## Context

Under the EHDS, a health data holder gives the health data access body
(HDAB) a description of each dataset (Regulation (EU) 2025/327,
Art. 60(3)), and the HDAB keeps a national catalogue (Art. 77). A
Portitor provider already serves HealthDCAT-AP descriptions in its DSP
catalog and checks them with the bundle's SHACL shapes (ADR 0005). The
roadmap's exit for 1.8: the demo's dataset passes the HealthDCAT-AP
shapes and the EU validator, and lists each minimum element.

## What the sources say (read 2026-12-05 to 2026-12-22)

| Fact | Source |
| --- | --- |
| The Art. 77(4) act is adopted: Commission Implementing Regulation (EU) 2026/2098 of 18 September 2026. It applies from 26 March 2029 (Art. 4). | [EUR-Lex, OJ L 2026/2098](https://eur-lex.europa.eu/legal-content/EN/TXT/?uri=OJ%3AL_202602098) |
| Art. 3: holders "shall express the minimum metadata elements" using the "definitions, structure, cardinalities and controlled vocabularies" of HealthDCAT-AP. Art. 1(3): extra elements are allowed. | same |
| Annex Part A links HealthDCAT-AP's **latest** release (`/healthdcat-ap/releases/latest/`), not a fixed one. Part C fixes one vocabulary: the health data categories of EHDS Art. 51(1)(a) to (q). | same |
| Annex Part B lists 27 elements by name only. 8 carry a condition ("where applicable", "where such legal acts ... exists", "where the dataset is subject to restricted or non-public access", "where temporal information exists"). For a ninth, Variables, "where applicable" is about the details, not the element. | same |
| HealthDCAT-AP's latest release is **release 9** (December 2026); `/releases/latest/` leads there. | [release 9](https://data.health.europa.eu/healthdcat-ap/releases/release-9/) |
| Release 9 replaces the provisional namespace `http://healthdataportal.eu/ns/health#` with `https://data.health.europa.eu/healthdcat-ap/ns/health/`. It adds one mandatory property, `healthdcatap:trustedHealthDataHolder` (a boolean) on the custodian. Its shapes import DCAT-AP 3.0.1, not 3.0.0. | [changelog](https://data.health.europa.eu/healthdcat-ap/releases/release-9/changelog.html) |
| The release 9 public shapes require 8 properties on every Dataset (`dct:accessRights`, `dcatap:applicableLegislation`, `dcat:distribution`, `dct:identifier`, `dcat:theme`, `healthdcatap:hdab`, `healthdcatap:healthCategory`, `healthdcatap:hasStructuredData`), and `healthdcatap:hasVariables` when `hasStructuredData` is true. The non-public shapes add `dcat:contactPoint`, `dcat:keyword`, `dct:provenance` and `dct:type`. The same as in release 8. | [public-shapes.ttl](https://data.health.europa.eu/healthdcat-ap/releases/release-9/html/shacl/HealthDCAT-AP_validator/config/rdf-validator/ehds/shapes/public-shapes.ttl) |
| The DCAT-AP 3.0.1 shapes require only `dct:title` and `dct:description` on a Dataset. | [DCAT-AP 3.0.1 shapes](https://semiceu.github.io/DCAT-AP/releases/3.0.1/html/shacl/shapes.ttl) |
| `dpv:hasPersonalData` names the **types** of personal data in the dataset, from DPV's list. No value says "no personal data" ([issue 68](https://code.europa.eu/healthdataeu/healthdcat-ap/-/issues/68), open). The act's element "indicates whether the dataset contains personal data". | release 9; Annex Part B |
| A `dct:conformsTo` value must come from the Health Technical Standards list (FHIR, OMOP and others). The list has no entry for HealthDCAT-AP itself, nor for "no standard". | release 9, `mdr-vocabularies.shape.ttl` |
| The HealthData@EU validator is an instance of the EU Interoperability Test Bed with a REST API (`/shacl/ehds/api/validate`) and three types: public, non-public, restricted. On 2026-12-22 it still checked the **release 8** namespace: a synthetic release 9 dataset failed with `hdab`, `healthCategory` and `hasStructuredData` missing. | [api/info](https://health-data-itb-rdf-validator.data.health.europa.eu/shacl/ehds/api/info) |

## Decision (proposed)

1. **The 27 elements and their properties.** The act names elements,
   not properties. This table maps them to HealthDCAT-AP release 9; it
   is our reading, checked against the release 9 specification, and
   the shape below uses it. `healthdcatap:` is the release 9 namespace.

   | Element | Property | Condition in Part B |
   | --- | --- | --- |
   | Access rights | `dct:accessRights` | |
   | Applicable legislation | `dcatap:applicableLegislation` | where it exists |
   | Code values | `healthdcatap:hasCodeValues` | where applicable |
   | Coding system | `healthdcatap:hasCodingSystem` | where applicable |
   | Contact point | `dcat:contactPoint` | |
   | Conforms to | `dct:conformsTo` | none in the act; see decision 3 |
   | Custodian | `geodcatap:custodian`, with `healthdcatap:trustedHealthDataHolder` on it | |
   | Description | `dct:description` | |
   | Distribution | `dcat:distribution` | |
   | Geographical coverage | `dct:spatial` | where applicable |
   | Has personal data | `dpv:hasPersonalData` | none in the act; see decision 3 |
   | Health data access body | `healthdcatap:hdab` | restricted or non-public access |
   | Health data category | `healthdcatap:healthCategory` | |
   | Health theme | `healthdcatap:healthTheme` | |
   | Identifier | `dct:identifier` | |
   | Is structured | `healthdcatap:hasStructuredData` | |
   | Keyword | `dcat:keyword` | |
   | Language | `dct:language` | |
   | Number of records | `healthdcatap:numberOfRecords` | where applicable |
   | Number of unique individuals | `healthdcatap:numberOfUniqueIndividuals` | personal data, where applicable |
   | Provenance | `dct:provenance` | |
   | Publisher | `dct:publisher` | |
   | Temporal coverage | `dct:temporal` | where temporal information exists |
   | Title | `dct:title` | |
   | Type | `dct:type` | |
   | Variables | `healthdcatap:hasVariables` | none on the element; see decision 2 |
   | Was generated by | `prov:wasGeneratedBy` | |

2. **One shape of our own, in the demo bundle.** A SHACL Core file,
   role `datasets`, with `sh:minCount 1` on 16 elements: those without a
   condition, except Variables (below) and the two of decision 3. It
   sits beside the release 9 shapes, never in place of them, and is
   written in Portitor's own namespace, with a comment naming 2026/2098
   and the release it was checked against. It adds no property, only
   cardinalities on HealthDCAT-AP's own.

   **Why stricter than HealthDCAT-AP.** Release 9 leaves many of these
   elements optional (for example language, publisher and custodian).
   But Art. 3 says holders "shall provide" the Part B elements, so we
   read an element without a condition as required. This is our reading
   of a tension in the act.

   **What stays out.** The 8 elements with a condition, which SHACL Core
   cannot express; the release 9 shapes already require two of them
   (`applicableLegislation`, `hdab`). And Variables: an unstructured
   dataset has none to list, and the release 9 shapes require them for
   structured data.
3. **Two elements are not required of every dataset**, because
   release 9 gives some datasets no true value for them:
   - `dpv:hasPersonalData`, required for `NON_PUBLIC` datasets only.
     HealthDCAT-AP describes public and restricted datasets as not
     personal, and the property cannot say "none".
   - `dct:conformsTo`, not required. A dataset that follows a standard of
     the list names it. One that follows none (a plain table of counts)
     would have to name a standard it does not follow.

   When this ADR is accepted, both gaps are recorded as one debt, until
   HealthDCAT-AP closes them (issue 68 for the first).
4. **Pinned, not latest.** The act follows HealthDCAT-AP's latest
   release; a bundle cannot, because its files are signed and hashed.
   The demo bundle pins release 9 and the shape names it. A new
   release is a new bundle version (ADR 0005), and the authority
   decides when. Moving the demo from release 8 is part of this work:
   a new bundle folder (shapes, code lists, DCAT-AP 3.0.1), the new
   namespace in the examples, scenarios and tests, and
   `trustedHealthDataHolder` on each custodian. It comes first, in its
   own pull request. No component knows the namespace, so an authority
   may stay on its release 8 bundle.
5. **The demo datasets** (`examples/healthdcat-datasets.json`).
   `cancer-registry-extract` gets every element that is true for it, and
   becomes structured. It holds pseudonymised records about persons, so
   it becomes `NON_PUBLIC` (today `RESTRICTED`, which release 9 keeps for
   data that is not personal). Release 9 says `NON_PUBLIC` data is
   available only through an HDAB; the two-party demo offers this
   synthetic dataset directly to members, to show credential
   constraints. Its description and the scenario's README say that this
   is not an EHDS access path; the data-permits scenario shows one.

   `hospital-admissions` (public counts) passes the new shape too.
   `bed-occupancy` stays the invalid example. The other scenarios use the
   same bundle, so their six datasets (data-permits, hdab-intermediary,
   edc-interop) get the required elements in the same pull request as the
   shape. Terms outside the DSP context's prefixes stay full IRIs, as
   ADR 0005 requires.
6. **The EU validator in a test, not in the connector.** A test that is
   not part of `cargo test` (it needs the network) sends one dataset at a
   time: the **source** entry without `portitor:source`, with the DSP
   2025-1 context, before the connector adds anything. It expects no
   violation; warnings pass (the validator answers `sh:conforms false`
   for warnings too).

   The test first sends a small, known-good release 9 dataset. If that
   fails, the result is "the validator is not on release 9", not a
   failure of our description. That is the case today. Until it changes,
   the release 9 shapes in the bundle are the check.

   The test runs in the release checks ([RELEASING](../RELEASING.md)).
   Its result and date are written down. A validator that is down or on
   another release does not block ours. The connector never calls it.
7. **Sending descriptions to the HDAB is not in Portitor.** The act
   fixes the content, not how it travels. National catalogues take
   descriptions by form, upload or harvest (for example the French
   Health Data Hub's editor with Turtle import, and Health-RI pulling
   from FAIR Data Points), and HealthData@EU takes them from national
   contact points over eDelivery (TEHDAS2 D7.3). The holder sends the
   same description its catalogue holds; Portitor adds no channel.

## Consequences

- The exit criterion of 1.8 becomes testable: shapes (release 9 and
  ours), the validator, and the table above.
- What the DSP catalog serves is not what the validator accepts (tried
  2026-12-22). The connector adds the bundle's profile as
  `dct:conformsTo` (ADR 0005), which is not in the standards list, and an
  `accessService` to each distribution, which the DSP context reads as
  text; and DSP's `format` value (`HttpData-PULL`) is not an EU file
  type. So a holder sends the HDAB its own source description, without
  `portitor:source` and DSP's `format`, never a copy from the DSP
  catalog. The connector keeps adding the profile: consumers use it to
  see which rules a dataset passed.
- A holder outside the demo uses its own authority's bundle. Our shape
  is an example an authority may copy, not a rule Portitor imposes.
- The table is a reading of the act. If the Commission publishes its
  own mapping, the table follows it.

## Not verified

- The French Health Data Hub and Health-RI statements of decision 7:
  their sources are not linked yet.
