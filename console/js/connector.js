// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// The connector page as a data user: read a provider's catalog, start a
// negotiation from an offer, then a transfer from the agreement
// (docs/api/management-openapi.json). Scopes: management-api; the data
// address needs management-api:edrs:read. Transfers and harvest jobs
// are in transfers.js and harvest.js.

import { call, untilState, withQuery } from "./api.js";
import { allows } from "./session.js";
import { button, element, json, replace, report, table, text } from "./dom.js";
import { componentSetUp, startPage } from "./page.js";
import { showProvidedTransfers, showTransfers, startTransfer } from "./transfers.js";
import { showHarvestJobs } from "./harvest.js";

const API = "management-api";
const COMPONENT = "connector";

const session = await startPage();
if (session && componentSetUp(session, COMPONENT)) {
  const page = {
    session,
    mayWrite: allows(session, API, "write"),
    status: document.getElementById("result"),
  };
  setUpCatalogForm(page);
  await Promise.all([showNegotiations(page), showTransfers(page), showProvidedTransfers(page), showHarvestJobs(page)]);
  document.getElementById("refresh").addEventListener("click", () => {
    showNegotiations(page);
    showTransfers(page);
    showProvidedTransfers(page);
    showHarvestJobs(page);
  });
}

/** A value that may be one item or a list, as a list (JSON-LD compacts a list of one). */
function asList(value) {
  if (value === undefined || value === null) {
    return [];
  }
  return Array.isArray(value) ? value : [value];
}

/** POST /v1/catalog/request: the provider's catalog (needs only read). */
function setUpCatalogForm(page) {
  const form = document.getElementById("catalog-form");
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const values = new FormData(form);
    const provider = {
      counterPartyAddress: values.get("counterPartyAddress").trim(),
      counterPartyId: values.get("counterPartyId").trim(),
    };
    const place = document.getElementById("catalog");
    replace(place, element("p", {}, "Asking the provider…"));
    // The connector requires protocol (or profile), though the OpenAPI
    // file does not mark it required (management/catalog/request.rs).
    const request = {
      counterPartyAddress: provider.counterPartyAddress,
      counterPartyId: provider.counterPartyId,
      protocol: "dataspace-protocol-http:2025-1",
    };
    const answer = await call(COMPONENT, "POST", "/v1/catalog/request", request);
    if (!answer.ok) {
      replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
      return;
    }
    showCatalog(page, provider, answer.data);
  });
}

/** Each dataset of a catalog with its offers, and a button to negotiate each offer. */
function showCatalog(page, provider, catalog) {
  const place = document.getElementById("catalog");
  const datasets = asList(catalog.dataset);
  if (datasets.length === 0) {
    replace(place, element("p", { class: "empty" }, "The provider offers you no datasets."));
    return;
  }
  const sections = datasets.map((dataset) => {
    const offers = asList(dataset.hasPolicy);
    const columns = [
      ["Offer", (offer) => element("code", {}, offer["@id"])],
      ["Rules", (offer) => element("details", {}, element("summary", {}, "Show"), json(offer))],
    ];
    if (page.mayWrite) {
      columns.push([
        "Action",
        (offer) => button("Negotiate", () => negotiate(page, provider, dataset["@id"], offer)),
      ]);
    }
    return element(
      "section",
      { class: "dataset" },
      element("h3", {}, text(dataset.title || dataset["dct:title"] || dataset["@id"])),
      element("p", {}, "Dataset ", element("code", {}, dataset["@id"])),
      table("Offers", columns, offers, "No offers."),
    );
  });
  replace(place, sections);
}

/** POST /v1/negotiations, then waits until FINALIZED or TERMINATED. */
async function negotiate(page, provider, datasetId, offer) {
  replace(page.status, element("p", {}, `Negotiating ${offer["@id"]}…`));
  const started = await call(COMPONENT, "POST", "/v1/negotiations", {
    counterPartyAddress: provider.counterPartyAddress,
    counterPartyId: provider.counterPartyId,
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
async function showNegotiations(page, after = "") {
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
