// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// The home page: which components this console reaches, and what the
// person's scopes allow on each.

import { allows } from "./session.js";
import { element, replace } from "./dom.js";
import { startPage } from "./page.js";

// component, page, API name in the scopes (ADR 0034, decision 5)
const COMPONENTS = [
  ["connector", "/connector.html", "management-api"],
  ["identity", "/identity.html", "identity-api"],
  ["issuer", "/issuer.html", "issuer-admin-api"],
];

const session = await startPage();
if (session) {
  const items = COMPONENTS.map(([component, href, api]) => {
    if (!session.components[component]) {
      return element("li", {}, `${component}: not set up in this console.`);
    }
    let access = "no access";
    if (allows(session, api, "write")) {
      access = "read and act";
    } else if (allows(session, api, "read")) {
      access = "read only";
    }
    if (session.scopes === null) {
      access = "the API decides";
    }
    return element("li", {}, element("a", { href }, component), `: ${access} (${api}).`);
  });
  replace(document.getElementById("components"), items);
}
