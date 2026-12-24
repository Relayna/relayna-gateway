import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";

const source = readFileSync(new URL("../crates/gateway-api/admin-ui/src/catalog-visuals.ts", import.meta.url), "utf8");
const {
  accessaRunPath, catalogCredentialState, catalogServiceTransport, projectCatalogInsights,
  serviceCatalogInsights, routeCatalogInsights, groupProviderRoutes,
} = await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);
const main = readFileSync(new URL("../crates/gateway-api/admin-ui/src/main.ts", import.meta.url), "utf8");
function sourceFunction(name) {
  const start = main.indexOf(`function ${name}(`);
  assert.notEqual(start, -1, `${name} exists`);
  return main.slice(start, main.indexOf("\n}", start) + 2);
}
const esc = new Function(`${sourceFunction("esc")}\nreturn esc;`)();
const protocolSummary = new Function("esc", "accessaRunPath", `${sourceFunction("serviceProtocolSummary")}\nreturn serviceProtocolSummary;`)(esc, accessaRunPath);
const values = visual => visual.distribution.map(item => item.value);

{
  const projects = [
    { id: "one", service_names: ["alpha", "alpha", "beta"] },
    { id: "two", service_names: [] },
    { id: "three" },
    { id: "four", service_names: ["not-loaded"] },
  ];
  const services = [{ name: "alpha", enabled: true }, { name: "beta", enabled: false }];
  const before = JSON.stringify({ projects, services });
  const visual = projectCatalogInsights(projects, services);
  assert.deepEqual(values(visual), [2, 1, 1], "missing project links remain a separate category");
  assert.equal(visual.items[0].value, null, "missing selections cannot produce an exact distinct total");
  assert.equal(visual.items[1].value, null, "unresolved registration state cannot be presented as zero enabled");
  assert.equal(visual.items[2].value, null);
  const knownLinks = projectCatalogInsights(projects.filter(project => project.service_names), services);
  assert.equal(knownLinks.items[0].value, 3, "shared and repeated service names are counted once");
  assert.equal(knownLinks.items[2].value, 1);
  assert.equal(projectCatalogInsights(projects.slice(0, 1), services).items[1].value, 1, "the caller can supply only the selected project scope");
  assert.equal(projectCatalogInsights([], services).items[1].value, 0, "a successfully loaded empty scope is a measured zero");
  assert.deepEqual(projectCatalogInsights([], services).distribution, [], "empty inventories show an empty figure rather than empty bars");
  assert.equal(JSON.stringify({ projects, services }), before, "visual derivation never mutates fetched data");
}

{
  const services = [
    { allowed_methods: ["POST"] },
    { allowed_methods: ["GET"], route_pattern: "/services/events/*", access: { websocket: {} } },
    { allowed_methods: ["POST"], route_pattern: "/services/events/*", access: { websocket: {} } },
    { allowed_methods: ["GET"], route_pattern: "/app/tara/channel/web/v1/*", access: { accessa: { app: "tara", channel: "web" } } },
    { allowed_methods: ["GET"], route_pattern: "/channel/web/v1/me", access: { accessa: { app: null, channel: "web" } } },
    { allowed_methods: ["GET"], route_pattern: "/services/alias/*", access: { accessa: { app: "tara", channel: "web" } } },
    { allowed_methods: ["POST"], foundry: { mode: "registered_agent" } },
  ];
  for (const service of services) {
    const configured = ["websocket", "accessa-websocket"].includes(catalogServiceTransport(service));
    assert.equal(configured, protocolSummary(service).includes("HTTP + WS"), "transport analysis matches the existing service protocol contract");
  }
  assert.equal(catalogServiceTransport({}), "unknown", "missing methods do not establish a transport contract");
  assert.equal(catalogServiceTransport({ ...services[1], enabled: false }), "websocket", "configuration is independent of availability");
  const rows = services.slice(0, 4).map((service, index) => ({ ...service, name: `service-${index}`, enabled: index !== 3, sync_status: ["local", "synced", "failed", "stale"][index] }));
  rows.push({ name: "unknown" });
  const visual = serviceCatalogInsights(rows, [{ service_names: ["service-0", "service-0"] }]);
  assert.deepEqual(values(visual), [1, 1, 2, 1]);
  assert.equal(visual.items[0].value, null);
  assert.equal(visual.items[1].value, 1);
  assert.equal(visual.items[2].value, null, "unknown methods cannot become an exact WebSocket total");
  assert.equal(serviceCatalogInsights(rows.slice(0, 4), []).items[2].value, 2, "disabled but configured Accessa sockets remain in configuration coverage");
  assert.equal(serviceCatalogInsights(rows, [{}]).items[1].value, null);
}

