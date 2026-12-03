// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// The identity page: credentials, credential requests and offers
// (docs/api/identity-management-openapi.json). Scopes: identity-api.

import { call } from "./api.js";
import { allows } from "./session.js";
import { button, element, field, list, replace, report, table, text } from "./dom.js";
import { componentSetUp, startPage } from "./page.js";

const API = "identity-api";
const COMPONENT = "identity";

const session = await startPage();
if (session && componentSetUp(session, COMPONENT)) {
  const mayWrite = allows(session, API, "write");
  const status = document.getElementById("result");
  setUpRequestForm(mayWrite, status);
  await Promise.all([showCredentials(mayWrite, status), showRequests(), showOffers(mayWrite, status)]);
  document.getElementById("refresh").addEventListener("click", () => {
    showCredentials(mayWrite, status);
    showRequests();
    showOffers(mayWrite, status);
  });
}

/** GET /v1/credentials: the credentials held, with their status. */
async function showCredentials(mayWrite, status) {
  const place = document.getElementById("credentials");
  const answer = await call(COMPONENT, "GET", "/v1/credentials");
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const columns = [
    ["Types", (credential) => text(credential.types)],
    ["Issuer", (credential) => credential.issuer],
    ["Profile", (credential) => credential.profile],
    ["Expires", (credential) => text(credential.expiry)],
    ["Status", (credential) => text(credential.status)],
    ["Checked", (credential) => text(credential.statusCheckedAt)],
    ["Id", (credential) => element("code", {}, credential.id)],
  ];
  if (mayWrite) {
    columns.push([
      "Action",
      (credential) =>
        button("Delete", async () => {
          if (!window.confirm(`Delete credential ${credential.id}? It cannot be undone.`)) {
            return;
          }
          const result = await call(COMPONENT, "DELETE", `/v1/credentials/${encodeURIComponent(credential.id)}`);
          report(status, result, `Credential ${credential.id} deleted.`);
          await showCredentials(mayWrite, status);
        }),
    ]);
  }
  replace(place, table("Credentials held", columns, answer.data, "No credentials."));
}

/** GET /v1/credential-requests, and one request's issuer status on demand. */
async function showRequests() {
  const place = document.getElementById("requests");
  const answer = await call(COMPONENT, "GET", "/v1/credential-requests");
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const detail = element("div", { role: "status" });
  const columns = [
    ["Holder pid", (request) => element("code", {}, request.holderPid)],
    ["Issuer", (request) => request.issuerDid],
    ["Credentials", (request) => text(request.credentialIds)],
    ["Status", (request) => request.status],
    ["Created", (request) => text(request.created)],
    ["Send error", (request) => text(request.sendError)],
    [
      "Issuer's view",
      (request) =>
        button("Ask", async () => {
          const one = await call(COMPONENT, "GET", `/v1/credential-requests/${encodeURIComponent(request.holderPid)}`);
          if (!one.ok) {
            replace(detail, element("p", { class: "refused", role: "alert" }, one.problem));
            return;
          }
          const issuer = one.data.issuerStatus;
          replace(
            detail,
            element(
              "p",
              {},
              `Request ${one.data.holderPid}: ${one.data.status}; issuer says `,
              issuer ? `${issuer.status} (${issuer.issuerPid})` : text(one.data.issuerStatusError),
              ".",
            ),
          );
        }),
    ],
  ];
  replace(place, table("Credential requests", columns, answer.data, "No credential requests."), detail);
}

/** GET /v1/offers, and POST /v1/offers/request to ask for an offered credential. */
async function showOffers(mayWrite, status) {
  const place = document.getElementById("offers");
  const answer = await call(COMPONENT, "GET", "/v1/offers");
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const columns = [
    ["Issuer", (offer) => offer.issuer],
    ["Credential", (offer) => element("code", {}, offer.id)],
    ["Type", (offer) => text(offer.credentialType)],
    ["Reason", (offer) => text(offer.offerReason)],
    ["Received", (offer) => offer.received],
  ];
  if (mayWrite) {
    columns.push([
      "Action",
      (offer) =>
        button("Ask for it", async () => {
          const result = await call(COMPONENT, "POST", "/v1/offers/request", {
            issuerDid: offer.issuer,
            credentialIds: [offer.id],
          });
          report(status, result, `Asked ${offer.issuer} for ${offer.id}.`);
          await showRequests();
        }),
    ]);
  }
  replace(place, table("Offers received", columns, answer.data, "No offers."));
}

/** POST /v1/credential-requests: ask an issuer for credentials. */
function setUpRequestForm(mayWrite, status) {
  const place = document.getElementById("ask");
  if (!mayWrite) {
    replace(place, element("p", { class: "empty" }, `Asking for a credential needs ${API}:write.`));
    return;
  }
  const form = element(
    "form",
    {},
    field("Issuer DID", "issuerDid", { required: true, placeholder: "did:web:issuer.example" }),
    field("Credential ids (from the issuer's metadata, separated by commas)", "credentialIds", {
      placeholder: "membership-vc11",
    }),
    element("p", {}, element("button", { type: "submit" }, "Ask")),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const values = new FormData(form);
    const body = { issuerDid: values.get("issuerDid").trim() };
    const ids = list(values.get("credentialIds"));
    if (ids.length > 0) {
      body.credentialIds = ids;
    }
    const result = await call(COMPONENT, "POST", "/v1/credential-requests", body);
    report(status, result, result.ok ? `Request ${result.data.holderPid} sent.` : "");
    await showRequests();
  });
  replace(place, form);
}
