// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// Catalogs on the connector page (POST /v1/catalog/request,
// docs/api/management-openapi.json). A catalog may offer datasets, and it
// may list other participants' catalogs, as a dataspace's registry does
// (ADR 0042, "How a consumer negotiates"): a person picks one, the page
// reads that catalog from its own provider, and negotiates there. What a
// provider sent is not checked by the API, so no member is taken for
// granted here.
//
// A `provider` is {address, did}: its DSP address and its DID.

import { call } from "./api.js";
import { button, element, json, replace, table, text } from "./dom.js";
import { negotiate } from "./negotiations.js";

const COMPONENT = "connector";

/** The number of the newest read: an older one that answers late shows nothing. */
let newestRead = 0;

/** The form: whose catalog to read, and where. */
export function setUpCatalogForm(page) {
  const form = document.getElementById("catalog-form");
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const values = new FormData(form);
    const provider = {
      address: values.get("counterPartyAddress").trim(),
      did: values.get("counterPartyId").trim(),
    };
    await readCatalog(page, provider, null);
  });
}

/**
 * Reads the catalog of `provider` (needs only read) and shows it. `back`
 * is a button to the list the person came from, or null.
 */
async function readCatalog(page, provider, back) {
  newestRead += 1;
  const thisRead = newestRead;
  const place = document.getElementById("catalog");
  replace(place, element("p", {}, `Asking ${provider.did}…`));
  // The connector requires protocol or profile, exactly one of them
  // (management/catalog/request.rs).
  const request = {
    counterPartyAddress: provider.address,
    counterPartyId: provider.did,
    protocol: "dataspace-protocol-http:2025-1",
  };
  const answer = await call(COMPONENT, "POST", "/v1/catalog/request", request);
  // else a slow provider could put its catalog under the person's pointer
  if (thisRead !== newestRead) {
    return;
  }
  if (!answer.ok) {
    replace(place, back, whose(provider), element("p", { class: "refused", role: "alert" }, answer.problem));
    return;
  }
  showCatalog(page, provider, answer.data, back);
}

/** Whose catalog this is, the catalogs it lists and the datasets it offers. */
function showCatalog(page, provider, catalog, back) {
  const listed = objects(catalog.catalog);
  const datasets = objects(catalog.dataset);
  const parts = [back, whose(provider)];
  if (listed.length > 0) {
    const backToThis = () =>
      button(`Back to the catalog of ${provider.did}`, () => showCatalog(page, provider, catalog, back));
    parts.push(listedCatalogs(page, listed, backToThis));
  }
  for (const dataset of datasets) {
    parts.push(datasetSection(page, provider, catalog, dataset));
  }
  if (listed.length === 0 && datasets.length === 0) {
    parts.push(element("p", { class: "empty" }, "The provider offers you no datasets."));
  }
  replace(document.getElementById("catalog"), parts);
}

/** Whose catalog was asked for, and where. */
function whose(provider) {
  return [
    element("h3", {}, `Catalog of ${provider.did}`),
    element("p", {}, "Asked at ", element("code", {}, provider.address)),
  ];
}

/** The participants a catalog lists, with a button to read the catalog of each. */
function listedCatalogs(page, listed, backToThis) {
  const columns = [
    ["Participant", (one) => element("code", {}, text(one.participantId))],
    ["DSP address", (one) => element("code", {}, text(firstAddress(one)))],
    [
      "Action",
      (one) => {
        const provider = { address: firstAddress(one), did: one.participantId };
        if (!isText(provider.did)) {
          return "Cannot be read: the entry has no participantId.";
        }
        if (provider.address === null) {
          return "Cannot be read: the entry has no service with an address.";
        }
        return button("Read its catalog", () => readCatalog(page, provider, backToThis()));
      },
    ],
  ];
  return table("Participants this catalog lists", columns, listed);
}

/** One dataset: with whom and where to negotiate, and its offers. */
function datasetSection(page, provider, catalog, dataset) {
  const addresses = negotiationAddresses(catalog, dataset);
  const columns = [
    ["Offer", (offer) => element("code", {}, text(offer["@id"]))],
    ["Rules", (offer) => element("details", {}, element("summary", {}, "Show"), json(offer))],
  ];
  if (page.mayWrite && addresses.length > 0) {
    columns.push([
      "Action",
      (offer) =>
        addresses.map((address) => {
          const label = addresses.length === 1 ? "Negotiate" : `Negotiate at ${address}`;
          return button(label, () => negotiate(page, { address, did: provider.did }, dataset["@id"], offer));
        }),
    ]);
  }
  return element(
    "section",
    { class: "dataset" },
    element("h4", {}, text(dataset.title || dataset["dct:title"] || dataset["@id"])),
    element("p", {}, "Dataset ", element("code", {}, text(dataset["@id"]))),
    whereToNegotiate(provider, addresses),
    table("Offers", columns, objects(dataset.hasPolicy), "No offers."),
  );
}

/**
 * The DID and the addresses a negotiation would go to, so that a person
 * sees them before they start it (R-53), or why none can start.
 */
function whereToNegotiate(provider, addresses) {
  if (addresses.length === 0) {
    const why = "You cannot negotiate this dataset here: none of its distributions names a data service with an address.";
    return element("p", { class: "warning" }, why);
  }
  return addresses.map((address) => {
    const parts = ["Negotiation with ", element("code", {}, provider.did), " at ", element("code", {}, address)];
    if (hostOf(address) !== hostOf(provider.address)) {
      const warning = " This is another host than the one the catalog came from.";
      parts.push(element("strong", { class: "warning" }, warning));
    }
    return element("p", {}, parts);
  });
}

/**
 * The addresses of the data services that the dataset's distributions name
 * in `accessService`, each once.
 */
function negotiationAddresses(catalog, dataset) {
  const addresses = new Set();
  for (const distribution of objects(dataset.distribution)) {
    for (const service of asList(distribution.accessService)) {
      const address = serviceAddress(service, objects(catalog.service));
      if (address !== null) {
        addresses.add(address);
      }
    }
  }
  return [...addresses];
}

/**
 * The address of an `accessService`: a data service itself, or the id of
 * one in the catalog's `service` (DSP 2025-1, dataset-schema.json). EDC
 * 1.0.0 sends the data service itself, with an id that is not in
 * `service`, so its own address comes first.
 */
function serviceAddress(service, services) {
  if (isText(service.endpointURL)) {
    return service.endpointURL;
  }
  const id = isText(service) ? service : service["@id"];
  const found = services.find((one) => isText(id) && one["@id"] === id);
  return found !== undefined && isText(found.endpointURL) ? found.endpointURL : null;
}

/** The first address among a catalog's services, or null. */
function firstAddress(catalog) {
  const found = objects(catalog.service).find((service) => isText(service.endpointURL));
  return found === undefined ? null : found.endpointURL;
}

/** The host (with its port) of an address, or null when it is not a URL. */
function hostOf(address) {
  return URL.canParse(address) ? new URL(address).host : null;
}

/** Whether `value` is a text with something in it. */
function isText(value) {
  return typeof value === "string" && value !== "";
}

/** The objects among a value that may be one item or a list. */
function objects(value) {
  return asList(value).filter((item) => typeof item === "object");
}

/** A value that may be one item or a list, as a list without empty items (JSON-LD compacts a list of one). */
function asList(value) {
  const items = Array.isArray(value) ? value : [value];
  return items.filter((item) => item !== undefined && item !== null);
}