{
  assert.equal(catalogCredentialState({ credential_configured: true }).configured, true);
  assert.equal(catalogCredentialState({ credential_configured: false }).configured, false);
  assert.deepEqual(catalogCredentialState({ service_name: "ollama", credential_configured: false }), { label: "none", tone: "neutral", configured: false });
  assert.equal(catalogCredentialState({ provider: "azure-foundry", foundry: {} }).configured, null, "unknown Azure identity methods cannot appear configured");
  assert.equal(catalogCredentialState({ provider: "azure-foundry", credential_configured: false, foundry: { method: "workload_identity" } }).tone, "neutral", "saved Azure identity is not a verified connection");
}

{
  const routes = [
    { enabled: true, mode: "managed_by_gateway" },
    { enabled: true, mode: "direct_litellm_passthrough" },
    { enabled: false, mode: "managed_by_gateway" },
    { enabled: false, mode: "direct_litellm_passthrough", inherits_wildcard: true },
    { enabled: true, mode: "future-mode" },
    {},
  ];
  const visual = routeCatalogInsights([{ provider: "litellm", openai: routes.slice(0, 3), anthropic: routes.slice(3) }], [], [{ route: "/litellm/*", access: { websocket: {} } }]);
  assert.deepEqual(values(visual), [1, 1, 1, 1, 2]);
  assert.equal(values(visual).reduce((sum, value) => sum + value, 0), routes.length);
  assert.equal(visual.items[2].value, 1);
  assert.deepEqual(visual.steps.map(step => step.label), ["Control plane", "Registered services", "Canonical APIs", "LiteLLM wildcard if allowed"]);
  const nativeVisual = routeCatalogInsights([{ provider: "anthropic", openai: [], anthropic: [routes[1]] }], [], []);
  assert.deepEqual(values(nativeVisual), [1, 0, 0, 0, 0]);
}

{
  const chat = { route: "/v1/chat/completions" };
  const messages = { route: "/v1/messages" };
  const alias = { route: "/litellm/*" };
  const serviceIdentity = { route: "/services/*" };
  const saved = { openai_routes: [chat], anthropic_routes: [messages] };
  const identities = [chat, messages, alias, serviceIdentity];
  assert.deepEqual(groupProviderRoutes({ ...saved, upstreams: {} }, identities), {
    groups: [], additionalIdentities: [serviceIdentity],
  });
  const { groups } = groupProviderRoutes({
    ...saved, upstreams: { [chat.route]: "litellm", [messages.route]: "anthropic", [alias.route]: "litellm" },
  }, identities);
  assert.deepEqual(groups, [
    { provider: "anthropic", openai: [], anthropic: [messages], aliases: [] },
    { provider: "litellm", openai: [chat], anthropic: [], aliases: [alias] },
  ]);
}

