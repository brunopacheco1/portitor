// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// Calls to the management APIs, through nginx (ADR 0035).
//
// The page never holds a token. It calls /api/<component>/v1/...; the
// session cookie goes along, oauth2-proxy turns it into the person's
// access token, and nginx sends that to the component as
// "Authorization: Bearer". Every call carries the header
// "X-Portitor-Console: 1": nginx refuses a call without it, so another
// site cannot make the browser call the API (RFC 10017, 6.1.3.3).
//
// An id in a path is written with encodeURIComponent: a "/" in it (a
// credential id that is a URL) becomes "%2F", and nginx passes the path
// on as it came, so the API reads the id whole.

/**
 * Calls `method path` on `component` ("connector", "identity" or "issuer").
 * Resolves to {ok, status, data, problem}; never throws for an HTTP error.
 * `problem` is the text to show for a refused call: the `detail` of the
 * problem answer (application/problem+json) when there is one.
 */
export async function call(component, method, path, body) {
  if (hasDotSegment(path)) {
    const problem = 'Not sent: an id that is "." or ".." cannot be part of an address.';
    return { ok: false, status: 0, data: null, problem };
  }
  const headers = { "X-Portitor-Console": "1", Accept: "application/json" };
  const request = { method, headers, credentials: "same-origin" };
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    request.body = JSON.stringify(body);
  }
  let answer;
  try {
    answer = await fetch(`/api/${component}${path}`, request);
  } catch (error) {
    return { ok: false, status: 0, data: null, problem: `no answer: ${error.message}` };
  }
  const data = await readBody(answer);
  if (answer.ok) {
    return { ok: true, status: answer.status, data, problem: null };
  }
  return { ok: false, status: answer.status, data, problem: describeRefusal(answer.status, data) };
}

/**
 * Whether the path part of `path` has a segment "." or "..". Ids go into a
 * path through encodeURIComponent, which keeps "/" out of a segment ("%2F")
 * but leaves "." and ".." as they are; the browser and nginx would read
 * those as "this folder" and "the folder above". nginx refuses them too.
 */
function hasDotSegment(path) {
  const pathPart = path.split("?")[0];
  for (const segment of pathPart.split("/")) {
    const decoded = segment.toLowerCase().replaceAll("%2e", ".");
    if (decoded === "." || decoded === "..") {
      return true;
    }
  }
  return false;
}

/** The JSON body, or null for an empty or non-JSON body. */
async function readBody(answer) {
  const text = await answer.text();
  if (text === "") {
    return null;
  }
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

/** A sentence for a refused call. */
function describeRefusal(status, data) {
  const detail = data && typeof data.detail === "string" ? data.detail : null;
  switch (status) {
    case 401:
      return "Your session has ended, or the API did not accept your token: sign in again.";
    case 403:
      // ADR 0034, decision 7: the detail names the scope the call needs
      return `Not allowed (HTTP 403): ${detail || "your scopes do not allow this call"}.`;
    case 404:
      return detail ? `Not found (HTTP 404): ${detail}.` : "Not found (HTTP 404): this component is not set up in the console, or the record does not exist.";
    default:
      return `Refused (HTTP ${status})${detail ? `: ${detail}` : ""}.`;
  }
}

/** `path` with the query parameters that are set. */
export function withQuery(path, parameters) {
  const query = new URLSearchParams();
  for (const [name, value] of Object.entries(parameters)) {
    if (value !== null && value !== undefined && value !== "") {
      query.set(name, String(value));
    }
  }
  const text = query.toString();
  return text === "" ? path : `${path}?${text}`;
}

/** Waits `milliseconds`. */
export function pause(milliseconds) {
  return new Promise((resolve) => {
    setTimeout(resolve, milliseconds);
  });
}

/**
 * Reads `path` every second until its `state` is one of `states`, at most
 * `seconds` times. Resolves to the last answer.
 */
export async function untilState(component, path, states, seconds = 30) {
  let answer = await call(component, "GET", path);
  for (let tries = 0; tries < seconds; tries += 1) {
    if (!answer.ok || states.includes(answer.data.state)) {
      return answer;
    }
    await pause(1000);
    answer = await call(component, "GET", path);
  }
  return answer;
}
