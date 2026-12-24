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
// Restoring focus to a drawer trigger also shows its guidance tooltip.
const { matches } = window.HTMLElement.prototype;
window.HTMLElement.prototype.matches = function(selector) {
  return selector === ":popover-open" ? this.hasAttribute("data-test-popover-open") : matches.call(this, selector);
};
window.HTMLElement.prototype.showPopover = function() { this.setAttribute("data-test-popover-open", "true"); };
window.HTMLElement.prototype.hidePopover = function() { this.removeAttribute("data-test-popover-open"); };
for (const name of [
  "window", "document", "location", "history", "sessionStorage", "MutationObserver", "CustomEvent",
  "HTMLElement", "HTMLButtonElement", "HTMLCanvasElement", "Node", "Element", "AbortController",
  "FormData", "Option",
]) {
  Object.defineProperty(globalThis, name, { configurable: true, value: window[name] });
}

const data = createDesignDataset();
// Exercise both kinds of deleted issuer and a single-service grant.
data.keys[0].issuing_grant = { id: data.managementGrants[0].id, client_id: data.managementGrants[0].principal.client_id,
  service_name: "<img src=x> orders", deleted: false };
data.keys.push({ ...data.keys[3], id: window.crypto.randomUUID(), issuing_grant: {
  id: null, client_id: null, deleted: true, service_name: null,
} });
const project = data.projects[1];
const key = data.keys.find(row => row.project_id === project.id);
const reads = [];
const unexpected = [];
const grantWrites = [];
const grantReads = [];
let delayNextInventory;
globalThis.fetch = async (path, { method = "GET", body, headers }) => {
  const url = new URL(path, location.href);
  const route = url.pathname.replace(/^\/admin-ui\/(admin\/)?/, "");
  if (method === "GET" && route.startsWith("management-grants/") && route.endsWith("/keys")) {
    grantReads.push(route);
    if (grantReads.length === 1) return Response.json({ error: { message: "Unavailable" } }, { status: 503 });
    if (delayNextInventory) {
      const delayed = delayNextInventory;
      delayNextInventory = undefined;
      await delayed;
    }
    const rows = structuredClone(data.grantKeys[route.split("/")[1]]);
    if (rows.length) rows[0].name = "<img src=x> Research pipeline";
    return Response.json(rows);
  }
  if (route.startsWith("management-grants") && method !== "GET") {
    grantWrites.push({ route, method, body: body && JSON.parse(body), csrf: headers["x-csrf-token"] });
    if (method === "DELETE") return new Response(null, { status: 204 });
    if (method === "PATCH") {
      const { expected, ...changes } = JSON.parse(body);
      if (changes.max_projects === 99) {
        return Response.json({ error: { code: "management_conflict" } }, { status: 409 });
      }
      return Response.json({ id: route.split("/").pop(), ...expected, ...changes });
    }
    if (grantWrites.length === 1) return Response.json({ error: { message: "Duplicate grant" } }, { status: 409 });
    return Response.json({ id: window.crypto.randomUUID(), ...JSON.parse(body) }, { status: 201 });
  }
  const responses = {
    "auth/config": { enabled: true },
    "auth/session": { authenticated: true, csrf_token: "synthetic-session", member: { status: "active", roles: ["admin"] } },
    members: [], "management-grants": data.managementGrants,
    providers: data.providers, services: data.services, projects: data.adminProjects, keys: data.keys,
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

  const creator = data.adminProjects[1].created_by_grant;
  const projectRow = find(create).closest("tr");
  const projectActions = projectRow.querySelector("[data-row-actions]");
  assert.equal(projectActions.querySelectorAll(":scope > button").length, 2);
  assert.ok(projectActions.querySelector(".row-commands [data-project-action=customers]"));
  assert.ok(projectActions.querySelector(".row-commands [data-project-action=delete].danger"));
  const rows = [...projectRow.closest("tbody").rows];
  const inspect = button => {
    button.click();
    const panel = find('[role="dialog"] .grant-inspection');
    assert.ok(panel);
    assert.equal(button.closest("tr").querySelector(".grant-inspection"), null);
    return panel;
  };
  const dismiss = button => {
    find("[data-drawer-close]").click();
    assert.equal(document.activeElement, button);
  };
  const shared = projectRow.querySelector('[data-inspect-grant="manager"]');
  assert.match(projectRow.textContent, /Same grant/);
  assert.equal(projectRow.querySelectorAll("[data-inspect-grant]").length, 1);
  assert.ok(!shared.textContent.includes(creator.id));
  const combined = inspect(shared);
  assert.match(combined.textContent, /Created and manages this project/);
  assert.ok(combined.textContent.includes(creator.id));
  assert.ok(combined.textContent.includes(creator.client_id));
  const copied = [];
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: {
    clipboard: { writeText: async id => copied.push(id) },
  } });
  for (const button of combined.querySelectorAll("[data-copy-id]")) button.click();
  await tick(0);
  assert.deepEqual(copied, [creator.id, creator.client_id]);
  dismiss(shared);
  const services = projectRow.querySelector(".project-services");
  const serviceForm = projectRow.querySelector("[data-project-services-form]");
  services.click();
  assert.equal(find('[role="dialog"] [data-project-services-form]'), serviceForm);
  dismiss(services);
  assert.equal(projectRow.querySelector("[data-project-services-form]"), serviceForm);
  assert.match(rows[0].textContent, /None recorded/);
  assert.match(rows[0].textContent, /Not delegated/, "a single-service grant is not a project manager");
  assert.match(rows[3].textContent, /Not delegated/);
  assert.ok(rows[3].querySelector('[data-inspect-grant="creator"]'));
  const manager = data.adminProjects[2].managed_by_grant;
  const deletedCreator = rows[2].querySelector('[data-inspect-grant="creator"]');
  const historyPanel = inspect(deletedCreator);
  assert.match(historyPanel.textContent, /Deleted/);
  assert.ok(historyPanel.textContent.includes(data.adminProjects[2].created_by_grant.id));
  assert.equal(historyPanel.querySelector("[data-view-grant]"), null);
  dismiss(deletedCreator);
  const managerLink = rows[2].querySelector('[data-inspect-grant="manager"]');
  const projectSearch = projectRow.closest(".panel").querySelector("[data-inventory-search]");
  for (const query of [manager.id, manager.client_id]) {
    projectSearch.value = query;
    projectSearch.dispatchEvent(new window.Event("input"));
    assert.deepEqual(rows.filter(row => !row.hidden), [rows[2]]);
  }
  for (const query of [creator.id, creator.client_id]) {
    projectSearch.value = query;
    projectSearch.dispatchEvent(new window.Event("input"));
    assert.deepEqual(rows.filter(row => !row.hidden), [projectRow, rows[3]]);
  }
  projectSearch.value = manager.id;
  projectSearch.dispatchEvent(new window.Event("input"));
  const managingPanel = inspect(managerLink);
  assert.match(managingPanel.textContent, /Manages this project/);
  assert.equal(managingPanel.querySelector("[data-view-grant]").dataset.viewGrant, manager.id);
  managingPanel.querySelector("[data-view-grant]").click();
  await until(() => find("#grant-inventory [data-inventory-search]"));
  assert.equal(find("#grant-inventory [data-inventory-search]").value, manager.id);
  assert.ok(find("#grant-inventory tbody tr:not([hidden]) details[open]").textContent.includes(manager.id));
  find('.nav[data-view="projects"]').click();
  await until(() => find(create));
  const creatorLink = find('tr:last-child [data-inspect-grant="creator"]');
  inspect(creatorLink).querySelector("[data-view-grant]").click();
  await until(() => find("#grant-inventory [data-inventory-search]"));
  assert.equal(find("#grant-inventory [data-inventory-search]").value, creator.id);
  assert.ok(find("#grant-inventory tbody tr:not([hidden]) details[open]").textContent.includes(creator.id));
  assert.equal(grantWrites.length, 0);
  find('.nav[data-view="projects"]').click();
  await until(() => find(create));
  console.log("ok - projects distinguish and link to the current manager and original creator");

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

  const issuedBy = data.managementGrants[1];
  const issuers = [...document.querySelectorAll('[data-inspect-grant="issuer"]')];
  const issuer = issuers.find(button => button.textContent.includes("Project grant"));
  const policyButton = issuer.closest("tr").querySelector(".key-policy");
  policyButton.click();
  assert.match(find('[role="dialog"] .key-policy-details').textContent, /RPM/);
  dismiss(policyButton);
  const issuerPanel = inspect(issuer);
  assert.equal(issuerPanel.querySelector("[data-view-grant]").dataset.viewGrant, issuedBy.id);
  assert.ok(issuerPanel.textContent.includes(issuedBy.principal.client_id));
  dismiss(issuer);
  const serviceIssuer = issuers.find(button => button.textContent.includes("Service grant"));
  const servicePanel = inspect(serviceIssuer);
  assert.match(servicePanel.textContent, /<img src=x> orders/);
  assert.equal(servicePanel.querySelector("img"), null);
  dismiss(serviceIssuer);
  const keyRows = [...issuer.closest("tbody").querySelectorAll("tr")];
  assert.match(keyRows.find(row => row.textContent.includes(key.name)).textContent, /No grant/);
  const deleted = issuers.filter(button => button.textContent.includes("Deleted grant"));
  assert.equal(deleted.length, 2);
  for (const [index, button] of deleted.entries()) {
    const panel = inspect(button);
    assert.equal(panel.querySelector("[data-view-grant]"), null);
    assert.ok(panel.textContent.includes(index ? "Unavailable" : data.keys[3].issuing_grant.id));
    dismiss(button);
  }
  const inventorySearch = issuer.closest(".panel").querySelector("[data-inventory-search]");
  for (const value of [issuedBy.id, issuedBy.principal.client_id, ""]) {
    inventorySearch.value = value;
    inventorySearch.dispatchEvent(new window.Event("input"));
    assert.equal(keyRows.filter(row => !row.hidden).length, data.keys.filter(row =>
      row.project_id === project.id && (!value || row.issuing_grant?.id === issuedBy.id)).length);
  }
  const test = find(`[data-key-action="simulate"][data-key-id="${key.id}"]`);
  const commands = test.closest(".row-commands");
  const actions = commands.closest("[data-row-actions]");
  const more = actions.querySelector(".row-more");
  assert.deepEqual([...actions.querySelectorAll(":scope > button")].map(b => b.textContent.trim()), ["Edit", "More"]);
  assert.equal(more.popoverTargetElement, commands);
  assert.ok(more.getAttribute("aria-label").includes(key.name));
  assert.ok(find('.row-commands [data-key-action="revoke"]:disabled'), "revoked keys cannot be revoked again");
  // The JSDOM popover shim needs an explicit toggle event.
  commands.showPopover();
  commands.dispatchEvent(new window.Event("toggle"));
  assert.equal(document.activeElement, test);
  test.click();
  assert.equal(commands.matches(":popover-open"), false);
  commands.dispatchEvent(new window.Event("toggle"));
  console.log("ok - compact row actions retain their labels, disabled states and focus transfers");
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

  // The same client can have different grants. Link one external project to the
  // original grant and delegate one of its creations to a replacement grant.
  const reassigned = { ...data.adminProjects[1], id: window.crypto.randomUUID(),
    name: "<img src=x> Reassigned", service_names: ["<img src=x> reporting"] };
  const replacement = { ...issuedBy, id: window.crypto.randomUUID(), project_ids: [reassigned.id], limits: null };
  data.adminProjects.push(reassigned);
  data.managementGrants.push(replacement);
  issuedBy.project_ids.push(data.projects[0].id);
  inspect(find(`tr:not([hidden]) [data-inspect-grant="issuer"][aria-label*="${issuedBy.id}"]`))
    .querySelector("[data-view-grant]").click();
  await until(() => find("#grant-inventory [data-inventory-search]"));
  assert.equal(find("#grant-inventory [data-inventory-search]").value, issuedBy.id);
  assert.equal(document.querySelectorAll("#grant-inventory tbody tr:not([hidden])").length, 1);
  assert.ok(find("#grant-inventory tbody tr:not([hidden]) details[open]").textContent.includes(issuedBy.id));
  assert.equal(grantReads.length, 0);
  console.log("ok - virtual keys show searchable grant origins and link to the correct grant");

  const viewCreated = id => find(`[data-created-projects="${id}"]`);
  const projectDrawer = () => find('[role="dialog"] .grant-project-inventory');
  const beforeInspect = reads.length;
  assert.equal(viewCreated(data.managementGrants[0].id), null, "single-service grants cannot create projects");
  assert.match(viewCreated(issuedBy.id).textContent, /Created projects \(3\)/);
  assert.match(viewCreated(issuedBy.id).closest("td").textContent, /2 of 5 delegated/);
  viewCreated(issuedBy.id).click();
  const createdRows = [...projectDrawer().querySelectorAll("tbody tr")];
  assert.equal(createdRows.length, 3);
  const status = id => createdRows.find(row => row.textContent.includes(id)).cells[1].textContent;
  assert.match(status(project.id), /This grant/);
  assert.match(status(data.projects[3].id), /Not delegated/);
  assert.match(status(reassigned.id), /Another grant/);
  assert.ok(status(reassigned.id).includes(replacement.id));
  assert.equal(projectDrawer().querySelector("img"), null);
  assert.ok(!projectDrawer().textContent.includes(data.projects[0].name));
  const filter = projectDrawer().querySelector("[data-inventory-search]");
  for (const value of [reassigned.id, "Reassigned", "reporting"]) {
    filter.value = value;
    filter.dispatchEvent(new window.Event("input"));
    const visible = createdRows.filter(row => !row.hidden);
    assert.equal(visible.length, 1);
    assert.ok(visible[0].textContent.includes(reassigned.id));
  }
  find("[data-drawer-close]").click();
  assert.equal(document.activeElement, viewCreated(issuedBy.id));
  const grantSearch = find("#grant-inventory [data-inventory-search]");
  assert.equal(grantSearch.value, issuedBy.id);
  grantSearch.value = "";
  grantSearch.dispatchEvent(new window.Event("input"));
  viewCreated(replacement.id).click();
  assert.match(projectDrawer().textContent, /No existing projects/);
  assert.equal(projectDrawer().querySelector("table"), null);
  find("[data-drawer-close]").click();
  assert.equal(reads.length, beforeInspect);
  assert.equal(grantReads.length, 0);
  assert.equal(grantWrites.length, 0);
  data.adminProjects.pop();
  data.managementGrants.pop();
  issuedBy.project_ids.pop();
  console.log("ok - created projects follow the original grant across scope, detachment and reassignment");

  find('.nav[data-view="members"]').click();
  await until(() => find('[data-identity-view="members"][aria-current="page"]'));
  find('[data-identity-view="management-grants"]').click();
  await until(() => action("Create grant"));
  assert.equal(find("#grant-inventory [data-inventory-search]").value, "");
  assert.equal(document.querySelectorAll("[data-revoke-grant]").length, data.managementGrants.length);
  assert.equal(grantReads.length, 0, "inventory loads key metadata on demand");
  const viewKeys = id => find(`[data-grant-keys="${id}"]`);
  const projectGrantId = data.managementGrants[1].id;
  viewKeys(projectGrantId).click();
  const drawer = () => find('[role="dialog"] .grant-key-inventory');
  await until(() => drawer()?.querySelector('[role="alert"]'));
  assert.match(drawer().textContent, /Unavailable/);
  assert.doesNotMatch(drawer().textContent, /No virtual keys/);
  drawer().querySelector("button").click();
  await until(() => drawer()?.querySelector("tbody"));
  assert.equal(drawer().querySelectorAll("tbody tr").length, 4);
  assert.equal(drawer().querySelector("img"), null);
  for (const text of ["Research pipeline", "Inherited", "Direct", "Project detached", "expired", "revoked", "disabled"]) {
    assert.ok(drawer().textContent.includes(text), text);
  }
  const search = drawer().querySelector("[data-inventory-search]");
  search.value = data.grantKeys[projectGrantId][0].id;
  search.dispatchEvent(new window.Event("input"));
  assert.equal(drawer().querySelectorAll("tbody tr:not([hidden])").length, 1);
  find("[data-drawer-close]").click();
  assert.equal(document.activeElement, viewKeys(projectGrantId));
  // A late response from a closed drawer must not populate another grant.
  let finishRead;
  delayNextInventory = new Promise(resolve => { finishRead = resolve; });
  viewKeys(projectGrantId).click();
  await until(() => grantReads.length === 3);
  assert.match(drawer().textContent, /Loading issued keys/);
  find("[data-drawer-close]").click();
  viewKeys(data.managementGrants[0].id).click();
  await until(() => drawer()?.querySelector(".empty-state"));
  finishRead();
  await tick(0);
  assert.match(drawer().textContent, /No virtual keys/);
  assert.doesNotMatch(drawer().textContent, /Research pipeline/);
  find("[data-drawer-close]").click();
  assert.deepEqual(grantReads, [projectGrantId, projectGrantId, projectGrantId, data.managementGrants[0].id]
    .map(id => `management-grants/${id}/keys`));
  assert.equal(grantWrites.length, 0);
  console.log("ok - grant key inventory is read-only, searchable, isolated and retryable");
  const revoke = () => find(`[data-revoke-grant="${data.managementGrants[1].id}"]`);
  revoke().click();
  assert.match(find('[role="dialog"]').textContent, /permanently revoked/);
  find("[data-confirm-no]").click();
  await tick(0);
  assert.equal(grantWrites.length, 0);

  action("Create grant").click();
  const form = find("#management-grant-form");
  const field = name => form.querySelector(`[name="${name}"]`);
  const submit = () => form.querySelector('[type="submit"]').click();
  const principal = data.managementGrants[1].principal;
  for (const [name, value] of Object.entries(principal)) field(name).value = value;
  field("service_name").value = data.services[0].name;
  field("project_id").value = data.projects[0].id;
  submit();
  await until(() => !find("[data-grant-error]").hidden);
  assert.match(find("[data-grant-error]").textContent, /Duplicate grant/);
  assert.equal(field("object_id").value, principal.object_id);
  submit();
  await until(() => !find('[role="dialog"]'));
  assert.deepEqual(grantWrites[1].body, { principal, service_name: data.services[0].name, project_id: data.projects[0].id });
  assert.equal(document.querySelectorAll("[data-revoke-grant]").length, data.managementGrants.length + 1);

  action("Create grant").click();
  field("scope").value = "projects";
  field("scope").dispatchEvent(new window.Event("change", { bubbles: true }));
  field("max_projects").value = "3";
  for (const [name, value] of Object.entries(principal)) field(name).value = value;
  assert.equal(form.querySelector(`[value="${project.id}"][name=project_ids]`).disabled, true);
  field("project_ids").click();
  submit();
  await until(() => !find("[data-grant-error]").hidden);
  assert.match(find("[data-grant-error]").textContent, /approved service/);
  assert.equal(grantWrites.length, 2);
  field("service_names").click();
  field("issue").click();
  const limits = data.managementGrants[1].limits;
  for (const [name, value] of Object.entries(limits)) field(name).value = value;
  find("[data-drawer-close]").click();
  revoke().click();
  find("[data-confirm-yes]").click();
  await until(() => !revoke());
  assert.equal(grantWrites[2].route, `management-grants/${data.managementGrants[1].id}`);
  assert.equal(grantWrites[2].method, "DELETE");
  action("Create grant").click();
  assert.equal(field("max_projects").value, "3");
  assert.equal(form.querySelector(`[value="${project.id}"][name=project_ids]`).disabled, false);
  submit();
  await until(() => !find('[role="dialog"]'));
  assert.deepEqual(grantWrites[3].body, {
    principal, service_names: [data.services[0].name], project_ids: [data.projects[0].id], max_projects: 3, limits,
  });
  const edit = id => find(`[data-edit-grant="${id}"]`).click();
  const editor = () => find('[role="dialog"] .management-grant-form');
  const save = () => editor().querySelector('[type="submit"]').click();
  const projectGrant = find("[data-edit-grant]").dataset.editGrant;
  edit(projectGrant);
  assert.equal(editor().querySelector("[name=client_id]"), null);
  assert.equal(editor().elements.max_rpm.value, String(limits.max_rpm));
  assert.ok(editor().querySelector("[name=project_ids]").checked);
  editor().elements.max_projects.value = "99";
  save();
  await until(() => editor().querySelector("[role=alert]").textContent.includes("Refresh"));
  assert.equal(editor().elements.max_projects.value, "99");
  editor().elements.max_projects.value = "4";
  editor().elements.max_rpm.value = "45";
  editor().querySelector("[name=project_ids]").click();
  save();
  find("[data-confirm-no]").click();
  await tick(0);
  assert.equal(grantWrites.length, 5, "canceling narrowing preserves both the grant and the draft");
  find("[data-drawer-close]").click();
  edit(projectGrant);
  assert.equal(editor().elements.max_rpm.value, "45");
  save();
  find("[data-confirm-yes]").click();
  await until(() => !editor());
  assert.equal(grantWrites[5].method, "PATCH");
  assert.equal(grantWrites[5].route, `management-grants/${projectGrant}`);
  assert.deepEqual(grantWrites[5].body, {
    expected: grantWrites[3].body, limits: { ...limits, max_rpm: 45 },
    max_projects: 4, service_names: [data.services[0].name], project_ids: [],
  });
  assert.match(find("#grant-inventory").textContent, /45 RPM/);
  edit(projectGrant);
  editor().elements.issue.click();
  save();
  await until(() => !editor());
  assert.equal(grantWrites[6].body.limits, null);
  assert.equal(grantWrites[6].body.expected.limits.max_rpm, 45);

  const { id: single, ...expected } = data.managementGrants[0];
  edit(single);
  assert.equal(editor().querySelector("[name=service_name]"), null);
  assert.equal(editor().elements.issue.checked, false);
  editor().elements.issue.click();
  for (const [name, value] of Object.entries(limits)) editor().elements[name].value = value;
  save();
  await until(() => !editor());
  assert.deepEqual(grantWrites[7].body, { expected, limits });
  assert.equal(grantWrites[7].route, `management-grants/${single}`);
  assert.equal(grantWrites.filter(write => write.method === "DELETE").length, 1);
  assert.ok(grantWrites.every(write => write.csrf === "synthetic-session"));
  assert.deepEqual(unexpected, []);
  console.log("ok - management grant scopes, limits, errors, confirmation and drafts");

  // A server without creator metadata must not present an empty creation history.
  data.adminProjects = data.projects;
  find('.nav[data-view="members"]').click();
  await until(() => find('[data-identity-view="members"][aria-current="page"]'));
  find('[data-identity-view="management-grants"]').click();
  await until(() => viewKeys(issuedBy.id));
  assert.equal(viewCreated(issuedBy.id), null);
  assert.match(viewKeys(issuedBy.id).closest("tr").textContent, /Creation data unavailable/);
} finally {
  window.close();
}
