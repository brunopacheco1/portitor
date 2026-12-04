// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// Who is signed in, and what their scopes allow (ADR 0035, decision 6).
//
// nginx answers GET /console/session with
//   {"claims": "<middle part of the access token>", "title": "<whose console>",
//    "components": {...}}
// The middle part of a JWT is its claims, base64url-encoded. Without
// the signature it is not a token, so the page may read it. When the
// access token is not a JWT, "claims" is empty: the page then does not
// know the scopes, shows every button, and lets the API decide.

/** Reads the session. Returns null when the person is not signed in. */
export async function loadSession() {
  const answer = await fetch("/console/session", {
    headers: { "X-Portitor-Console": "1", Accept: "application/json" },
    credentials: "same-origin",
  });
  if (answer.status === 401) {
    return null;
  }
  if (!answer.ok) {
    throw new Error(`the session could not be read (HTTP ${answer.status})`);
  }
  const body = await answer.json();
  const claims = decodeClaims(body.claims);
  return {
    claims,
    // whose console this is (PORTITOR_CONSOLE_TITLE)
    title: typeof body.title === "string" && body.title !== "" ? body.title : "Portitor console",
    components: body.components || {},
    // null: the scopes are not known
    scopes: claims ? parseScopes(claims.scope) : null,
  };
}

/** The claims of a base64url-encoded JSON object, or null. */
function decodeClaims(encoded) {
  if (typeof encoded !== "string" || encoded === "") {
    return null;
  }
  try {
    // base64url (RFC 4648, section 5) to base64, then the padding back
    let base64 = encoded.replaceAll("-", "+").replaceAll("_", "/");
    while (base64.length % 4 !== 0) {
      base64 += "=";
    }
    const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
    const claims = JSON.parse(new TextDecoder().decode(bytes));
    if (claims === null || typeof claims !== "object") {
      return null;
    }
    return claims;
  } catch {
    return null;
  }
}

// Scopes in Eclipse EDC's grammar, as the APIs read them
// (crates/portitor-oauth2/src/scope.rs): <api>[:<resource>]:read|write|admin.
// "write" and "admin" both allow writing; writing includes reading.
const LEVELS = { read: 1, write: 2, admin: 2 };

/** The scope claim (values separated by spaces) as a list of {api, resource, level}. */
export function parseScopes(claim) {
  const scopes = [];
  if (typeof claim !== "string") {
    return scopes;
  }
  for (const value of claim.split(" ")) {
    const parts = value.split(":");
    let api;
    let resource = null;
    let level;
    if (parts.length === 2) {
      [api, level] = parts;
    } else if (parts.length === 3) {
      [api, resource, level] = parts;
    } else {
      continue;
    }
    if (!api || resource === "" || !(level in LEVELS)) {
      continue;
    }
    scopes.push({ api, resource, level: LEVELS[level] });
  }
  return scopes;
}

/**
 * Whether the person may call `api` at `level` ("read" or "write").
 * True when the scopes are not known: the button shows, the API decides.
 */
export function allows(session, api, level) {
  if (session.scopes === null) {
    return true;
  }
  const needed = LEVELS[level];
  return session.scopes.some(
    (scope) => scope.api === api && scope.resource === null && scope.level >= needed,
  );
}

/** Whether the person may read the data address of a transfer (management-api:edrs:read). */
export function mayReadDataAddress(session) {
  if (session.scopes === null) {
    return true;
  }
  return session.scopes.some(
    (scope) =>
      scope.api === "management-api" && scope.resource === "edrs" && scope.level >= LEVELS.read,
  );
}

/** Where to go to sign in again, back to this page afterwards. */
export function signInUrl() {
  const back = window.location.pathname + window.location.search;
  return `/oauth2/start?rd=${encodeURIComponent(back)}`;
}
