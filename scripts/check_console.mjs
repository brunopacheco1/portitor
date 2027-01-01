// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// Check that the operator console (console/) uses only what the
// management APIs offer (docs/api/*-management-openapi.json), TD-85.
//
// It runs the console's real pages, unchanged, with two stand-ins:
//
// - a small page (the "fake DOM" below) instead of a browser, which
//   submits every form and presses every button;
// - a small API instead of the components, which answers with samples
//   made from the OpenAPI files.
//
// Each page runs several times: in every state of a negotiation or
// transfer, with and without the optional fields, with empty lists, for
// a person who may only read, and with an API that refuses every call.
//
// It fails when a page
//
// - calls a route, or sends a query parameter, that the file does not have;
// - sends a body the file does not allow (an unknown field, a required
//   field left out, a wrong type);
// - reads a field of an answer that the file does not have;
// - looks for an element id the HTML page does not have;
// - asks for another catalog, or negotiates with another provider or at
//   another address, than the sample catalog says (ADR 0042);
// - does not show with whom and where a negotiation goes, or the warning
//   for another host (R-53);
// - throws an error;
// - has a call that this check never made (so the check cannot fall
//   behind the pages without anyone seeing it).
//
// What it cannot see:
//
// - the members of an object the files leave open (a DSP catalog, offer,
//   agreement or data address, the claims of a participant): their names
//   are only those of the samples below;
// - any other text the pages show;
// - code that runs only for a value the samples do not have;
// - a field that became a plain text or number while the page still
//   reads a member of it;
// - a wrong id in a path, or a value outside the file's limits
//   (`enum`, `maximum`);
// - whether a component really answers as its file says (the
//   components' own tests check that).
//
// The fake DOM knows only what the pages use today. A page that uses
// something new of the DOM fails here with a TypeError: add it to
// FakeNode or fakeDocument.
//
// Run from the repository root, with Node.js 22 and no packages:
//   node scripts/check_console.mjs

import { cpSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

/** The pages: the HTML file, and the component's OpenAPI file (none for the home page). */
const PAGES = [
  { html: "index.html", component: null, file: null },
  { html: "connector.html", component: "connector", file: "management-openapi.json" },
  { html: "identity.html", component: "identity", file: "identity-management-openapi.json" },
  { html: "issuer.html", component: "issuer", file: "issuer-management-openapi.json" },
];

// Every state of a negotiation and of a transfer (DSP 2025-1): the
// pages show other buttons and texts for some of them.
const STATES = [
  "REQUESTED", "OFFERED", "ACCEPTED", "AGREED", "VERIFIED", "FINALIZED",
  "STARTED", "SUSPENDED", "COMPLETED", "TERMINATED",
];

/** The usual case; each scenario below changes some of it. */
const USUAL = { state: "STARTED", optional: true, emptyLists: false, readOnly: false, refusing: false };

/** What a page is run with, one after the other. */
const SCENARIOS = [
  ...STATES.map((state) => ({ ...USUAL, state })),
  ...STATES.map((state) => ({ ...USUAL, state, optional: false })),
  { ...USUAL, emptyLists: true },
  { ...USUAL, readOnly: true },
  { ...USUAL, refusing: true },
];

/** The access token's claims of a person who may only read (base64url, as nginx gives them). */
const READ_ONLY_CLAIMS = Buffer.from(
  JSON.stringify({ sub: "reader", scope: "management-api:read identity-api:read issuer-admin-api:read" }),
).toString("base64url");

// Members of objects the OpenAPI files leave open (`"type": "object"`
// with no properties). The names are DSP 2025-1's, not checked here.
const OFFER = { "@id": "urn:uuid:offer-1", "@type": "Offer" };

/** A dataset with one offer, whose distributions name these `accessService`s. */
function sampleDataset(id, ...accessServices) {
  return { "@id": id, hasPolicy: [OFFER], distribution: accessServices.map((accessService) => ({ accessService })) };
}

// A catalog with datasets and with the catalogs of other participants, as
// a registry lists them (ADR 0042). It has each form of `accessService`,
// and entries that leave out what the page needs.
const CATALOG = {
  service: [
    { "@id": "service-1", endpointURL: "https://provider.example/dsp" },
    { "@id": "service-without-address" },
  ],
  dataset: [
    sampleDataset("by-id", "service-1"),
    sampleDataset("by-reference", { "@id": "service-1" }),
    // as EDC 1.0.0 sends it: the service itself, its id not in `service`
    sampleDataset("whole-service", { "@id": "elsewhere", endpointURL: "https://other.example/dsp" }),
    sampleDataset("two-addresses", "service-1", "service-1", { endpointURL: "https://other.example/dsp" }),
    sampleDataset("unknown-service", "no-such-service", "service-without-address", {}, null),
    { "@id": "no-distribution", hasPolicy: OFFER },
    // on the host of the listed participant below, so without a warning there
    sampleDataset("same-host", { endpointURL: "https://member.example/other" }),
  ],
  catalog: [
    { participantId: "did:web:member.example", service: [{ "@id": "m", endpointURL: "https://member.example/dsp" }] },
    { service: [{ "@id": "n", endpointURL: "https://nameless.example/dsp" }] },
    { participantId: "did:web:no-service.example" },
    { participantId: "did:web:no-address.example", service: { "@id": "s" } },
  ],
};

// What the connector page must send for that catalog, and nothing else:
// the catalogs it asks for, as "address DID"...
const TYPED_PROVIDER = "typed counterPartyAddress typed counterPartyId";
const LISTED_ADDRESS = "https://member.example/dsp";
const LISTED_PROVIDER = `${LISTED_ADDRESS} did:web:member.example`;
const EXPECTED_CATALOGS = [TYPED_PROVIDER, LISTED_PROVIDER];
// ...and the negotiations, as "dataset address": at the address the
// dataset's distributions name, never at the one the catalog came from.
const EXPECTED_NEGOTIATIONS = [
  "by-id https://provider.example/dsp",
  "by-reference https://provider.example/dsp",
  "whole-service https://other.example/dsp",
  "two-addresses https://provider.example/dsp",
  "two-addresses https://other.example/dsp",
  "same-host https://member.example/other",
];
// The DIDs to negotiate with: the one typed, and the listed one once its
// catalog was read.
const EXPECTED_PROVIDERS = ["typed counterPartyId", "did:web:member.example"];
// What the page must show for the listed participant's catalog before a
// negotiation (R-53): with whom, where, and a warning for another host.
const OTHER_HOST = "This is another host than the one the catalog came from.";
const EXPECTED_TEXTS = [
  `Negotiation with did:web:member.example at https://provider.example/dsp ${OTHER_HOST}`,
  `Negotiation with did:web:member.example at https://other.example/dsp ${OTHER_HOST}`,
  "Negotiation with did:web:member.example at https://member.example/other",
  "You cannot negotiate this dataset here: none of its distributions names a data service with an address.",
];

const OPEN_OBJECTS = {
  "POST /v1/catalog/request": CATALOG,
  agreement: { "@id": "urn:uuid:agreement-1" },
  dataAddress: {
    endpoint: "https://provider.example/data/1",
    endpointProperties: [{ name: "authorization", value: "sample" }],
  },
};

/** What is wrong, each problem once. */
const problems = new Set();
/** The places in console/js/ that made a call, as "file.js:line". */
const callsMade = new Set();
/** What a page asked for during this check, for the last line. */
const routesUsed = new Set();
/** The catalogs asked for and the negotiations started (see EXPECTED_CATALOGS). */
const catalogsAsked = new Set();
const negotiationsSent = new Set();
const providersSent = new Set();
/** What the page showed about negotiating with the listed participant (see EXPECTED_TEXTS). */
const textsShown = new Set();

// --- the OpenAPI files -------------------------------------------------------

/** `schema` with a `$ref` followed. */
function resolved(api, schema) {
  if (schema.$ref === undefined) {
    return schema;
  }
  const name = schema.$ref.replace("#/components/schemas/", "");
  const found = api.components.schemas[name];
  if (found === undefined) {
    throw new Error(`the OpenAPI file has no schema ${schema.$ref}`);
  }
  return resolved(api, found);
}

/**
 * The object a schema describes, as {properties, required, open}: the
 * parts of an `allOf` put together, and the non-null choice of a
 * `oneOf`. Null when it describes no object. `open` is true when the
 * file lists no property, so any name is allowed.
 */
function objectOf(api, schema) {
  const own = resolved(api, schema);
  const properties = { ...own.properties };
  const required = new Set(own.required);
  let isObject = typesOf(own).includes("object");
  for (const part of own.allOf || []) {
    const inner = objectOf(api, part);
    if (inner !== null) {
      isObject = true;
      Object.assign(properties, inner.properties);
      inner.required.forEach((name) => required.add(name));
    }
  }
  const choice = notNullChoice(api, own);
  if (choice !== null) {
    return objectOf(api, choice);
  }
  if (!isObject) {
    return null;
  }
  return { properties, required, open: Object.keys(properties).length === 0 };
}

/** The `type` of a schema as a list ("string", or ["string", "null"]). */
function typesOf(schema) {
  return schema.type === undefined ? [] : [schema.type].flat();
}

/** Whether the file allows null for `schema`. */
function allowsNull(schema) {
  return typesOf(schema).includes("null") || (schema.oneOf || []).some((choice) => typesOf(choice).includes("null"));
}

/** For `oneOf: [something, null]`, the something; otherwise null. */
function notNullChoice(api, schema) {
  if (schema.oneOf === undefined || !schema.oneOf.some((choice) => typesOf(choice).includes("null"))) {
    return null;
  }
  return schema.oneOf.find((choice) => !typesOf(choice).includes("null"));
}

/** The operation for a call, as {route, operation}, or null. */
function findOperation(api, method, path) {
  const asked = path.split("/");
  for (const [route, operations] of Object.entries(api.paths)) {
    const parts = route.split("/");
    const matches =
      parts.length === asked.length &&
      parts.every((part, index) => (part.startsWith("{") ? asked[index] !== "" : part === asked[index]));
    if (matches && operations[method.toLowerCase()] !== undefined) {
      return { route, operation: operations[method.toLowerCase()] };
    }
  }
  return null;
}

// --- samples, and values that say when a field does not exist ----------------

/**
 * A value for `schema`. With `scenario.optional` false, fields that are
 * not required are left out, and a required one that may be null is null.
 */
function sample(api, schema, name, scenario) {
  const own = resolved(api, schema);
  const object = objectOf(api, own);
  if (OPEN_OBJECTS[name] !== undefined) {
    if (!object?.open) {
      throw new Error(`the file now describes "${name}": remove it from OPEN_OBJECTS in scripts/check_console.mjs`);
    }
    return OPEN_OBJECTS[name];
  }
  if (object !== null) {
    return sampleObject(api, object, scenario);
  }
  const [type] = typesOf(own);
  switch (type) {
    case "array":
      return scenario.emptyLists ? [] : [sample(api, own.items, `${name}[]`, scenario)];
    case "integer":
      return 1;
    case "boolean":
      return true;
    case "string":
      return name === "state" ? scenario.state : `sample ${name}`;
    default:
      throw new Error(`no sample for the type "${type}" of ${name}: add it to scripts/check_console.mjs`);
  }
}

/** A value for each field of `object` (see `objectOf`) that the scenario has. */
function sampleObject(api, object, scenario) {
  const value = {};
  for (const [field, schema] of Object.entries(object.properties)) {
    // the file says it in words: a FINALIZED negotiation has its agreement
    const always = field === "agreement" && scenario.state === "FINALIZED";
    if (scenario.optional || always) {
      value[field] = sample(api, schema, field, scenario);
    } else if (object.required.has(field)) {
      value[field] = allowsNull(resolved(api, schema)) ? null : sample(api, schema, field, scenario);
    }
  }
  return value;
}

/**
 * `value` wrapped so that reading a field its schema does not have is a
 * problem. A Proxy is JavaScript's way to run code when a field is read.
 */
function watched(api, schema, value, where) {
  if (value === null || typeof value !== "object") {
    return value;
  }
  const own = resolved(api, schema);
  if (Array.isArray(value)) {
    const items = value.map((item) => watched(api, own.items, item, `${where}[]`));
    return reportingUnknown(items, (name) => /^\d+$/.test(name) || [][name] !== undefined, `${where} (a list)`);
  }
  const object = objectOf(api, own);
  if (object === null || object.open) {
    return value;
  }
  const fields = {};
  for (const [name, field] of Object.entries(value)) {
    fields[name] = watched(api, object.properties[name], field, `${where}.${name}`);
  }
  return reportingUnknown(fields, (name) => object.properties[name] !== undefined, where);
}

/** `target`, where reading a name that `isKnown` refuses is a problem. */
function reportingUnknown(target, isKnown, where) {
  return new Proxy(target, {
    get(_, name) {
      // names JavaScript itself asks for are not the page's: symbols,
      // "then" (await looks for it) and "toJSON" (JSON.stringify does)
      const language = typeof name !== "string" || name === "then" || name === "toJSON";
      if (!language && !isKnown(name)) {
        problems.add(`${where} has no field "${name}" (read at ${consolePlace()})`);
      }
      return target[name];
    },
  });
}

/** Adds a problem for each way `value` breaks `schema` (a request body). */
function checkBody(api, schema, value, where) {
  const own = resolved(api, schema);
  if (value === null && allowsNull(own)) {
    return;
  }
  const object = objectOf(api, own);
  if (object === null) {
    checkPlainValue(api, own, value, where);
  } else if (value === null || typeof value !== "object" || Array.isArray(value)) {
    problems.add(`${where} must be an object`);
  } else {
    checkFields(api, object, value, where);
    checkOneRequired(own, value, where);
  }
}

/** The part of `checkBody` for a list, a text, a number or a boolean. */
function checkPlainValue(api, schema, value, where) {
  const [type] = typesOf(schema);
  if (type === "array" && Array.isArray(value)) {
    value.forEach((item) => checkBody(api, schema.items, item, `${where}[]`));
    return;
  }
  const found = Array.isArray(value) ? "array" : typeof value;
  if (found !== (type === "integer" ? "number" : type)) {
    problems.add(`${where} must be of type ${type}, the console sends ${found}`);
  }
}

/** The part of `checkBody` for the fields of an object (see `objectOf`). */
function checkFields(api, object, value, where) {
  for (const name of object.required) {
    if (value[name] === undefined) {
      problems.add(`${where} needs the field "${name}", the console does not send it`);
    }
  }
  if (object.open) {
    return;
  }
  for (const [name, field] of Object.entries(value)) {
    if (object.properties[name] === undefined) {
      problems.add(`${where} has no field "${name}", the console sends it`);
    } else {
      checkBody(api, object.properties[name], field, `${where}.${name}`);
    }
  }
}

/** `allOf: [..., {oneOf: [{required: [a]}, {required: [b]}]}]`: exactly one of a and b. */
function checkOneRequired(schema, value, where) {
  for (const part of schema.allOf || []) {
    if (part.oneOf === undefined) {
      continue;
    }
    const met = part.oneOf.filter((choice) => (choice.required || []).every((name) => value[name] !== undefined));
    if (met.length !== 1) {
      const choices = part.oneOf.map((choice) => (choice.required || []).join(" and ")).join(", ");
      problems.add(`${where} needs exactly one of: ${choices}`);
    }
  }
}

// --- the API the pages talk to -----------------------------------------------

/** The first place in a page's script on the call stack, as "file.js:line". */
function consolePlace() {
  for (const line of new Error("where").stack.split("\n")) {
    const found = /\/js\/([\w/-]+\.js)(?:\?\w+)?:(\d+)/.exec(line);
    if (found !== null && found[1] !== "api.js" && found[1] !== "dom.js") {
      return `${found[1]}:${found[2]}`;
    }
  }
  return "console/js";
}

/** Answers `fetch` for one page; `answers` keeps the watched answers by their text. */
function fakeFetch(page, api, scenario, answers) {
  return async (address, request) => {
    if (address === "/console/session") {
      const components = { connector: true, identity: true, issuer: true };
      const claims = scenario.readOnly ? READ_ONLY_CLAIMS : "";
      return new Response(JSON.stringify({ claims, title: "Check", components }));
    }
    try {
      return answerCall(page, api, scenario, answers, address, request);
    } catch (error) {
      // the page takes an error here for a network problem and goes on,
      // so it must be kept: the check itself could not do its work
      problems.add(`this check failed at ${request.method} ${address}: ${error.message}`);
      throw error;
    }
  };
}

/** Checks one call to a management API, and answers it. */
function answerCall(page, api, scenario, answers, address, request) {
  callsMade.add(consolePlace());
  const url = new URL(address, "https://console.example");
  const prefix = `/api/${page.component}`;
  const found = url.pathname.startsWith(`${prefix}/`)
    ? findOperation(api, request.method, url.pathname.slice(prefix.length))
    : null;
  if (found === null) {
    const called = `${request.method} ${url.pathname}`;
    problems.add(`${called} is not in docs/api/${page.file} (called at ${consolePlace()})`);
    return new Response("", { status: 404 });
  }
  const name = `${request.method} ${found.route}`;
  routesUsed.add(`${page.component} ${name}`);
  checkQuery(found.operation, url, name);
  checkRequestBody(api, found.operation, request, name);
  noteProvider(name, request, scenario);
  if (scenario.refusing) {
    return new Response(JSON.stringify({ title: "Forbidden", status: 403, detail: "sample refusal" }), { status: 403 });
  }
  return answer(api, found.operation, name, scenario, answers);
}

/** Keeps whose catalog the page asks for, and with whom and where it negotiates. */
function noteProvider(name, request, scenario) {
  if (name === "POST /v1/catalog/request") {
    const body = JSON.parse(request.body);
    catalogsAsked.add(`${body.counterPartyAddress} ${body.counterPartyId}`);
  } else if (name === "POST /v1/negotiations") {
    if (scenario.readOnly) {
      problems.add("the connector page lets a person who may only read start a negotiation");
    }
    const body = JSON.parse(request.body);
    negotiationsSent.add(`${body.datasetId} ${body.counterPartyAddress}`);
    providersSent.add(body.counterPartyId);
  }
}

/** Keeps what the page shows about negotiating, once it shows the listed participant's catalog. */
function noteTexts(document) {
  const shown = document.byId.get("catalog")?.all() ?? [];
  const texts = shown.filter((node) => node.tag === "p").map((node) => node.text());
  if (!texts.includes(`Asked at ${LISTED_ADDRESS}`)) {
    return;
  }
  for (const one of texts) {
    if (one.startsWith("Negotiation with") || one.startsWith("You cannot negotiate")) {
      textsShown.add(one);
    }
  }
}

/** The connector page did (`what`) each of `expected`, and nothing else. */
function checkExactly(what, found, expected) {
  for (const one of expected) {
    if (!found.has(one)) {
      problems.add(`the connector page never ${what} "${one}"`);
    }
  }
  for (const one of found) {
    if (!expected.includes(one)) {
      problems.add(`the connector page ${what} "${one}", which does not fit the sample catalog`);
    }
  }
}

/** The query parameters the console sends are the operation's, and none it requires is missing. */
function checkQuery(operation, url, name) {
  const known = (operation.parameters || []).filter((one) => one.in === "query");
  for (const parameter of url.searchParams.keys()) {
    if (!known.some((one) => one.name === parameter)) {
      problems.add(`${name} has no query parameter "${parameter}", the console sends it`);
    }
  }
  for (const parameter of known) {
    if (parameter.required && !url.searchParams.has(parameter.name)) {
      problems.add(`${name} needs the query parameter "${parameter.name}", the console does not send it`);
    }
  }
}

function checkRequestBody(api, operation, request, name) {
  const wanted = operation.requestBody;
  if (wanted === undefined) {
    if (request.body !== undefined) {
      problems.add(`${name} takes no body, the console sends one`);
    }
    return;
  }
  if (request.body === undefined) {
    problems.add(`${name} needs a body, the console sends none`);
    return;
  }
  checkBody(api, wanted.content["application/json"].schema, JSON.parse(request.body), `${name}: the body`);
}

/** The operation's first success answer, with a sample as its body. */
function answer(api, operation, name, scenario, answers) {
  const status = Object.keys(operation.responses).find((code) => code.startsWith("2"));
  const content = operation.responses[status].content;
  if (content === undefined) {
    return new Response(null, { status: Number(status) });
  }
  const schema = content["application/json"].schema;
  const value = watched(api, schema, sample(api, schema, name, scenario), `the answer of ${name}`);
  // JSON text would lose the watching: the page gets a number of its
  // own instead, and JSON.parse (see below) gives the value back.
  const text = `"answer ${answers.size}"`;
  answers.set(text, value);
  return new Response(text, { status: Number(status) });
}

// --- the fake DOM: only what console/js/ uses --------------------------------

/** An element or a text of the page. */
class FakeNode {
  attributes = {};
  children = [];
  listeners = [];
  disabled = false;
  dataset = {};

  constructor(tag, content = "") {
    this.tag = tag;
    this.content = content;
  }

  setAttribute(name, value) {
    this.attributes[name] = value;
  }

  addEventListener(event, listener) {
    this.listeners.push({ event, listener });
  }

  appendChild(child) {
    this.children.push(child);
  }

  replaceChildren() {
    this.children = [];
  }

  /** The text of this node and of everything below it. */
  text() {
    return this.content + this.children.map((child) => child.text()).join("");
  }

  /** This node and everything below it. */
  all() {
    return [this, ...this.children.flatMap((child) => child.all())];
  }
}

/** The page `html` of the file `name`: its elements with an id, and its forms' inputs. */
function fakeDocument(name, html) {
  const byId = new Map();
  for (const [, tag, id] of html.matchAll(/<(\w+)\b[^>]*\bid="([^"]+)"/g)) {
    const node = new FakeNode(tag);
    node.setAttribute("id", id);
    byId.set(id, node);
  }
  for (const [, id, inside] of html.matchAll(/<form\b[^>]*\bid="([^"]+)"[^>]*>(.*?)<\/form>/gs)) {
    for (const [, tag, inputName] of inside.matchAll(/<(input|select|textarea)\b[^>]*\bname="([^"]+)"/g)) {
      const input = new FakeNode(tag);
      input.setAttribute("name", inputName);
      byId.get(id).appendChild(input);
    }
  }
  return {
    body: { dataset: { page: name } },
    byId,
    getElementById(id) {
      const nodes = [...byId.values()].flatMap((node) => node.all());
      const found = nodes.find((node) => node.attributes.id === id);
      if (found !== undefined) {
        return found;
      }
      problems.add(`console/${name} has no element with the id "${id}" (${consolePlace()})`);
      byId.set(id, new FakeNode("div"));
      return byId.get(id);
    },
    querySelector: () => null,
    createElement: (tag) => new FakeNode(tag),
    createTextNode: (content) => new FakeNode("#text", content),
  };
}

