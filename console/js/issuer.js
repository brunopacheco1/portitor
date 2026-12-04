// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// The issuer page: participants and their claims, issued credentials,
// revocation (docs/api/issuer-management-openapi.json). Scopes:
// issuer-admin-api.

import { call, withQuery } from "./api.js";
import { allows } from "./session.js";
import { area, button, element, field, replace, report, table, text } from "./dom.js";
import { componentSetUp, startPage } from "./page.js";

const API = "issuer-admin-api";
const COMPONENT = "issuer";

const session = await startPage();
if (session && componentSetUp(session, COMPONENT)) {
  const mayWrite = allows(session, API, "write");
  const status = document.getElementById("result");
  setUpRegisterForm(mayWrite, status);
  setUpHolderFilter(mayWrite, status);
  await Promise.all([showParticipants(mayWrite, status), showCredentials(mayWrite, status, "")]);
}

/** Reads a JSON object typed by the person; null and a message when it is not one. */
function readClaims(textValue, status) {
  try {
    const claims = JSON.parse(textValue);
    if (claims !== null && typeof claims === "object" && !Array.isArray(claims)) {
      return claims;
    }
  } catch {
    // shown below
  }
  replace(status, element("p", { class: "refused", role: "alert" }, "The claims must be a JSON object."));
  return null;
}

/** GET /v1/participants; PUT and DELETE /v1/participants/{did}. */
async function showParticipants(mayWrite, status) {
  const place = document.getElementById("participants");
  const answer = await call(COMPONENT, "GET", "/v1/participants");
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const columns = [
    ["DID", (participant) => element("code", {}, participant.did)],
    ["Claims", (participant) => element("code", {}, text(participant.claims))],
    ["Registered", (participant) => participant.registered],
  ];
  if (mayWrite) {
    columns.push([
      "Action",
      (participant) => [
        button("Replace claims", async () => {
          const typed = window.prompt(`New claims for ${participant.did} (a JSON object):`, JSON.stringify(participant.claims));
          if (typed === null) {
            return;
          }
          const claims = readClaims(typed, status);
          if (claims === null) {
            return;
          }
          const result = await call(COMPONENT, "PUT", `/v1/participants/${encodeURIComponent(participant.did)}`, { claims });
          report(status, result, `Claims of ${participant.did} replaced.`);
          await showParticipants(mayWrite, status);
        }),
        " ",
        button("Remove", async () => {
          if (!window.confirm(`Remove ${participant.did} from the registered participants?`)) {
            return;
          }
          const result = await call(COMPONENT, "DELETE", `/v1/participants/${encodeURIComponent(participant.did)}`);
          report(status, result, `${participant.did} removed.`);
          await showParticipants(mayWrite, status);
        }),
      ],
    ]);
  }
  replace(place, table("Registered participants", columns, answer.data, "No participants."));
}

/** POST /v1/participants. */
function setUpRegisterForm(mayWrite, status) {
  const place = document.getElementById("register");
  if (!mayWrite) {
    replace(place, element("p", { class: "empty" }, `Registering a participant needs ${API}:write.`));
    return;
  }
  const form = element(
    "form",
    {},
    field("DID", "did", { required: true, placeholder: "did:web:participant.example" }),
    area("Claims (a JSON object)", "claims", { placeholder: '{"role": "data-user"}' }),
    element("p", {}, element("button", { type: "submit" }, "Register")),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const values = new FormData(form);
    const body = { did: values.get("did").trim() };
    const typed = values.get("claims").trim();
    if (typed !== "") {
      const claims = readClaims(typed, status);
      if (claims === null) {
        return;
      }
      body.claims = claims;
    }
    const result = await call(COMPONENT, "POST", "/v1/participants", body);
    report(status, result, `${body.did} registered.`);
    await showParticipants(mayWrite, status);
  });
  replace(place, form);
}

/** The holder filter of the credentials list. */
function setUpHolderFilter(mayWrite, status) {
  const form = document.getElementById("holder-filter");
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const holder = new FormData(form).get("holder").trim();
    await showCredentials(mayWrite, status, holder);
  });
}

/** GET /v1/credentials[?holder=]; POST /v1/credentials/{id}/revoke. */
async function showCredentials(mayWrite, status, holder) {
  const place = document.getElementById("credentials");
  const answer = await call(COMPONENT, "GET", withQuery("/v1/credentials", { holder }));
  if (!answer.ok) {
    replace(place, element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  const columns = [
    ["Holder", (credential) => element("code", {}, credential.holder)],
    ["Type", (credential) => credential.credentialType],
    ["Definition", (credential) => credential.definitionId],
    ["Issued", (credential) => credential.issued],
    ["Expires", (credential) => credential.expires],
    ["Delivery", (credential) => credential.delivery],
    ["Revoked", (credential) => text(credential.revoked)],
    ["Id", (credential) => element("code", {}, credential.id)],
  ];
  if (mayWrite) {
    columns.push([
      "Action",
      (credential) =>
        credential.revoked
          ? "–"
          : button("Revoke", async () => {
              if (!window.confirm(`Revoke credential ${credential.id}? It cannot be undone.`)) {
                return;
              }
              const result = await call(COMPONENT, "POST", `/v1/credentials/${encodeURIComponent(credential.id)}/revoke`);
              report(status, result, `Credential ${credential.id} revoked.`);
              await showCredentials(mayWrite, status, holder);
            }),
    ]);
  }
  replace(place, table("Issued credentials", columns, answer.data, "No credentials."));
}
