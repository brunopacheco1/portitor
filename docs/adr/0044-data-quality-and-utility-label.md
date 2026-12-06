<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0044: The data quality and utility label waits for HealthDCAT-AP

- Status: **Proposed** (2026-12-06)
- Date: 2026-12-06
- Scope: release 1.8. Follows the
  [spike](../spikes/1.8-data-quality-and-utility-label.md) the
  maintainer asked for on 2026-12-06. Builds on
  [ADR 0040](0040-ehds-dataset-descriptions.md).

## Context

EHDS Art. 78 introduces a data quality and utility label. Its
implementing act is a draft (feedback until 4 January 2027). The draft
asks holders to give the HDAB structured scores and levels per metric
with the dataset description, and leaves their form to a future
HealthDCAT-AP extension (recital 7). The roadmap rule: never a field of
our own. Facts and sources are in the spike.

## Decision (proposed)

1. **1.8 adds no label field.** No score, level, star or metric in any
   Portitor type, setting or shape.
2. **The quality annotation passes through.** A dataset may carry
   `dqv:hasQualityAnnotation`, as HealthDCAT-AP release 8 defines it,
   pointing to the holder's label document. The connector stores and
   serves it like any other property, checked only by the bundle's
   shapes; it does not read it.
3. **The demo dataset shows it.** `examples/healthdcat-datasets.json`
   gets one quality annotation, linking to an example label document
   marked as an example.
4. **A new debt** records what waits: structured scores and levels in
   the description, when HealthDCAT-AP defines them, and the adopted
   act. The next decision is taken when either is published.

## Consequences

- No code change in 1.8 beyond the demo dataset.
- Nothing to undo if the draft changes.
- A holder that must show a label before 2029 links to it; the HDAB
  and the Commission's tool do the rest.
