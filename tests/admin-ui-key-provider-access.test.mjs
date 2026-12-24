import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";
import ts from "typescript";

const uiFile = name => new URL(`../crates/gateway-api/admin-ui/src/${name}`, import.meta.url);
const app = ts.createSourceFile("main.ts", readFileSync(uiFile("main.ts"), "utf8"), ts.ScriptTarget.Latest, true);
const moduleCode = ts.transpileModule(readFileSync(uiFile("key-provider-access.ts"), "utf8"), {
  compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
}).outputText;
const access = await import(`data:text/javascript;base64,${Buffer.from(moduleCode).toString("base64")}`);
const controllerFunctions = names => names
  .map(name => app.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === name).getText(app))
  .join("\n");
const functions = ts.transpileModule(controllerFunctions([
  "keyOwnershipFields", "projectOptions", "bindKeyOwnerControls", "organizeView", "bindIdCopy",
  "scopeLabel", "keyProviderAccessFields", "keyAccessOptions", "bindKeyProviderAccess", "createKey",
  "providerPolicySelect", "providerMark", "keyRoutePolicyFields",
]), { compilerOptions: { target: ts.ScriptTarget.ES2022 } }).outputText;

const hostileName = 'Local <img src=x onerror="bad()">';
const services = [
  { name: "gpu-a", route_pattern: "/services/gpu-a/*", provider_config_id: "a", enabled: true },
  { name: "ollama", route_pattern: "/services/ollama/*", provider_config_id: "b", enabled: true },
  { name: "offline", route_pattern: "/services/offline/*", enabled: false },
];
const inventory = {
  upstreams: { "/v1/responses": "openai-compatible", "/v1/messages": "anthropic", "/v1/rerank": "litellm" },
  openai_routes: [
    { route: "/v1/responses", route_id: "responses", enabled: true },
    { route: "/v1/rerank", route_id: "rerank", enabled: true },
  ],
  anthropic_routes: [{ route: "/v1/messages", route_id: "messages", enabled: false }],
};
const catalog = access.keyProviderAccessCatalog([
  { id: "a", name: hostileName, provider: "vllm" },
  { id: "b", name: "Local Ollama", provider: "ollama" },
], services, inventory);
const configured = access.keyProviderAccessCatalog([
  { id: "direct", provider: "openai-compatible", enabled: true, name: "Primary OpenAI" },
  { id: "b", provider: "ollama", enabled: true, service_name: "ollama", name: "Local Ollama" },
  { id: "lite", provider: "litellm", enabled: true, service_name: "litellm", name: "Local LiteLLM" },
  { id: "disabled", provider: "anthropic", enabled: false, name: "Disabled Anthropic" },
], [
  { name: "ollama", route_pattern: "/services/ollama/*", provider_config_id: "b", enabled: true },
  { name: "litellm", route_pattern: "/services/litellm/*", provider_config_id: "lite", enabled: true },
  { name: "missing", route_pattern: "/services/missing/*", enabled: true, missing_runtime_fields: ["credential"] },
], null);
assert.deepEqual(configured.policyOptions, [
  { value: "openai-compatible" }, { value: "internal-service", serviceKinds: ["ollama", "litellm"] },
]);
assert.deepEqual(access.keyProviderAccessCatalog([], [], null).policyOptions, []);
const layers = [
  { kind: "global", policy: { allowed_providers: ["openai-compatible", "internal-service"] } },
  { kind: "project", scope_id: "p", policy: { allowed_services: ["ollama"] } },
];
assert.deepEqual(catalog.operationOptions.map(option => option.label), ["Responses", "Messages"]);
assert.match(access.keyProviderPolicyBlocker(catalog.serviceOptions[0], [], ""), /default Gateway policy/);
assert.equal(access.keyProviderPolicyBlocker(catalog.serviceOptions[0], [{
  kind: "route", scope_id: "/services/*", policy: { allowed_providers: ["internal-service"] },
}], ""), "");

