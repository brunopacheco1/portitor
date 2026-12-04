// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// What every page shares: the session, the header with whose console
// this is and the person's name, and the note when a component is not
// set up.

import { loadSession, signInUrl } from "./session.js";
import { element, replace } from "./dom.js";

/**
 * Reads the session and fills the header. Resolves to the session, or
 * to null after sending the person to sign in.
 */
export async function startPage() {
  let session;
  try {
    session = await loadSession();
  } catch (error) {
    showProblem(error.message);
    return null;
  }
  if (session === null) {
    window.location.assign(signInUrl());
    return null;
  }
  showTitle(session.title);
  const who = document.getElementById("who");
  if (who) {
    replace(who, describePerson(session), " ", element("a", { href: "/oauth2/sign_out" }, "Sign out"));
  }
  return session;
}

/**
 * Whose console this is, in the header, the window's title and, on the
 * home page, the heading.
 */
function showTitle(title) {
  const brand = document.querySelector(".brand a");
  if (brand) {
    brand.textContent = title;
  }
  const heading = document.querySelector("h1[data-title]");
  if (heading) {
    heading.textContent = title;
  }
  const page = document.body.dataset.page;
  document.title = page ? `${page} · ${title}` : title;
}

/**
 * "Signed in as <name> at <identity provider>", with the scopes when
 * they are known. The identity provider is the token's issuer (`iss`):
 * the organisation's own, which its components trust.
 */
function describePerson(session) {
  const claims = session.claims;
  if (claims === null) {
    return element("span", {}, "Signed in. Your scopes are not known here: the APIs decide what you may do.");
  }
  const name = claims.preferred_username || claims.email || claims.sub || "unknown";
  const scopes = typeof claims.scope === "string" ? claims.scope : "";
  const at = typeof claims.iss === "string" && claims.iss !== "" ? ` at ${claims.iss}` : "";
  return element(
    "span",
    {},
    `Signed in as ${name}${at}. `,
    element("span", { class: "scopes" }, `Scopes: ${scopes || "none"}.`),
  );
}

/** Shows a problem that stops the page. */
export function showProblem(message) {
  const main = document.querySelector("main");
  if (main) {
    replace(main, element("p", { class: "refused", role: "alert" }, message));
  }
}

/**
 * True when `component` is set up in this console (its address is set
 * in the image's settings). Otherwise the page says so.
 */
export function componentSetUp(session, component) {
  if (session.components[component]) {
    return true;
  }
  showProblem(
    `This console has no ${component} set up (PORTITOR_CONSOLE_${component.toUpperCase()}_URL is not set).`,
  );
  return false;
}
