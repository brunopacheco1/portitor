// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

// Small helpers to build the page. Every text goes in with textContent,
// never innerHTML: what an API returns is shown, never run.

/**
 * A new element. `properties` sets attributes ("class", "type", ...);
 * a key that starts with "on" adds an event listener instead
 * ({onclick: fn}). Children are nodes or strings.
 */
export function element(tag, properties = {}, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(properties)) {
    if (value === null || value === undefined || value === false) {
      continue;
    }
    if (name.startsWith("on") && typeof value === "function") {
      node.addEventListener(name.slice(2), value);
    } else {
      node.setAttribute(name, value === true ? "" : String(value));
    }
  }
  append(node, children);
  return node;
}

/** Appends children (nodes, strings, or lists of them) to `node`. */
export function append(node, children) {
  for (const child of children) {
    if (child === null || child === undefined || child === false) {
      continue;
    }
    if (Array.isArray(child)) {
      append(node, child);
    } else if (child instanceof Node) {
      node.appendChild(child);
    } else {
      node.appendChild(document.createTextNode(String(child)));
    }
  }
}

/** Replaces the children of `node`. */
export function replace(node, ...children) {
  node.replaceChildren();
  append(node, children);
}

/** A button that runs `action`; disabled while the action runs. */
export function button(label, action, properties = {}) {
  const node = element("button", { type: "button", ...properties }, label);
  node.addEventListener("click", async () => {
    node.disabled = true;
    try {
      await action();
    } finally {
      node.disabled = false;
    }
  });
  return node;
}

/**
 * A table. `columns` is a list of [heading, cell] where `cell(row)`
 * returns a string, a node or a list of them. An empty list shows `empty`.
 */
export function table(caption, columns, rows, empty = "None.") {
  if (!Array.isArray(rows) || rows.length === 0) {
    return element("p", { class: "empty" }, empty);
  }
  const headings = [];
  for (const [heading] of columns) {
    headings.push(element("th", { scope: "col" }, heading));
  }
  const head = element("tr", {}, headings);
  const body = [];
  for (const row of rows) {
    const cells = [];
    for (const [, cell] of columns) {
      cells.push(element("td", {}, cell(row)));
    }
    body.push(element("tr", {}, cells));
  }
  return element(
    "div",
    { class: "table-wrap" },
    element(
      "table",
      {},
      element("caption", {}, caption),
      element("thead", {}, head),
      element("tbody", {}, body),
    ),
  );
}

/** A value as short text: lists joined, objects as JSON, empty as a dash. */
export function text(value) {
  if (value === null || value === undefined || value === "") {
    return "–";
  }
  if (Array.isArray(value)) {
    return value.map(text).join(", ");
  }
  if (typeof value === "object") {
    return JSON.stringify(value);
  }
  return String(value);
}

/** A JSON value, indented, in a <pre>. */
export function json(value) {
  return element("pre", { class: "json" }, JSON.stringify(value, null, 2));
}

/**
 * Shows the result of a call in `area` (an element with role="status"):
 * `success` when it worked, the refusal otherwise.
 */
export function report(area, answer, success) {
  if (answer.ok) {
    replace(area, element("p", { class: "ok" }, success));
  } else {
    replace(area, element("p", { class: "refused", role: "alert" }, answer.problem));
  }
}

/** A labelled input in a form. */
export function field(label, name, properties = {}) {
  const id = `field-${name}`;
  return element(
    "p",
    { class: "field" },
    element("label", { for: id }, label),
    element("input", { id, name, type: "text", autocomplete: "off", ...properties }),
  );
}

/** A labelled text area in a form. */
export function area(label, name, properties = {}) {
  const id = `field-${name}`;
  return element(
    "p",
    { class: "field" },
    element("label", { for: id }, label),
    element("textarea", { id, name, rows: 4, ...properties }),
  );
}

/** A list from text with commas or line breaks; empty items dropped. */
export function list(value) {
  return value
    .split(/[,\n]/)
    .map((item) => item.trim())
    .filter((item) => item !== "");
}
