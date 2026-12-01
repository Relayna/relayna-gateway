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
const functions = ["keyProviderAccessFields", "keyAccessOptions", "bindKeyProviderAccess", "createKey"]
  .map(name => app.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === name).getText(app))
  .join("\n");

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
  projects: [{ id: "p", service_names: ["ollama", "gpu-a"] }, { id: "empty", service_names: [] }],
  policyLayers: layers,
};
const writes = [];
const notices = [];
const confirmations = [];
const ui = new Function("document", "FormData", "access", "state", "writes", "notices", "confirmations", `
  const { keyProviderGrant, keyProviderPolicyBlocker } = access;
  const esc = value => String(value).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
  const attr = esc;
  const providerName = provider => ({ vllm: "vLLM", ollama: "Ollama", "openai-compatible": "OpenAI", anthropic: "Anthropic" }[provider] || provider);
  const formSection = (title, description, body) => '<details><summary>' + title + '</summary>' + body + '</details>';
  const keyRoutePolicyFields = () => '<input name="allowed_routes" value="/v1/chat/completions"><input type="checkbox" name="allowed_providers" value="litellm" checked>';
  const policyBody = form => ({ allowed_routes: (form.get("allowed_routes") || "").split(","),
      allowed_providers: form.getAll("allowed_providers"), allowed_models: ["configured-model"] });
  const guardrailPolicyBody = () => ({});
  const isoDate = () => null, projectName = name => name;
  const confirmAction = async (title, message) => { confirmations.push(message); return true; };
  const api = async (path, request) => { writes.push({ path, body: JSON.parse(request.body) }); return {}; };
  const setNotice = message => notices.push(message);
  const closeContentDrawer = () => {}, keys = async () => {}, showRawToken = () => {};
  ${functions}
  return { keyProviderAccessFields, bindKeyProviderAccess, createKey };
`)(document, FormData, access, state, writes, notices, confirmations);

document.body.innerHTML = `<form>
  <select name="owner_type"><option value="project">Project</option><option value="individual">Individual</option></select>
  <select name="project_id"><option value="p">Linked project</option><option value="empty">Empty project</option></select>
  <div data-owner-services><input type="hidden" name="service_names" value="advanced-service"></div>
  ${ui.keyProviderAccessFields(catalog, false)}
</form>`;
const form = document.querySelector("form");
const selected = ui.bindKeyProviderAccess(form, catalog);
const choose = (input, value) => {
  if (input.type === "checkbox") input.checked = value;
  else input.value = value;
  input.dispatchEvent(new Event("change", { bubbles: true }));
};
const option = value => [...form.querySelectorAll('input[name="key_provider_access"]')].find(input => input.value === value);
const submit = () => ui.createKey({ target: form, preventDefault() {} }, selected());

assert.equal(form.querySelector("img"), null);
assert.match(form.textContent, /OpenAI · Responses/);
assert.equal(option("operation:/v1/messages").disabled, true);
assert.equal(option("service:offline").disabled, true);
await submit();
assert.equal(writes.length, 0);
assert.match(notices.at(-1), /Choose at least one/);

choose(form.elements.include_project_services, true);
assert.match(form.querySelector("[data-project-service-list]").textContent, /\/services\/gpu-a\/\*/);
assert.match(form.querySelector("[data-key-access-review]").textContent, /Blocked by project policy/);
await submit();
assert.deepEqual(writes.at(-1).body.service_names, []);
assert.deepEqual(writes.at(-1).body.policy.allowed_providers, ["internal-service"]);
assert.match(confirmations.at(-1), /blocked by inherited policy/);
choose(form.elements.project_id, "empty");
assert.equal(form.elements.include_project_services.checked, false);
assert.equal(form.elements.include_project_services.disabled, true);

choose(form.elements.owner_type, "individual");
choose(option("service:gpu-a"), true);
choose(option("operation:/v1/responses"), true);
await submit();
assert.deepEqual(writes.at(-1).body.service_names, ["gpu-a"]);
assert.deepEqual(writes.at(-1).body.policy.allowed_routes, ["/services/*", "/v1/responses"]);
assert.deepEqual(writes.at(-1).body.policy.allowed_providers, ["internal-service", "openai-compatible"]);
assert.deepEqual(writes.at(-1).body.policy.allowed_models, ["configured-model"]);

choose(form.elements.manual_key_routing, true);
await submit();
assert.deepEqual(writes.at(-1).body.service_names, ["advanced-service"]);
assert.deepEqual(writes.at(-1).body.policy.allowed_routes, ["/v1/chat/completions"]);
assert.deepEqual(writes.at(-1).body.policy.allowed_providers, ["litellm"]);
choose(form.elements.manual_key_routing, false);
assert.deepEqual(selected().grant.service_names, ["gpu-a"]);
dom.window.close();
console.log("ok - provider access derives exact key grants, previews project inheritance and preserves manual routing");