// Exercise table rendering around real forms and action attributes. The
// visual layer must not clone controls, expose input values, or remove columns.
{
  const badge = (label, tone = "neutral") => `<span class="badge ${esc(tone)}">${esc(label)}</span>`;
  const tableWrap = body => `<div class="table-wrap">${body}</div>`;
  const table = new Function("esc", "tableWrap", `${sourceFunction("table")}\nreturn table;`)(esc, tableWrap);
  const deps = {
    esc, attr: esc, badge, table, time: () => "Recorded timestamp", catalogCredentialState,
    projectIdControl: id => esc(id),
    projectGrantDetails: project => ["", esc(project.created_by_grant?.id)],
    projectServiceForm: row => `<form data-project-services-form data-project-id="${esc(row.id)}"><input name="service_names"><button>Save services</button></form>`,
    providerName: provider => provider === "litellm" ? "LiteLLM" : provider,
    mappingTargetName: row => row.target_id,
  };
  const render = name => new Function(...Object.keys(deps), `${sourceFunction(name)}\nreturn ${name};`)(...Object.values(deps));
  const hostile = '<img src=x onerror="bad()">';
  const dom = new JSDOM(render("projectTable")([{ id: "project-id", name: hostile, service_names: ["one"], created_by_grant: { id: "project-creator" } }]));
  const document = dom.window.document;
  assert.deepEqual([...document.querySelectorAll("th")].map(th => th.textContent),
    ["Project", "Managing grant", "Creator grant", "Services", "Updated", "Actions"]);
  assert.match(document.querySelector("tbody td:nth-child(3)").textContent, /project-creator/);
  const limited = new JSDOM(render("projectTable")([{ id: "project-id", name: "Limited" }]));
  assert.doesNotMatch(limited.window.document.body.textContent, /grant|Not delegated/);
  assert.equal(document.querySelectorAll("[hidden] form[data-project-services-form]").length, 1);
  assert.equal(document.querySelector('[data-project-action="usage"]').dataset.projectId, "project-id");
  assert.equal(document.querySelector('[data-project-action="delete"]').dataset.projectId, "project-id");
  assert.equal(document.querySelectorAll("img").length, 0);
  assert.ok(document.querySelector(".table-wrap"));
  document.body.innerHTML = render("providerTable")([{ id: "provider-id", name: hostile, provider: "litellm", service_name: "litellm", enabled: true, credential_configured: true }]);
  assert.equal(document.querySelectorAll("th").length, 7);
  assert.match(document.body.textContent, /\/services\/litellm\/\*/);
  assert.equal(document.querySelectorAll("form").length, 0);
  assert.equal(document.querySelectorAll("[data-provider-action]").length, 0);
  assert.equal(document.querySelector("[data-provider-settings]").dataset.providerSettings, "provider-id");
  assert.equal(document.querySelectorAll("img").length, 0);
  document.body.innerHTML = render("litellmCredentialMappingTable")([{ id: "mapping-id", scope: "project", target_id: "project-id", target_label: hostile, enabled: true, credential_configured: true }]);
  assert.equal(document.querySelectorAll("th").length, 6);
  assert.equal(document.querySelector('[data-litellm-mapping-action="disable"]').dataset.mappingId, "mapping-id");
  assert.equal(document.querySelector('[data-litellm-mapping-action="delete"]').dataset.mappingId, "mapping-id");
  assert.equal(document.querySelectorAll("img").length, 0);
  const option = (value, selected) => `<option value="${esc(value)}"${value === selected ? " selected" : ""}>${esc(value)}</option>`;
  deps.openaiRouteModeForm = new Function("attr", "option",
    `${sourceFunction("routeConfigForm")}\n${sourceFunction("openaiRouteModeForm")}\nreturn openaiRouteModeForm;`)(esc, option);
  deps.anthropicRouteModeForm = () => "";
  deps.routeIdentityControl = () => "";
  deps.state = { routeIdentities: [] };
  const audio = { route_id: "audio-transcriptions", route: "/v1/audio/transcriptions", mode: "direct_litellm_passthrough", enabled: false, inherits_wildcard: true, timeout_ms: 240000, max_request_body_bytes: 8388608 };
  const responses = { route_id: "responses", route: "/v1/responses", mode: "managed_by_gateway", enabled: true };
  document.body.innerHTML = render("providerRouteTable")([audio, responses], "openai");
  assert.match(document.body.textContent, /Uses wildcard settings/);
  assert.ok(document.querySelector('[aria-label="Enable route /v1/audio/transcriptions"]'));
  const audioForm = document.querySelector('form[data-route-id="audio-transcriptions"]');
  assert.deepEqual([...audioForm.elements.mode.options].map(option => option.value), ["direct_litellm_passthrough"]);
  assert.equal(audioForm.elements.timeout_ms.value, "240000");
  assert.equal(audioForm.elements.max_request_body_bytes.value, "8388608");
  assert.equal(document.querySelector('form[data-route-id="responses"]').elements.mode.options.length, 2);
  document.body.innerHTML = render("providerRouteTable")([audio], "openai", "openai-compatible");
  const nativeForm = document.querySelector("form");
  assert.equal(nativeForm.dataset.nativeUpstream, "true");
  assert.equal(nativeForm.elements.namedItem("mode"), null);
  assert.equal(nativeForm.elements.timeout_ms.value, "240000");
  assert.doesNotMatch(document.body.textContent, /Uses wildcard settings/);
  document.body.innerHTML = render("providerRouteTable")([responses], "openai", "openai-compatible", true);
  assert.match(document.querySelector("form").textContent, /LiteLLM WebSocket mode/);
  dom.window.close();
}