/** What a person types: a JSON object for claims, a short text otherwise. */
class FakeFormData {
  constructor(form) {
    this.names = form.all().map((node) => node.attributes.name);
  }

  get(name) {
    if (!this.names.includes(name)) {
      problems.add(`a form has no input "${name}" (${consolePlace()})`);
    }
    return name === "claims" ? '{"role": "data-user"}' : `typed ${name}`;
  }
}

/** Submits each form and presses each button of the page, once. */
async function useEverything(document) {
  const nodes = [...document.byId.values()].flatMap((node) => node.all());
  // the lists are read before the first press: a press redraws the page
  const presses = [];
  for (const node of nodes) {
    for (const { event, listener } of node.listeners) {
      presses.push(() => listener({ type: event, preventDefault() {} }));
    }
  }
  for (const press of presses) {
    await press();
    await settled();
    noteTexts(document);
  }
}

/**
 * Waits until the calls a listener started without waiting for them are
 * over. Nothing here waits for a network, so a call ends within a few
 * turns of Node's event loop; 50 leaves room for several in a row.
 */
async function settled() {
  for (let turn = 0; turn < 50; turn += 1) {
    await new Promise((resolve) => {
      setImmediate(resolve);
    });
  }
}

// --- the run -----------------------------------------------------------------

