// SPDX-License-Identifier: AGPL-3.0-or-later
// A minimal stand-in for the design canvas runtime, enough to render a comp board
// headless: it runs the board's renderVals() once and expands <sc-for>, <sc-if> and
// {{holes}}. Interactions are dropped on purpose; a comp is compared at rest.
window.DCLogic = class {
  constructor(props) {
    this.props = props || {};
    this.state = {};
  }
  setState(next) {
    Object.assign(this.state, next);
  }
};
document.addEventListener("DOMContentLoaded", () => {
  const script = document.querySelector("script[data-dc-script]");
  let vals = {};
  try {
    const Component = new Function(`${script.textContent}; return Component;`)();
    vals = new Component({}).renderVals() || {};
  } catch (error) {
    console.error("renderVals failed", error);
  }
  const lookup = (scope, path) => path.trim().split(".").reduce((o, k) => (o == null ? undefined : o[k]), scope);
  const hole = /\{\{([^}]*)\}\}/g;
  const fill = (text, scope) =>
    text.replace(hole, (_, path) => {
      const value = lookup(scope, path);
      return value == null || typeof value === "function" ? "" : String(value);
    });
  const only = (text) => (text && text.match(/^\s*\{\{([^}]*)\}\}\s*$/) || [])[1] || "";
  const truthy = (value) => Boolean(value) && value !== "false";
  function walk(node, scope) {
    if (node.nodeType === 3) {
      if (node.nodeValue.includes("{{")) node.nodeValue = fill(node.nodeValue, scope);
      return;
    }
    if (node.nodeType !== 1) return;
    const tag = node.tagName.toLowerCase();
    if (tag === "sc-for") {
      const list = lookup(scope, only(node.getAttribute("list"))) || [];
      const as = node.getAttribute("as");
      const made = [];
      for (const item of list) {
        for (const child of Array.from(node.childNodes)) {
          const copy = child.cloneNode(true);
          made.push([copy, Object.assign(Object.create(scope), { [as]: item })]);
        }
      }
      node.replaceWith(...made.map(([copy]) => copy));
      made.forEach(([copy, inner]) => walk(copy, inner));
      return;
    }
    if (tag === "sc-if") {
      if (!truthy(lookup(scope, only(node.getAttribute("value"))))) {
        node.remove();
        return;
      }
      const kids = Array.from(node.childNodes);
      node.replaceWith(...kids);
      kids.forEach((kid) => walk(kid, scope));
      return;
    }
    for (const attribute of Array.from(node.attributes)) {
      if (/^on/i.test(attribute.name)) node.removeAttribute(attribute.name);
      else if (attribute.value.includes("{{")) node.setAttribute(attribute.name, fill(attribute.value, scope));
    }
    Array.from(node.childNodes).forEach((child) => walk(child, scope));
  }
  const root = document.querySelector("x-dc");
  root.querySelectorAll("helmet").forEach((helmet) => {
    Array.from(helmet.childNodes).forEach((child) => document.head.appendChild(child));
    helmet.remove();
  });
  walk(root, vals);
  document.body.dataset.compReady = "1";
});