const dom = new JSDOM();
const { document, Event, FormData } = dom.window;
const state = {
  projects: [{ id: "p", name: "Linked", service_names: ["ollama", "gpu-a"] }, { id: "empty", name: "Empty", service_names: [] }],
  keys: [],
  policyLayers: layers,
};
const writes = [];
const notices = [];
const confirmations = [];
const ui = new Function("document", "FormData", "access", "state", "writes", "notices", "confirmations", `
  const { keyProviderGrant, keyProviderPolicyBlocker } = access;
  const content = document.body;
  const syncProjectScope = () => {}, addFormDrawerAction = () => {}, addInventorySearch = () => {}, bindRowActions = () => {}, emptyState = () => "";
  const serviceSelectionControl = () => '<input type="hidden" name="service_names" value="advanced-service">';
  const esc = value => String(value).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
  const attr = esc;
  const providerName = provider => ({ vllm: "vLLM", ollama: "Ollama", "openai-compatible": "OpenAI", anthropic: "Anthropic" }[provider] || provider);
  const providerBrand = provider => ({ light: "/brands/" + provider + ".svg",
    ...(provider === "openai-compatible" ? { dark: "/brands/openai-dark.svg" } : {}) });
  const listValue = (value, fallback) => value ? value.join(",") : fallback;
  const formSection = (title, description, body) => '<details><summary>' + title + '</summary>' + body + '</details>';
  const policyBody = form => ({ allowed_routes: (form.get("allowed_routes") || "").split(","),
      allowed_providers: form.getAll("allowed_providers"), allowed_models: ["configured-model"] });
  const guardrailPolicyBody = () => ({});
  const isoDate = () => null, projectName = name => name;
  const confirmAction = async (title, message) => { confirmations.push(message); return true; };
  const api = async (path, request) => { writes.push({ path, body: JSON.parse(request.body) }); return {}; };
  const setNotice = message => notices.push(message);
  const closeContentDrawer = () => {}, keys = async () => {}, showRawToken = () => {};
  ${functions}
  return { keyOwnershipFields, bindKeyOwnerControls, organizeView, keyProviderAccessFields, bindKeyProviderAccess, createKey, providerPolicySelect };
`)(document, FormData, access, state, writes, notices, confirmations);

function createForm(scope) {
  state.projectScope = scope;
  document.body.innerHTML = `<div id="page-actions"></div>
    <section class="panel"><form id="key-form">
      ${ui.keyOwnershipFields()}
      ${ui.keyProviderAccessFields(catalog, false)}
    </form></section>
    <section class="panel"><h3>Virtual keys</h3></section>
    <section class="panel"><form id="policy-layer-form"></form></section>`;
  ui.bindKeyOwnerControls();
  ui.organizeView("keys");
  return document.querySelector("#key-form");
}
const scoped = createForm("p");
assert.equal(scoped.elements.project_id.value, "p");
assert.equal(ui.bindKeyProviderAccess(scoped, catalog)().linked.length, 2);
assert.equal(createForm("unknown").elements.project_id.value, "");
const edit = document.createElement("form");
edit.innerHTML = ui.keyOwnershipFields({ owner_type: "project", project_id: "empty" });
assert.equal(edit.elements.project_id.value, "empty");

const form = createForm("");
const selected = ui.bindKeyProviderAccess(form, catalog);
const choose = (input, value) => {
  if (input.type === "checkbox") input.checked = value;
  else input.value = value;
  input.dispatchEvent(new Event("change", { bubbles: true }));
};
const option = value => [...form.querySelectorAll('input[name="key_provider_access"]')].find(input => input.value === value);
const submit = () => ui.createKey({ target: form, preventDefault() {} }, selected());

assert.equal(form.querySelector("[onerror]"), null);
assert.ok(option("service:gpu-a").closest("label").querySelector('img[src="/brands/vllm.svg"]'));
assert.ok(option("operation:/v1/responses").closest("label").querySelector('img.provider-mark-dark'));
const policy = document.createElement("form");
policy.innerHTML = ui.providerPolicySelect(configured.policyOptions, ["anthropic", "internal-service"]);
assert.deepEqual([...policy.querySelectorAll("input")].map(input => input.value), ["openai-compatible", "internal-service", "anthropic"]);
assert.deepEqual(new FormData(policy).getAll("allowed_providers"), ["internal-service", "anthropic"]);
assert.match(policy.textContent, /Saved selection/);
assert.match(policy.textContent, /Applies to all eligible services/);
assert.ok(policy.querySelector('img[src="/brands/litellm.svg"]'));
policy.querySelector('input[value="anthropic"]').checked = false;
assert.deepEqual(new FormData(policy).getAll("allowed_providers"), ["internal-service"]);
policy.innerHTML = ui.providerPolicySelect([]);
assert.match(policy.textContent, /No configured providers/);
assert.deepEqual(new FormData(policy).getAll("allowed_providers"), []);
assert.match(form.textContent, /OpenAI · Responses/);
assert.equal(option("operation:/v1/messages").disabled, true);
assert.equal(option("service:offline").disabled, true);
assert.equal(form.elements.project_id.value, "");
assert.equal(form.elements.project_id.required, true);
assert.equal(form.checkValidity(), false);
assert.equal(form.elements.include_project_services.disabled, true);
assert.deepEqual(selected().linked, []);
choose(option("operation:/v1/responses"), true);
await submit();
assert.match(notices.at(-1), /Select a project/);
choose(form.elements.manual_key_routing, true);
await submit();
assert.equal(confirmations.length, 0);
assert.equal(writes.length, 0);
choose(form.elements.manual_key_routing, false);
choose(option("operation:/v1/responses"), false);
choose(form.elements.project_id, "p");
assert.equal(form.checkValidity(), true);
await submit();
assert.equal(writes.length, 0);
assert.match(notices.at(-1), /Choose at least one/);

