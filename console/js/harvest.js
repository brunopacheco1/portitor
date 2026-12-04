// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// Harvest jobs on the connector page (ADR 0020): what the last reads
// of the datasets source found, and each refused entry with its reason.
// The connector does not list its datasets: it is not a catalogue
// (ADR 0035, decision 8; docs/spikes/1.7-where-data-users-find-datasets.md).

import { call, withQuery } from "./api.js";
import { button, element, replace, table, text } from "./dom.js";

const COMPONENT = "connector";

/** GET /v1/harvest-jobs, newest first, one page at a time. */
export async function showHarvestJobs(page, after = "") {
  const place = document.getElementById("harvest-jobs");
  const answer = await call(COMPONENT, "GET", withQuery("/v1/harvest-jobs", { after, limit: 20 }));
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const detail = element("div", { id: "harvest-job-detail" });
  const counts = (job) =>
    `seen ${job.counts.seen}, added ${job.counts.added}, updated ${job.counts.updated}, ` +
    `unchanged ${job.counts.unchanged}, withdrawn ${job.counts.withdrawn}, rejected ${job.counts.rejected}`;
  const columns = [
    ["Id", (job) => String(job.id)],
    ["Kind", (job) => job.kind],
    ["Started", (job) => job.startedAt],
    ["Outcome", (job) => job.outcome],
    ["Counts", counts],
    ["Summary", (job) => job.summary],
    ["Refused entries", (job) => (job.counts.rejected > 0 ? button("Show", () => showJob(job.id, detail)) : "–")],
  ];
  const more = answer.data.next !== null && answer.data.next !== undefined
    ? button("Older jobs", () => showHarvestJobs(page, answer.data.next))
    : null;
  replace(place, table("Harvest jobs", columns, answer.data.jobs, "No harvest jobs yet."), more, detail);
}

/** GET /v1/harvest-jobs/{id}: the entries it refused. */
async function showJob(id, place) {
  const answer = await call(COMPONENT, "GET", `/v1/harvest-jobs/${encodeURIComponent(id)}`);
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const columns = [
    ["Dataset", (error) => text(error.datasetId)],
    ["Position", (error) => text(error.position)],
    ["Check", (error) => error.check],
    ["Reason", (error) => error.message],
  ];
  replace(place, table(`Entries refused by job ${id}`, columns, answer.data.errors, "No refused entries."));
}
