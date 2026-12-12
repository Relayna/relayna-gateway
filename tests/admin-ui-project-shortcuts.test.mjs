// Exercise cross-view navigation in the shipped console, including real hash changes,
// drawer focus, and confirmation guards. The data and responses are synthetic.
import assert from "node:assert/strict";
import { setTimeout as tick } from "node:timers/promises";
import { JSDOM } from "jsdom";
import { createDesignDataset } from "./fixtures/admin-ui-design-preview.mjs";

const { window } = new JSDOM('<div id="root"></div>', {
  url: "https://gateway.example/admin-ui#/providers?usage.key_id=previous&usage.time_preset=last_7d",
});
window.matchMedia = () => ({ matches: false, addEventListener() {} });
window.scrollTo = () => {};
for (const name of [
  "window", "document", "location", "history", "sessionStorage", "MutationObserver", "CustomEvent",
  "HTMLElement", "HTMLButtonElement", "HTMLCanvasElement", "Node", "Element", "AbortController",
  "FormData", "Option",
]) {
  Object.defineProperty(globalThis, name, { configurable: true, value: window[name] });
}

const data = createDesignDataset();
const project = data.projects[1];
const key = data.keys.find(row => row.project_id === project.id);
const reads = [];
const unexpected = [];
globalThis.fetch = async (path, { method = "GET" }) => {
  const url = new URL(path, location.href);
  const route = url.pathname.replace(/^\/admin-ui\/(admin\/)?/, "");
  const responses = {
    "auth/config": { enabled: true },
    "auth/session": { authenticated: true, member: { status: "active", roles: ["admin"] } },
    providers: data.providers, services: data.services, projects: data.projects, keys: data.keys,
    "route-identities": [], "policy-layers": [], guardrails: { guardrails: [] },
    "provider-routes": { openai_routes: [], anthropic_routes: [], upstreams: {} },
    "usage/summary": {}, "usage/events": { rows: [] }, "usage/sections/timeseries": { rows: [] },
    "usage/customers": { customers: [], next_after: null },
  };
  if (method !== "GET" || !Object.hasOwn(responses, route)) {
    unexpected.push([method, route]);
    return Response.json({}, { status: 400 });
  }
  reads.push(url);
  return Response.json(responses[route]);
};

const find = selector => document.querySelector(selector);
const action = label => [...document.querySelectorAll("#page-actions button")].find(item => item.textContent === label);
async function until(check) {
  for (let attempt = 0; attempt < 500; attempt++) {
    if (check()) return;
    await tick(10);
  }
  assert.fail(`Expected ${check} in ${location.hash}: ${find(".message-box")?.textContent || "no notice"}`);
}

try {
  await import("../crates/gateway-api/src/static/admin-ui/app.js");
  await until(() => action("Open Routes"));
  action("Open Routes").click();
  await until(() => action("Open Projects"));
  action("Open Projects").click();
  const create = `[data-project-action="create-key"][data-project-id="${project.id}"]`;
  await until(() => find(create));

  // Cancel leaves both the draft and the previous scope intact.
  const input = find("#project-form input");
  input.value = "Draft";
  input.dispatchEvent(new window.Event("input", { bubbles: true }));
  find(create).click();
  find("[data-confirm-no]").click();
  await tick(0);
  assert.equal(input.value, "Draft");
  assert.match(location.hash, /projects\?usage.key_id=previous/);
  find(create).click();
  find("[data-confirm-yes]").click();
  await until(() => find('[role="dialog"] #key-form'));
  assert.equal(find("#key-form [name=project_id]").value, project.id);
  assert.doesNotMatch(location.hash, /usage.key_id/);
  find("[data-drawer-close]").click();
  assert.equal(document.activeElement, action("Create virtual key"));

  const test = find(`[data-key-action="simulate"][data-key-id="${key.id}"]`);
  test.click();
  const choice = find("#policy-sim-form [name=key_id]");
  assert.equal(choice.closest("details").open, true);
  assert.equal(document.activeElement, choice);
  assert.equal(choice.value, key.id);

  find('.nav[data-view="projects"]').click();
  await until(() => find(create));
  find(`[data-project-action="customers"][data-project-id="${project.id}"]`).click();
  await until(() => find("#gateway-customer-usage-form"));
  assert.equal(document.activeElement, find("[data-usage-customers]"));
  assert.equal(find("#usage-form [name=time_preset]").value, "last_7d");
  assert.ok(find("[data-usage-customers]").textContent.includes(project.name));
  assert.equal(reads.some(url => url.pathname.endsWith("/customers")), false);
  find("#gateway-customer-usage-form button[type=submit]").click();
  await until(() => reads.some(url => url.pathname.endsWith("/customers")));
  const query = reads.find(url => url.pathname.endsWith("/customers")).searchParams;
  assert.equal(query.get("project_id"), project.id);
  assert.equal(query.has("key_id"), false);

  find('.nav[data-view="keys"]').click();
  await until(() => action("Create virtual key"));
  assert.equal(find('[role="dialog"] #key-form'), null, "the shortcut only opens the drawer once");
  assert.deepEqual(unexpected, [], "shortcuts must not submit forms or run simulations");
  console.log("ok - project setup, key simulation and customer reports preserve intent, scope and focus");
} finally {
  window.close();
}
