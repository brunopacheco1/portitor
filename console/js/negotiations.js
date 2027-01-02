// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// Negotiations on the connector page, as consumer (/v1/negotiations,
// docs/api/management-openapi.json): start one from an offer, and the
// list with a transfer button for each agreement.

import { call, untilState, withQuery } from "./api.js";
import { button, element, replace, report, table, text } from "./dom.js";
import { startTransfer } from "./transfers.js";

const COMPONENT = "connector";

/**
 * POST /v1/negotiations with `provider` ({address, did}), then waits until
 * FINALIZED or TERMINATED.
 */
export async function negotiate(page, provider, datasetId, offer) {
  replace(page.status, element("p", {}, `Negotiating ${offer["@id"]}…`));
  const started = await call(COMPONENT, "POST", "/v1/negotiations", {
    counterPartyAddress: provider.address,
    counterPartyId: provider.did,
    datasetId,
    offer,
  });
  if (!started.ok) {
    report(page.status, started, "");
    return;
  }
  const path = `/v1/negotiations/${encodeURIComponent(started.data.consumerPid)}`;
  const ended = await untilState(COMPONENT, path, ["FINALIZED", "TERMINATED"]);
  if (!ended.ok) {
    report(page.status, ended, "");
  } else if (ended.data.state === "FINALIZED") {
    report(page.status, ended, `Agreement ${ended.data.agreement["@id"]}: you can now start a transfer below.`);
  } else {
    const reason = ended.data.termination ? text(ended.data.termination.reason) : "no reason given";
    replace(page.status, element("p", { class: "refused", role: "alert" }, `The negotiation ended in ${ended.data.state}: ${reason}.`));
  }
  await showNegotiations(page);
}

/** GET /v1/negotiations, one page at a time; a transfer button for each agreement. */
export async function showNegotiations(page, after = "") {
  const place = document.getElementById("negotiations");
  const answer = await call(COMPONENT, "GET", withQuery("/v1/negotiations", { after, limit: 50 }));
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const columns = [
    ["Consumer pid", (negotiation) => element("code", {}, negotiation.consumerPid)],
    ["Provider", (negotiation) => negotiation.counterPartyId],
    ["State", (negotiation) => negotiation.state],
    ["Agreement", (negotiation) => (negotiation.agreement ? element("code", {}, negotiation.agreement["@id"]) : "–")],
    ["Updated", (negotiation) => text(negotiation.updatedAt)],
  ];
  if (page.mayWrite) {
    columns.push([
      "Action",
      (negotiation) =>
        negotiation.state === "FINALIZED" && negotiation.agreement
          ? button("Transfer", () => startTransfer(page, negotiation.agreement["@id"]))
          : "–",
    ]);
  }
  const more = answer.data.next
    ? button("Next page", () => showNegotiations(page, answer.data.next))
    : null;
  replace(place, table("Negotiations", columns, answer.data.negotiations, "No negotiations."), more);
}