const parseJson = JSON.parse;

/** Loads one page in one scenario and uses everything on it. */
async function runPage(scripts, page, scenario, number) {
  const api = page.file === null ? null : JSON.parse(readFileSync(join("docs", "api", page.file), "utf-8"));
  const html = readFileSync(join("console", page.html), "utf-8");
  const document = fakeDocument(page.html, html);
  const answers = new Map();
  let running = true;
  globalThis.document = document;
  globalThis.Node = FakeNode;
  globalThis.FormData = FakeFormData;
  globalThis.window = { confirm: () => true, prompt: () => '{"role": "data-user"}', location: {} };
  globalThis.fetch = fakeFetch(page, api, scenario, answers);
  // api.js waits a second between two reads of a state: here no time
  // passes. A timer of a page that is done does nothing.
  globalThis.setTimeout = (action) => setImmediate(() => (running ? action() : undefined));
  globalThis.setInterval = globalThis.setTimeout;
  // gives the page the watched answer for its text (see `answer`)
  JSON.parse = (text, ...rest) => (answers.has(text) ? answers.get(text) : parseJson(text, ...rest));
  try {
    for (const [, script] of html.matchAll(/<script\b[^>]*\bsrc="\/([^"]+)"/g)) {
      // the number makes Node load the page's script again for each scenario
      await import(`${pathToFileURL(join(scripts, script)).href}?run${number}`);
    }
    await settled();
    // each use draws buttons that were not there before: first a catalog,
    // then the catalog of a participant it lists, then its buttons
    await useEverything(document);
    await useEverything(document);
    await useEverything(document);
  } finally {
    running = false;
  }
}