console.log("ok - catalog configuration coverage, scoped relationships, protocol contracts, unknown states, original forms, escaping and row actions");

{
  const { window } = new JSDOM("<body></body>");
  const route = "/v1/messages";
  const owner = { name: "Old", enabled: false, revision: "old-revision", fallback_when_disabled: false };
  const inventory = {
    openai_routes: [], anthropic_routes: [{ route, route_id: "messages", enabled: true, mode: "direct_litellm_passthrough" }],
    owners: { [route]: owner }, upstreams: { [route]: "internal-service" },
    connections: [
      { id: "new", provider: "vllm", service_name: "gpu", name: "Local <b>gpu</b>", routes: [route] },
      { id: "native", provider: "anthropic", name: "Anthropic", routes: [] },
    ],
  };
  const { groups } = groupProviderRoutes(inventory, []);
  assert.equal(groups[0].anthropic[0].mode, "managed_by_gateway");
  assert.equal(groups[0].anthropic[0].takeover, true);
  let request;
  let pending;
  const open = new Function("document", "FormData", "api", "showContentDrawer", "handleAsync", "esc", "attr", "providerName",
    `const routes = () => {}, setNotice = () => {};
    ${sourceFunction("ownershipRows")}
    async ${sourceFunction("saveRouteOwner")}
    ${sourceFunction("openRouteTakeover")}
    return inventory => openRouteTakeover(inventory, ownershipRows(inventory), null);`)(
    window.document, window.FormData, (path, options) => { request = [path, JSON.parse(options.body)]; },
    (_, form) => { window.document.body.append(form); return () => {}; },
    callback => event => { pending = callback(event); }, esc, esc, value => value,
  );
  open(inventory);
  const form = window.document.querySelector("form");
  assert.equal(form.querySelector("b"), null);
  assert.equal(form.checkValidity(), false);
  assert.equal(form.elements.fallback.checked, false);
  assert.equal(form.elements.disable_native_id.checked, false);
  form.elements.confirmed_path.checked = true;
  form.elements.disable_native_id.checked = true;
  form.requestSubmit();
  await pending;
  assert.deepEqual(request, ["/admin-ui/admin/provider-routes/messages/takeover", {
    action: "assign", provider_id: "new", confirmed_path: route, expected_revision: owner.revision,
    fallback_when_disabled: false, disable_native_id: "native",
  }]);
  assert.equal(form.elements.websocket, undefined);
  form.remove();
  open({openai_routes:[{route:"/v1/responses",route_id:"responses",enabled:true}],anthropic_routes:[],upstreams:{},
    connections:["blue","green"].map(service_name=>({id:"azure",service_name,provider:"azure-foundry",name:service_name,routes:["/v1/responses"]}))});
  const responses = window.document.querySelector("form");
  assert.equal(responses.elements.websocket.checked,false);
  responses.elements.connection.selectedIndex=1;
  responses.elements.connection.dispatchEvent(new window.Event("change"));
  responses.elements.websocket.checked=true;
  responses.elements.confirmed_path.checked=true;
  responses.requestSubmit();
  await pending;
  assert.deepEqual(request[1],{action:"assign",provider_id:"azure",deployment_service:"green",websocket:true,
    confirmed_path:"/v1/responses",fallback_when_disabled:false,disable_native_id:null});

}

{
  const service = { allowed_methods: ["GET", "POST"], access: { relayna_tasks: true, relayna_bridge: {} } };
  assert.match(protocolSummary(service), /Bridge.*HTTP \+ SSE/);
  assert.equal(catalogServiceTransport(service), "http");
  service.access.relayna_bridge = { websocket: {}, mcp_tasks: true };
  assert.match(protocolSummary(service), /HTTP \+ SSE \+ WS \+ MCP Tasks/);
  assert.equal(catalogServiceTransport(service), "websocket");
}
