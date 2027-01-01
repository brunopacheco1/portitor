// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// The connector page as a data user: read a provider's catalog, start a
// negotiation from an offer, then a transfer from the agreement
// (docs/api/management-openapi.json). Scopes: management-api; the data
// address needs management-api:edrs:read. Each part of the page has its
// own file: catalog.js, negotiations.js, transfers.js and harvest.js.

import { allows } from "./session.js";
import { componentSetUp, startPage } from "./page.js";
import { setUpCatalogForm } from "./catalog.js";
import { showNegotiations } from "./negotiations.js";
import { showProvidedTransfers, showTransfers } from "./transfers.js";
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
