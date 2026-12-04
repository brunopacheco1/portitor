// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// Transfers on the connector page: as consumer (/v1/transfers) and as
// provider (/v1/provided-transfers), with suspend, start, complete and
// end (docs/api/management-openapi.json). The data address shows only
// when the API returned it: it leaves it out for a token without
// management-api:edrs:read (ADR 0034, decision 6).

import { call, untilState, withQuery } from "./api.js";
import { mayReadDataAddress } from "./session.js";
import { button, element, replace, report, table, text } from "./dom.js";

const COMPONENT = "connector";

// The actions on a transfer, the path after its pid, and the states in
// which each one makes sense. The API checks the state again.
const ACTIONS = [
  { label: "Suspend", path: "suspension", when: ["STARTED"] },
  { label: "Start", path: "start", when: ["SUSPENDED"] },
  { label: "Complete", path: "completion", when: ["STARTED"] },
  { label: "End", path: "termination", when: ["REQUESTED", "STARTED", "SUSPENDED"] },
];

/** POST /v1/transfers under an agreement, then waits until STARTED or TERMINATED. */
export async function startTransfer(page, agreementId) {
  replace(page.status, element("p", {}, `Requesting a transfer under ${agreementId}…`));
  const started = await call(COMPONENT, "POST", "/v1/transfers", { agreementId });
  if (!started.ok) {
    report(page.status, started, "");
    return;
  }
  const path = `/v1/transfers/${encodeURIComponent(started.data.consumerPid)}`;
  // the transfer once it started or ended, or the last answer
  const settled = await untilState(COMPONENT, path, ["STARTED", "TERMINATED"]);
  if (!settled.ok) {
    report(page.status, settled, "");
  } else if (settled.data.state === "STARTED") {
    const done = element("p", { class: "ok" }, `Transfer ${settled.data.consumerPid} started.`);
    replace(page.status, done, dataAddress(page, settled.data));
  } else {
    const termination = settled.data.termination;
    const reason = termination ? text(termination.reason) : "no reason given";
    const message = `The transfer ended in ${settled.data.state}: ${reason}.`;
    replace(page.status, element("p", { class: "refused", role: "alert" }, message));
  }
  await showTransfers(page);
}

/** Where to fetch the data, or why it is not shown. */
function dataAddress(page, transfer) {
  const address = transfer.dataAddress;
  if (!address) {
    if (!mayReadDataAddress(page.session)) {
      const why = "The data address is not shown: it needs management-api:edrs:read.";
      return element("p", { class: "empty" }, why);
    }
    const when = "No data address (it is there while the transfer is STARTED or SUSPENDED).";
    return element("p", { class: "empty" }, when);
  }
  const properties = Array.isArray(address.endpointProperties) ? address.endpointProperties : [];
  const token = properties.find((property) => property.name === "authorization");
  return element(
    "div",
    { class: "data-address" },
    element(
      "p",
      {},
      "Fetch the data with GET ",
      element("code", {}, text(address.endpoint)),
      " and the header Authorization: Bearer <token>.",
    ),
    token
      ? element(
          "details",
          {},
          element("summary", {}, "Show the token"),
          element("pre", { class: "json" }, token.value),
        )
      : null,
  );
}

/** The action buttons for one transfer, at `base` (/v1/transfers or /v1/provided-transfers). */
function actions(page, base, pid, state, refresh) {
  const buttons = [];
  for (const action of ACTIONS) {
    if (!action.when.includes(state)) {
      continue;
    }
    buttons.push(
      button(action.label, async () => {
        const path = `${base}/${encodeURIComponent(pid)}/${action.path}`;
        const result = await call(COMPONENT, "POST", path);
        report(page.status, result, `${action.label}: asked for ${pid}.`);
        await refresh();
      }),
      " ",
    );
  }
  return buttons.length > 0 ? buttons : "–";
}

/** GET /v1/transfers (as consumer), one page at a time. */
export async function showTransfers(page, after = "") {
  const place = document.getElementById("transfers");
  const answer = await call(COMPONENT, "GET", withQuery("/v1/transfers", { after, limit: 50 }));
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const refresh = () => showTransfers(page, after);
  const columns = [
    ["Consumer pid", (transfer) => element("code", {}, transfer.consumerPid)],
    ["Provider", (transfer) => transfer.counterPartyId],
    ["Agreement", (transfer) => element("code", {}, transfer.agreementId)],
    ["Format", (transfer) => transfer.format],
    ["State", (transfer) => transfer.state],
    ["Data address", (transfer) => (transfer.dataAddress ? dataAddress(page, transfer) : "–")],
  ];
  if (page.mayWrite) {
    columns.push([
      "Action",
      (transfer) => actions(page, "/v1/transfers", transfer.consumerPid, transfer.state, refresh),
    ]);
  }
  const next = answer.data.next;
  const more = next ? button("Next page", () => showTransfers(page, next)) : null;
  const transfers = table("Transfers as consumer", columns, answer.data.transfers, "No transfers.");
  replace(place, transfers, more);
}

/** GET /v1/provided-transfers (as provider), one page at a time. */
export async function showProvidedTransfers(page, after = "") {
  const place = document.getElementById("provided-transfers");
  const query = withQuery("/v1/provided-transfers", { after, limit: 50 });
  const answer = await call(COMPONENT, "GET", query);
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const refresh = () => showProvidedTransfers(page, after);
  const columns = [
    ["Provider pid", (transfer) => element("code", {}, transfer.providerPid)],
    ["Consumer", (transfer) => transfer.counterPartyId],
    ["Dataset", (transfer) => element("code", {}, transfer.datasetId)],
    ["Agreement", (transfer) => element("code", {}, transfer.agreementId)],
    ["State", (transfer) => transfer.state],
    ["Updated", (transfer) => text(transfer.updatedAt)],
  ];
  if (page.mayWrite) {
    columns.push([
      "Action",
      (transfer) =>
        actions(page, "/v1/provided-transfers", transfer.providerPid, transfer.state, refresh),
    ]);
  }
  const next = answer.data.next;
  const more = next ? button("Next page", () => showProvidedTransfers(page, next)) : null;
  const transfers = table("Transfers as provider", columns, answer.data.transfers, "No transfers.");
  replace(place, transfers, more);
}
