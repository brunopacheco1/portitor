<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0040: Dataset descriptions with the EHDS minimum metadata

- Status: **Proposed** (2026-12-06)
- Date: 2026-12-06
- Scope: release 1.8
  ([ROADMAP](../ROADMAP.md#18-data-holder-describe-datasets-the-ehds-way)).
  Builds on ADR 0005 (schema and vocabulary bundle) and ADR 0020
  (dataset harvest). The data quality and utility label (Art. 78) is
  not decided here: a spike comes first (maintainer, 2026-12-06).
- Decisions already taken by the maintainer (2026-12-06): the minimum
  elements are checked by a shape of our own in the demo bundle, on top
  of the HealthDCAT-AP release 8 shapes.

## Context

Under the EHDS, a health data holder gives the health data access body
(HDAB) a description of each dataset (Regulation (EU) 2025/327,
Art. 60(3)), and the HDAB keeps a national catalogue (Art. 77). A
Portitor provider already serves HealthDCAT-AP descriptions in its DSP
catalog and checks them with the bundle's SHACL shapes (ADR 0005). The
roadmap's exit for 1.8: the demo's dataset passes the HealthDCAT-AP
shapes and the EU validator, and lists each minimum element.

## What the sources say (read 2026-12-05 and 2026-12-06)

| Fact | Source |
| --- | --- |
| The Art. 77(4) act is adopted: Commission Implementing Regulation (EU) 2026/2098 of 18 September 2026. It applies from 26 March 2029 (Art. 4). | [EUR-Lex, OJ L 2026/2098](https://eur-lex.europa.eu/legal-content/EN/TXT/?uri=OJ%3AL_202602098) |
| Art. 3: holders "shall express the minimum metadata elements" using the "definitions, structure, cardinalities and controlled vocabularies" of HealthDCAT-AP. Art. 1(3): extra elements are allowed. | same |
| Annex Part A links HealthDCAT-AP's **latest** release (`/healthdcat-ap/releases/latest/`), not a fixed one. Part C fixes one vocabulary: the health data categories of EHDS Art. 51(1)(a) to (q). | same |
| Annex Part B lists 27 elements by name only. 9 carry a condition ("where applicable", "where such legal acts ... exists", "where the dataset is subject to restricted or non-public access", "where temporal information exists"). | same |
| HealthDCAT-AP's latest release is release 8; `/releases/latest/` leads there. No JSON-LD context of HealthDCAT-AP's own is published. | [release 8](https://data.health.europa.eu/healthdcat-ap/releases/release-8/) |
| The release 8 public shapes require 8 properties on a Dataset (`dct:accessRights`, `dcatap:applicableLegislation`, `dcat:distribution`, `dct:identifier`, `dcat:theme`, `healthdcatap:hdab`, `healthdcatap:healthCategory`, `healthdcatap:hasStructuredData`). They import the DCAT-AP 3.0.0 shapes. | [public-shapes.ttl](https://data.health.europa.eu/healthdcat-ap/releases/release-8/html/shacl/HealthDCAT-AP_validator/config/rdf-validator/ehds/shapes/public-shapes.ttl) |
| The DCAT-AP 3.0.0 shapes have `dct:language`, `dct:spatial`, `dct:temporal`, `dct:provenance`, `prov:wasGeneratedBy`, `dct:type` and `dct:conformsTo` on a Dataset with `sh:nodeKind` only, no `sh:minCount`. So the shapes check their form, not that they are there. | [DCAT-AP 3.0.0 shapes](https://semiceu.github.io/DCAT-AP/releases/3.0.0/html/shacl/shapes.ttl) |
| The HealthData@EU validator is an instance of the EU Interoperability Test Bed with a REST API (`/shacl/ehds/api/validate`) and three types: public, non-public, restricted. Which shapes release it runs is not shown. | [api/info](https://health-data-itb-rdf-validator.data.health.europa.eu/shacl/ehds/api/info) |

## Decision (proposed)

1. **The 27 elements and their properties.** The act names elements,
   not properties. This table maps them to HealthDCAT-AP release 8; it
   is our reading, checked against the release 8 specification, and
   the shape below uses it.

   | Element | Property | Condition in Part B |
   | --- | --- | --- |
   | Access rights | `dct:accessRights` | |
   | Applicable legislation | `dcatap:applicableLegislation` | where it exists |
   | Code values | `healthdcatap:hasCodeValues` | where applicable |
   | Coding system | `healthdcatap:hasCodingSystem` | where applicable |
   | Contact point | `dcat:contactPoint` | |
   | Conforms to | `dct:conformsTo` | |
   | Custodian | `geodcatap:custodian` | |
   | Description | `dct:description` | |
   | Distribution | `dcat:distribution` | |
   | Geographical coverage | `dct:spatial` | where applicable |
   | Has personal data | `dpv:hasPersonalData` | |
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
   | Variables | `healthdcatap:hasVariables` | in part, "where applicable" |
   | Was generated by | `prov:wasGeneratedBy` | |

2. **One shape of our own, in the demo bundle.** A SHACL Core file,
   role `datasets`, with `sh:minCount 1` on the 18 elements without a
   condition. The 9 with a condition stay optional: SHACL Core cannot
   say "where applicable", and the act leaves cardinalities to
   HealthDCAT-AP (Art. 3), so requiring them would be stricter than the
   law. It sits beside the release 8 shapes, never in place of them,
   and is written in Portitor's own namespace, with a comment naming
   2026/2098 and the release it was checked against. It adds no new
   property; only cardinalities on HealthDCAT-AP's own.
3. **Pinned, not latest.** The act follows HealthDCAT-AP's latest
   release; a bundle cannot, because its files are signed and hashed.
   The demo bundle pins release 8 and the shape names it. A new
   release is a new bundle version (ADR 0005), and the authority
   decides when.
4. **The demo dataset.** `examples/healthdcat-datasets.json` gets every
   one of the 27 elements, so it shows each in use. Terms outside the
   DSP context's prefixes stay full IRIs, as ADR 0005 requires for
   the catalog.
5. **The EU validator in a test, not in the connector.** A test that is
   not part of `cargo test` (it needs the network) sends the demo
   description, as the catalog serves it, to the validator's REST API
   and expects no error. It runs in the release checks
   ([RELEASING](../RELEASING.md)), not in every CI run, and the
   connector never calls the validator.
6. **Sending descriptions to the HDAB is not in Portitor.** The act
   fixes the content, not how it travels. National catalogues take
   descriptions by form, upload or harvest (for example the French
   Health Data Hub's editor with Turtle import, and Health-RI pulling
   from FAIR Data Points), and HealthData@EU takes them from national
   contact points over eDelivery (TEHDAS2 D7.3). The holder sends the
   same description its catalogue holds; Portitor adds no channel.

## Consequences

- The exit criterion of 1.8 becomes testable: shapes (release 8 and
  ours), the validator, and the table above.
- A holder outside the demo uses its own authority's bundle. Our shape
  is an example an authority may copy, not a rule Portitor imposes.
- The table is a reading of the act. If the Commission publishes its
  own mapping, the table follows it.

## Not verified

- Which shapes release the EU validator runs.
- Whether HealthDCAT-AP will add a property for the Art. 78 label
  (the spike reads the draft act).
- The exact cardinality of `geodcatap:custodian` and
  `healthdcatap:hasVariables` in the release 8 specification text; the
  shape only adds `sh:minCount`, so it does not depend on them.