choose(form.elements.include_project_services, true);
assert.match(form.querySelector("[data-project-service-list]").textContent, /\/services\/gpu-a\/\*/);
assert.match(form.querySelector("[data-key-access-review]").textContent, /Blocked by project policy/);
await submit();
assert.deepEqual(writes.at(-1).body.service_names, []);
assert.equal(writes.at(-1).body.project_id, "p");
assert.deepEqual(writes.at(-1).body.policy.allowed_providers, ["internal-service"]);
assert.match(confirmations.at(-1), /blocked by inherited policy/);
choose(form.elements.project_id, "empty");
assert.equal(form.elements.include_project_services.checked, false);
assert.equal(form.elements.include_project_services.disabled, true);

choose(form.elements.project_id, "");
choose(form.elements.owner_type, "individual");
assert.equal(form.elements.project_id.required, false);
assert.equal(form.checkValidity(), true);
choose(option("service:gpu-a"), true);
choose(option("operation:/v1/responses"), true);
await submit();
assert.deepEqual(writes.at(-1).body.service_names, ["gpu-a"]);
assert.equal(writes.at(-1).body.project_id, null);
assert.deepEqual(writes.at(-1).body.policy.allowed_routes, ["/services/*", "/v1/responses"]);
assert.deepEqual(writes.at(-1).body.policy.allowed_providers, ["internal-service", "openai-compatible"]);
assert.deepEqual(writes.at(-1).body.policy.allowed_models, ["configured-model"]);

choose(form.elements.manual_key_routing, true);
assert.deepEqual(new FormData(form).getAll("allowed_providers"), []);
form.querySelector('input[name="allowed_providers"][value="litellm"]').checked = true;
await submit();
assert.deepEqual(writes.at(-1).body.service_names, ["advanced-service"]);
assert.deepEqual(writes.at(-1).body.policy.allowed_routes, ["/v1/chat/completions", "/v1/responses"]);
assert.deepEqual(writes.at(-1).body.policy.allowed_providers, ["litellm"]);
choose(form.elements.manual_key_routing, false);
assert.deepEqual(selected().grant.service_names, ["gpu-a"]);
console.log("ok - provider access derives exact key grants, previews project inheritance and preserves manual routing");

const providerState = { providerDraft: { provider: "vllm", name: "GPU pool" } };
const providerWrites = [];
const controller = new Function("state", "document", "setNotice", "writes", `
  let pendingWrites = 0;
  const token = () => "";
  const fetchWithTimeout = async (path, request) => {
    writes.push([path, request.method]);
    return { ok: true, status: 204 };
  };
  const providers = async () => { throw new Error("Inventory unavailable"); };
  ${controllerFunctions(["hasDirtyForms", "clearDirtyForms", "api", "createProvider"])}
  return { hasDirtyForms, clearDirtyForms, api, createProvider };
`)(providerState, document, message => notices.push(message), providerWrites);
form.dataset.dirty = "true";
await controller.api("/admin-ui/admin/providers/other", { method: "PATCH" });
assert.equal(form.dataset.dirty, undefined);
assert.equal(controller.hasDirtyForms(), true);
assert.equal(providerState.providerDraft.name, "GPU pool");
controller.clearDirtyForms();
assert.equal(controller.hasDirtyForms(), false);
assert.equal(providerState.providerDraft, undefined);
await controller.createProvider({ provider: "vllm", name: "GPU pool" });
assert.match(notices.at(-1), /Provider saved.*Inventory refresh failed/);
assert.deepEqual(providerWrites, [["/admin-ui/admin/providers/other", "PATCH"], ["/admin-ui/admin/providers", "POST"]]);
dom.window.close();
console.log("ok - provider drafts survive unrelated writes and a failed refresh reports a successful save");

{
  const owner = { name: "Inference A", provider: "vllm", enabled: true, service_name: "gpu-a", fallback_when_disabled: false };
  const assigned = { ...inventory, upstreams: { "/v1/responses": "internal-service" }, owners: { "/v1/responses": owner } };
  const options = () => access.keyProviderAccessCatalog([], services, assigned).operationOptions;
  assert.equal(options()[0].label, "Responses · Inference A");
  assert.deepEqual(access.keyProviderGrant([options()[0], catalog.serviceOptions[0]], true), {
    allowed_routes: ["/v1/responses", "/services/*"], allowed_providers: ["internal-service"], service_names: ["gpu-a"],
  });
  owner.enabled = false;
  assert.equal(options()[0].enabled, false);
  owner.fallback_when_disabled = true;
  assigned.upstreams["/v1/responses"] = "openai-compatible";
  assert.equal(options()[0].provider, "openai-compatible");
  assert.equal(options()[0].service, undefined);
}