/** The calls written in the pages' scripts, as "file.js:line". */
function callsWritten() {
  const places = [];
  for (const file of readdirSync(join("console", "js"), { recursive: true }).sort()) {
    if (file === "api.js" || !file.endsWith(".js")) {
      continue;
    }
    const lines = readFileSync(join("console", "js", file), "utf-8").split("\n");
    lines.forEach((line, index) => {
      const isComment = /^\s*(\/\/|\/?\*)/.test(line);
      if (!isComment && /\b(call|untilState)\(/.test(line)) {
        places.push(`${file}:${index + 1}`);
      }
    });
  }
  return places;
}

async function main() {
  // an error in something a page started and did not wait for
  process.on("unhandledRejection", (error) => problems.add(`a page threw an error: ${error.stack}`));
  // A copy with a package.json that says the .js files are modules, as
  // the pages' <script type="module"> does. console/ itself has no such file.
  const scripts = mkdtempSync(join(tmpdir(), "portitor-console-"));
  try {
    cpSync(join("console", "js"), join(scripts, "js"), { recursive: true });
    writeFileSync(join(scripts, "package.json"), '{"type": "module"}');
    let number = 0;
    for (const page of PAGES) {
      for (const scenario of SCENARIOS) {
        number += 1;
        try {
          await runPage(scripts, page, scenario, number);
        } catch (error) {
          problems.add(`console/${page.html} with ${JSON.stringify(scenario)}: ${error.stack}`);
        }
      }
    }
  } finally {
    rmSync(scripts, { recursive: true, force: true });
  }
  checkExactly("asked for the catalog of", catalogsAsked, EXPECTED_CATALOGS);
  checkExactly("sent a negotiation for", negotiationsSent, EXPECTED_NEGOTIATIONS);
  checkExactly("sent a negotiation with", providersSent, EXPECTED_PROVIDERS);
  checkExactly("showed", textsShown, EXPECTED_TEXTS);
  const written = callsWritten();
  for (const place of written) {
    if (!callsMade.has(place)) {
      problems.add(`console/js/${place}: this check never made this call; teach scripts/check_console.mjs to reach it`);
    }
  }
  for (const problem of problems) {
    console.log(`::error::${problem.replaceAll("\n", "%0A")}`);
  }
  if (problems.size === 0) {
    console.log(`console checks passed: ${written.length} calls, ${routesUsed.size} routes of the management APIs`);
  }
  // at once: a page may have left something running
  process.exit(problems.size === 0 ? 0 : 1);
}

await main();
