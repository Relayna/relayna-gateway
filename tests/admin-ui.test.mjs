import assert from "node:assert/strict";
import "./admin-ui-catalog-visuals.test.mjs";
import "./admin-ui-governance-visuals.test.mjs";
import "./admin-ui-owner-visuals.test.mjs";
import "./admin-ui-global-visuals.test.mjs";
import "./admin-ui-workflows.test.mjs";
import "./admin-ui-theme.test.mjs";
import "./admin-ui-brand.test.mjs";
import "./admin-ui-docs-brand.test.mjs";
import "./admin-ui-dark-theme.test.mjs";
import "./admin-ui-chart-theme.test.mjs";
import "./admin-ui-design-preview.test.mjs";
import "./admin-ui-litellm-policy.test.mjs";
import "./admin-ui-dialog.test.mjs";
import "./admin-ui-auth-profiles.test.mjs";
import "./admin-ui-reliability-cost.test.mjs";
import "./admin-ui-investigation.test.mjs";
import "./admin-ui-guidance.test.mjs";
import "./admin-ui-pricing.test.mjs";
import "./admin-ui-usage.test.mjs";
import { reliability } from "./admin-ui-monitoring.test.mjs";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const workspaceVersion = readFileSync(join(root, "Cargo.toml"), "utf8").match(/^version = "([^"]+)"/m)[1];
const releaseVersionPattern = `v${workspaceVersion.replaceAll(".", "\\.")}`;
const uiDir = join(root, "crates/gateway-api/src/static/admin-ui");
const sourceDir = join(root, "crates/gateway-api/admin-ui/src");
const catalogVisuals = readFileSync(join(sourceDir, "catalog-visuals.ts"), "utf8");
const { accessaRunPath } = await import(`data:text/javascript;base64,${Buffer.from(catalogVisuals).toString("base64")}`);
const html = readFileSync(join(uiDir, "index.html"), "utf8");
const deployedJs = readFileSync(join(uiDir, "app.js"), "utf8");
const sourceJs = readFileSync(join(sourceDir, "main.ts"), "utf8");
// Source-level behavior assertions must not depend on Rollup's internal symbol
// naming. The deployed bundle remains part of endpoint-contract coverage below.
const js = `${sourceJs}\n${deployedJs}`;
const css = readFileSync(join(uiDir, "app.css"), "utf8");
const microsoftSignInSvg = readFileSync(join(uiDir, "microsoft-sign-in.svg"), "utf8");

function test(name, fn) {
  try {
    fn();
    console.log(`ok - ${name}`);
  } catch (error) {
    console.error(`not ok - ${name}`);
    throw error;
  }
}

function sourceFunction(name) {
  const start = sourceJs.indexOf(`function ${name}(`);
  assert.notEqual(start, -1, `missing source function ${name}`);
  const bodyStart = sourceJs.indexOf(") {", start) + 2;
  let depth = 0;
  for (let index = bodyStart; index < sourceJs.length; index += 1) {
    if (sourceJs[index] === "{") depth += 1;
    if (sourceJs[index] === "}") depth -= 1;
    if (depth === 0) return sourceJs.slice(start, index + 1);
  }
  throw new Error(`unterminated source function ${name}`);
}

test("admin portal shell exposes all release-critical views", () => {
  for (const view of ["overview", "projects", "keys", "guardrails", "audit", "providers", "routes", "services", "usage", "health", "settings"]) {
    assert.match(html, new RegExp(`data-view="${view}"`));
  }
  assert.match(
    html,
    /data-view="overview"[\s\S]*data-view="traffic"[\s\S]*data-view="usage"[\s\S]*data-view="health"[\s\S]*data-view="projects"[\s\S]*data-view="services"[\s\S]*data-view="providers"[\s\S]*data-view="routes"[\s\S]*data-view="keys"[\s\S]*data-view="guardrails"[\s\S]*data-view="audit"[\s\S]*data-view="settings"/,
  );
  assert.match(html, /id="operator-token"/);
  assert.match(html, /id="rotate-token"/);
  assert.match(html, new RegExp(`aria-label="Current Relayna Gateway version"[\\s\\S]*${releaseVersionPattern}`));
  assert.match(js, new RegExp(`Release target[\\s\\S]*${releaseVersionPattern}`));
});

test("portal uses Entra BFF sessions and preserves explicit break-glass access", () => {
  assert.match(sourceJs, /const state = \{\s*view: "overview",/);
  assert.match(html, /id="entra-sign-in"[\s\S]*src="\/admin-ui\/microsoft-sign-in\.svg"[\s\S]*alt="Sign in with Microsoft"/);
  assert.match(html, /Sign in with your work or school account/);
  assert.doesNotMatch(html, /Sign in with Microsoft Entra ID/);
  assert.match(microsoftSignInSvg, /width="215" height="41" viewBox="0 0 215 41"/);
  assert.match(microsoftSignInSvg, /fill="#f25022"[\s\S]*fill="#00a4ef"[\s\S]*fill="#7fba00"[\s\S]*fill="#ffb900"/);
  assert.match(html, /class="break-glass-login"/);
  assert.match(html, /id="access-state-sign-out"[^>]*>Sign out and switch account/);
  assert.match(html, /Route intelligence\. Keep control\./);
  assert.match(html, /Your identity tokens stay server-side/);
  assert.match(css, /\.login-primary img[\s\S]*width: 215px[\s\S]*height: auto/);
  assert.match(css, /\.login-primary \{[\s\S]*width: 100%[\s\S]*justify-content: center/);
  assert.match(css, /\.nav-groups \{[\s\S]*align-content: start/);
  assert.match(css, /\.login-shell[\s\S]*grid-template-columns: minmax\(430px, 56fr\) minmax\(420px, 44fr\)/);
  assert.match(css, /@media \(max-width: 760px\)[\s\S]*\.login-shell \{[\s\S]*display: block/);
  assert.match(js, /\/admin-ui\/auth\/config/);
  assert.match(js, /\/admin-ui\/auth\/session/);
  assert.match(js, /\/admin-ui\/auth\/logout/);
  assert.match(sourceJs, /logoutUrl = result\?\.logout_url \?\? null/);
  assert.match(sourceJs, /if \(logoutUrl\) location\.assign\(logoutUrl\)/);
  assert.match(sourceJs, /#access-state-sign-out"\)\.addEventListener\("click", signOut\)/);
  const accessState = sourceFunction("renderAccessState");
  assert.match(accessState, /\.break-glass-login"\)\.classList\.remove\("hidden"\)/);
  assert.match(accessState, /#access-state-sign-out"\)\.classList\.remove\("hidden"\)/);
  assert.match(js, /"x-csrf-token": state\.session\.csrf_token/);
  assert.match(js, /session\.member\.status !== "active"/);
  assert.match(sourceJs, /const returnTo = `\$\{location\.pathname\}\$\{location\.hash\}`/);
  assert.doesNotMatch(sourceJs, /location\.hash \|\| "#\/my-projects"/);
  assert.doesNotMatch(js, /sessionStorage\.setItem\([^,]+,\s*.*id_token/);
});

test("admin members and managed identities expose exact service bindings", () => {
  for (const view of ["members", "managed-identities"]) {
    assert.match(html, new RegExp(`data-view="${view}"`));
  }
  assert.match(js, /async function members\(\)/);
  assert.match(js, /\/admin-ui\/admin\/members/);
  assert.match(js, /data-membership-form/);
  assert.match(js, /option\("viewer", "viewer"\)/);
  assert.match(js, /option\("owner", ""\)/);
  assert.match(js, /async function managedIdentities\(\)/);
  assert.match(js, /\/admin-ui\/admin\/managed-identities/);
  assert.match(js, /gateway\.monitor\.read/);
});

test("service-owner workspace uses scoped owner APIs and responsive dashboards", () => {
  for (const view of ["my-services", "service-dashboard"]) {
    assert.match(html, new RegExp(`data-view="${view}"`));
  }
  assert.match(html, /id="workspace-select"/);
  assert.match(js, /async function myServices\(\)/);
  assert.match(js, /api\("\/owner\/v1\/services"\)/);
  assert.match(js, /async function serviceDashboard\(\)/);
  assert.match(js, /\/owner\/v1\/services\/\$\{encodeURIComponent\(serviceName\)\}\/dashboard/);
  assert.match(js, /\/owner\/v1\/services\/\$\{encodeURIComponent\(serviceName\)\}\/events\?\$\{eventsQuery\}/);
  assert.match(js, /id="owner-incident-chart" role="img"/);
  assert.match(js, /function renderOwnerIncidentChart\(rows, markers\)/);
  assert.match(js, /Error rate \(%\)/);
  assert.match(js, /P95 latency \(ms\)/);
  assert.match(js, /Version \$\{version\} first observed by Gateway/);
  for (const control of ["owner-range-select", "owner-outcome-select", "owner-status-select"]) {
    assert.match(js, new RegExp(`id="${control}"`));
  }
  for (const range of ["6h", "24h", "7d"]) assert.match(js, new RegExp(`option\\("${range}"`));
  assert.match(js, /data-owner-page="previous"/);
  assert.match(js, /data-owner-page="next"/);
  assert.match(js, /data-owner-request/);
  assert.match(js, />View details<\/button>/);
  assert.match(js, /async function openOwnerRequestDetails\(event\)/);
  assert.match(js, /\/requests\/\$\{encodeURIComponent\(requestId\)\}/);
  assert.match(js, /restoreFocus: trigger/);
  assert.match(js, /owner-request-drawer/);
  assert.match(js, /no proxy debug bundle was captured/);
  assert.match(js, /badge\(row\.status, row\.status === "success" \? "good" : "bad"\)/);
  const serviceDashboardSource = sourceFunction("serviceDashboard");
  assert.match(serviceDashboardSource, /const generation = \+\+ownerDashboardGeneration/);
  assert.match(serviceDashboardSource, /if \(isStale\(\)\) return/);
  assert.match(serviceDashboardSource, /statusCodes\.push\(state\.ownerDashboardFilters\.statusCode\)/);
  assert.match(css, /\.owner-dashboard-grid/);
  assert.match(css, /\.owner-service-grid/);
  assert.match(css, /\.owner-incident-chart-wrap/);
  assert.match(css, /\.owner-request-filters/);
  assert.match(css, /\.owner-request-drawer/);
  assert.match(css, /@media \(max-width: 700px\)[\s\S]*\.owner-dashboard-grid/);
});

test("project-owner workspace uses exact project APIs and the shared monitoring role", () => {
  for (const view of ["my-projects", "project-dashboard"]) {
    assert.match(html, new RegExp(`data-view="${view}"`));
  }
  assert.match(sourceJs, /state\.session\?\.project_memberships\?\.length/);
  assert.match(js, /async function myProjects\(\)/);
  assert.match(js, /api\("\/owner\/v1\/projects"\)/);
  assert.match(js, /async function projectDashboard\(\)/);
  assert.match(js, /\/owner\/v1\/projects\/\$\{encodeURIComponent\(projectId\)\}\/dashboard/);
  assert.match(js, /\/owner\/v1\/projects\/\$\{encodeURIComponent\(projectId\)\}\/events\?\$\{eventsQuery\}/);
  assert.match(sourceJs, /usageEventsTable\(events\.rows \|\| \[\], \{ ownerProject: projectId \}\)/);
  assert.match(sourceJs, /\/admin-ui\/admin\/managed-identity-projects/);
  assert.match(sourceJs, /The same <code>gateway\.monitor\.read<\/code> app role is narrowed to one exact project/);
  assert.match(sourceJs, /data-project-membership-form/);
  const projectDashboardSource = sourceFunction("projectDashboard");
  assert.match(projectDashboardSource, /const generation = \+\+ownerDashboardGeneration/);
  assert.match(projectDashboardSource, /Project incident signals/);
  assert.match(projectDashboardSource, /Service usage/);
});

test("admin portal exposes responsive operator navigation and accessible workflows", () => {
  for (const marker of [
    'class="skip-link"',
    'id="nav-toggle"',
    'id="command-trigger"',
    'id="governed-change-trigger"',
    'id="last-refreshed"',
    'id="content" tabindex="-1"',
    'role="dialog" aria-modal="true"',
  ]) {
    assert.match(html, new RegExp(marker));
  }
  for (const behavior of [
    "function mountDialog",
    'window.addEventListener("hashchange"',
    'setAttribute("aria-current", "page")',
    "function showCommandPalette",
    "function openNavigation",
    "function formSection",
    'id="overview-chart" role="img"',
    "new Chart",
  ]) {
    assert.match(js, new RegExp(behavior.replace(/[()]/g, "\\$&")));
  }
  for (const style of [".nav-backdrop", ".command-palette", ".form-section", ".sticky-form-actions", ".overview-chart-wrap"]) {
    assert.match(css, new RegExp(style.replace(".", "\\.")));
  }
  assert.match(css, /@media \(max-width: 920px\)/);
});

test("command palette respects the active workspace and keeps rows readable", () => {
  assert.match(js, /const ownerViewIds = new Set\(\["my-services", "service-dashboard", "my-projects", "project-dashboard"\]\)/);
  assert.match(js, /function commandViewsForWorkspace\(\)/);
  assert.match(js, /const commands = commandViewsForWorkspace\(\)/);
  assert.match(js, /state\.workspace === "owner"/);
  assert.match(css, /\.command-palette\s*\{[^}]*overflow:\s*hidden/s);
  assert.match(css, /\.command-list\s*\{[^}]*grid-auto-rows:\s*minmax\(48px, auto\)/s);
  assert.match(css, /\.command-item\s*\{[^}]*white-space:\s*normal/s);
  assert.match(css, /\.command-item > span\s*\{[^}]*min-width:\s*0/s);
});

test("admin portal calls the expected gateway admin APIs", () => {
  for (const endpoint of [
    "/admin-ui/admin/usage/summary",
    "/admin-ui/admin/usage/sections/",
    "/admin-ui/admin/gateway/status",
    "/admin-ui/admin/traffic/cluster",
    "/admin-ui/admin/usage/events",
    "/admin-ui/admin/usage/filter-values",
    "/admin-ui/admin/provider-health",
    "/admin-ui/admin/provider-health/check",
    "/admin-ui/admin/provider-health/state",
    "/admin-ui/admin/audit-events",
    "/admin-ui/admin/tasks",
    "/admin-ui/admin/projects",
    "/admin-ui/admin/providers",
    "/admin-ui/admin/providers/litellm-credentials",
    "/admin-ui/admin/providers/litellm-passthrough",
    "/admin-ui/admin/openai-routes",
    "/admin-ui/admin/anthropic-routes",
    "/admin-ui/admin/keys",
    "/admin-ui/admin/policy/simulate",
    "/admin-ui/admin/policy-layers",
    "/admin-ui/admin/guardrails",
    "/admin-ui/admin/guardrails/executions?limit=50",
    "/admin-ui/admin/guardrails/summary",
    "/admin-ui/admin/services",
    "/admin-ui/admin/studio/connection",
    "/admin-ui/admin/studio/connection/test",
    "/admin-ui/admin/studio/services",
    "/admin-ui/admin/auth/front-door",
    "/admin-ui/admin/services/sync",
    "/admin-ui/admin/services/import/preview",
    "/admin-ui/admin/services/import/activate",
    "/admin-ui/admin/services/import/versions",
    "/admin-ui/admin/services/import/rollback",
    "/admin-ui/admin/debug-bundles",
    "/admin-ui/admin/operator-token/rotate",
    "/admin-ui/readyz",
  ]) {
    assert.ok(deployedJs.includes(endpoint), `expected app.js to call ${endpoint}`);
  }
});

test("admin portal surfaces async action failures", () => {
  assert.match(js, /function handleAsync\(handler\)/);
  assert.match(js, /className = "message-box"/);
  assert.match(js, /data-close-message/);
  assert.match(css, /\.message-box/);
  assert.doesNotMatch(html, /id="notice"/);
  for (const handler of [
    "createProject",
    "createKey",
    "submitService",
    "patchService",
    "saveStudioConnection",
    "submitGuardrail",
  ]) {
    assert.match(js, new RegExp(`handleAsync\\(${handler}\\)`));
  }
});

test("guardrails view exposes catalog CRUD drawer controls", () => {
  assert.match(js, /New guardrail/);
  assert.match(js, /function guardrailDrawer\(guardrail\)/);
  assert.match(js, /id="guardrail-form"/);
  assert.match(js, /data-guardrail-edit/);
  assert.match(js, /data-guardrail-action="delete"/);
  assert.match(js, /method: creating \? "POST" : "PATCH"/);
  assert.match(js, /method: "DELETE"/);
  assert.match(js, /\/admin\/guardrails\/\$\{encodeURIComponent\(name\)\}/);
  assert.match(js, /\/admin\/guardrails\/\$\{encodeURIComponent\(formElement\.dataset\.guardrailName\)\}/);
  assert.match(js, /name="bearer_token" type="password"/);
  assert.match(js, /name="clear_token" type="checkbox"/);
  assert.match(js, /providerKind === "built_in"/);
  assert.match(js, /name="runtime_config"/);
  assert.match(js, /runtime_config: runtimeConfig/);
  assert.match(css, /\.guardrail-workspace/);
  assert.match(css, /\.guardrail-form/);
});

test("virtual keys expose per-guardrail config override controls", () => {
  assert.match(js, /function guardrailOverrideControls\(overrides = \{\}, selectedNames = \[\]\)/);
  assert.match(js, /function activeConfigurableGuardrails\(policy = \{\}\)/);
  assert.match(js, /function updateGuardrailOverrideControls\(form\)/);
  assert.match(js, /guardrail_config_overrides/);
  assert.match(js, /name="guardrail_override_names"/);
  assert.match(js, /data-guardrail-overrides/);
  assert.match(js, /Select mandatory or optional guardrails before setting config overrides/);
  assert.match(js, /class="check guardrail-override-toggle"/);
  assert.match(js, /<details>/);
  assert.match(js, /<summary>Config schema<\/summary>/);
  assert.match(js, /updateGuardrailOverrideControls\(form\)/);
  assert.match(js, /guardrail_override_forbidden/);
  assert.match(js, /invalid_guardrail_override/);
  assert.match(js, /JSON\.parse\(form\.get\(`guardrail_override_\$\{name\}`\) \|\| "\{\}"\)/);
  assert.match(css, /\.guardrail-override-toggle/);
  assert.match(css, /\.guardrail-override-row details/);
});

test("settings view configures studio connection without exposing token values", () => {
  assert.match(js, /async function settings\(\)/);
  assert.match(js, /\/admin\/studio\/connection/);
  assert.match(js, /\/admin\/studio\/connection\/test/);
  assert.match(js, /name="token" type="password"/);
  assert.match(js, /token_configured/);
  assert.match(js, /Check Settings for the Studio connection/);
  assert.doesNotMatch(js, /state\.studioConnection\.token\b/);
});

test("settings view configures Entra ID and Apigee front-door auth", () => {
  assert.match(js, /\/admin\/auth\/front-door/);
  assert.match(js, /name="entra_enabled" type="checkbox"/);
  assert.match(js, /name="apigee_trusted_header_enabled" type="checkbox"/);
  assert.match(js, /name="issuer" type="url"/);
  assert.match(js, /Application ID \/ token audience/);
  assert.match(js, /placeholder="gateway\.invoke"/);
  assert.match(js, /name="required_scope"/);
  assert.match(js, /name="allowed_groups"/);
  assert.match(js, /name="apigee_trusted_header_secret" type="password"/);
  assert.match(js, /secret_configured/);
  assert.match(js, /function apigeeSecretPlaceholder\(\)/);
  assert.match(js, /Re-enter secret to persist environment settings/);
  assert.match(js, /Re-enter the Apigee secret before saving environment-backed trusted-header settings/);
  assert.doesNotMatch(js, /state\.authSettings\.apigee\.secret\b/);
});

test("admin portal uses structured project and provider controls", () => {
  assert.match(js, /async function projects\(\)/);
  assert.match(js, /async function providers\(\)/);
  assert.match(js, /function projectOptions\(selected = ""\)/);
  assert.match(js, /function projectServiceForm\(project\)/);
  assert.match(js, /data-project-services-form/);
  assert.match(js, /serviceSelectionControl\(project\.service_names \|\| \[\], "service_names", "Project services"\)/);
  assert.match(js, /service_names: form\.getAll\("service_names"\)/);
  assert.match(js, /function providerPolicySelect\(selected = \[\], neutral = false\)/);
  assert.match(js, /name="allowed_providers" type="checkbox"/);
});

test("providers view configures LiteLLM credential headers and mappings without rendering secrets", () => {
  assert.match(js, /credential_header_mode/);
  assert.match(js, /credential_header_value_format/);
  assert.match(js, /authorization_bearer/);
  assert.match(js, /custom_header/);
  assert.match(js, /bearer/);
  assert.match(js, /x-litellm-api-key/);
  assert.match(js, /Use raw for headers like x-litellm-api-key/);
  assert.match(js, /x-litellm-key usually needs bearer/);
  assert.match(js, /async function updateProviderAuthSettings\(event\)/);
  assert.match(js, /async function saveLiteLlmCredentialMapping\(event\)/);
  assert.match(js, /async function liteLlmCredentialMappingAction\(event\)/);
  assert.match(js, /async function saveLiteLlmPassthroughSettings\(event\)/);
  assert.match(js, /\/admin\/providers\/litellm-credentials/);
  assert.match(js, /\/admin-ui\/admin\/providers\/litellm-passthrough/);
  assert.match(js, /name="timeout_ms"/);
  assert.match(js, /name="max_request_body_bytes"/);
  assert.match(js, /name="max_response_body_bytes"/);
  assert.match(js, /LiteLLM passthrough/);
  assert.match(js, /Exposure risk/);
  assert.match(js, /credential_configured/);
  assert.match(js, /name="credential" type="password"/);
  assert.doesNotMatch(js, /row\.credential_secret/);
});

test("routes view exposes canonical provider route modes", () => {
  assert.match(js, /managed_by_gateway/);
  assert.match(js, /direct_litellm_passthrough/);
  assert.match(js, /OpenAI-compatible and rerank routes/);
  assert.match(sourceJs, /mountRouteConfiguration/);
  assert.match(js, /Anthropic Claude routes/);
  assert.match(css, /\.route-logo\.openai/);
  assert.match(css, /\.route-logo\.anthropic/);
  assert.match(js, /class="inline-form route-config-form"/);
  assert.match(js, /Mode<select name="mode"/);
  assert.match(js, /Timeout ms<input name="timeout_ms"/);
  assert.match(js, /Max request bytes<input name="max_request_body_bytes"/);
  assert.match(js, /Max response bytes<input name="max_response_body_bytes"/);
  assert.match(css, /\.route-config-form/);
  assert.match(css, /\.route-config-field/);
  assert.match(js, /async function saveOpenAiRouteMode\(event\)/);
  assert.match(js, /\/admin-ui\/admin\/openai-routes\/\$\{routeId\}\/config/);
  assert.match(js, /async function saveAnthropicRouteMode\(event\)/);
  assert.match(js, /\/admin-ui\/admin\/anthropic-routes\/\$\{routeId\}\/config/);
  assert.match(js, /data-service-route-timeout-form/);
  assert.match(js, /function serviceRouteTimeoutForm\(row\)/);
  assert.match(js, /async function saveServiceRouteTimeout\(event\)/);
  assert.match(js, /\/admin-ui\/admin\/services\/\$\{serviceName\}/);
  assert.match(js, /JSON\.stringify\(\{ timeout_ms: timeoutMs \}\)/);
  assert.match(js, /Timeout must be a whole number between 1 and 600000 ms\./);
  assert.match(js, /function routeConfigPayload\(form\)/);
  assert.match(js, /max_request_body_bytes: nullableNumber\(form\.get\("max_request_body_bytes"\)\)/);
  assert.match(js, /max_response_body_bytes: nullableNumber\(form\.get\("max_response_body_bytes"\)\)/);
});

test("key names are escaped in forms and inventory, submitted on create/edit and shown in selectors", () => {
  const escape = value => String(value ?? "").replace(/[&<>"']/g, char => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[char]));
  const ownership = new Function('attr','projectOptions','serviceSelectionControl', `return (${sourceFunction('keyOwnershipFields')});`)(escape, () => '', () => '');
  assert.match(ownership(), /Key name \(optional\)/);
  assert.match(ownership(), /name="key_name" maxlength="120" value=""/);
  const malicious = '<img src=x onerror=alert(1)>"';
  assert.ok(ownership({name:malicious}).includes(escape(malicious)));
  assert.ok(!ownership({name:malicious}).includes('<img'));
  const render = new Function('table','esc','keyOwnerLabel','listValue','keyStatus','keyExpiry','keyPolicySummary','time','keyLifecycleActions', `return (${sourceFunction('keyTable')});`)((headers, rows)=>rows, escape, ()=>'',()=>'',()=>'',()=>'',()=>'',()=>'',()=>'');
  const namedKey = render([{name:malicious,key_prefix:'rk_safe'}])[0][0];
  assert.ok(namedKey.includes(escape(malicious)));
  assert.doesNotMatch(namedKey, /<img/);
  const unnamedKey = render([{name:null,key_prefix:'rk_safe'}])[0][0];
  assert.match(unnamedKey, /Virtual key<\/strong>/);
  assert.match(unnamedKey, /<code>rk_safe<\/code>/);
  const label = new Function('state', `return (${sourceFunction('keyName')});`)({keys:[{id:'named',name:'Production',key_prefix:'rk_1'},{id:'unnamed',key_prefix:'rk_2'}]});
  assert.equal(label('named'),'Production (rk_1)');
  assert.equal(label('unnamed'),'rk_2');
  assert.equal(label('missing'),'missing');
});

for (const handler of ['createKey', 'patchKey']) {
  for (const [input, expected] of [['  Production automation  ', 'Production automation'], ['', null], ['   ', null], ['ทีมงาน', 'ทีมงาน']]) {
    let sent;
    const form = new Map([['key_name', input], ['owner_type', 'individual'], ['no_expires_at', 'on']]);
    form.getAll = () => [];
    const submit = new Function('FormData','guardrailPolicyBody','policyBody','isoDate','confirmAction','projectName','api','closeContentDrawer','state','setNotice','keys','showRawToken', `return async ${sourceFunction(handler)};`)(
      function () { return form; }, () => ({}), () => ({}), () => null, async () => true, () => '',
      async (path, options) => { sent = {path, ...options, body: JSON.parse(options.body)}; return {raw_key:'test-only'}; },
      () => {}, {}, () => {}, async () => {}, () => {},
    );
    await submit({preventDefault() {}, target:{dataset:{keyId:'existing-id'}}});
    assert.equal(sent.body.name, expected);
    assert.equal(sent.method, handler === 'createKey' ? 'POST' : 'PATCH');
    assert.equal(sent.path, handler === 'createKey' ? '/admin-ui/admin/keys' : '/admin-ui/admin/keys/existing-id');
  }
}
console.log('ok - key create/edit submit trimmed aliases and explicit clear values');

test("virtual keys use explicit owner and service selection controls", () => {
  assert.match(js, /function keyOwnershipFields\(key = null\)/);
  assert.match(js, /name="owner_type"/);
  assert.match(js, /value="project"/);
  assert.match(js, /value="individual"/);
  assert.match(js, /function openServiceSelectionPicker\(trigger\)/);
  assert.match(js, /function serviceSelectionControl\(selected = \[\], name = "service_names", title = "Select services"\)/);
  assert.match(js, /data-service-picker/);
  assert.match(js, /service_names: form\.get\("owner_type"\) === "individual" \? form\.getAll\("service_names"\) : \[\]/);
});

test("virtual keys use guardrail picker controls for key guardrail policy", () => {
  assert.match(js, /function guardrailSelectionControl\(selected = \[\], name, title = "Select guardrails"\)/);
  assert.match(js, /function openGuardrailSelectionPicker\(trigger\)/);
  assert.match(js, /function guardrailPickerTable\(rows, selected\)/);
  assert.match(js, /data-guardrail-picker/);
  assert.match(js, /data-selection-label="guardrails"/);
  assert.match(js, /No \$\{esc\(label\)\} selected/);
  assert.match(js, /guardrail_name" type="checkbox"/);
  assert.match(js, /mandatory_guardrails: form\.getAll\("mandatory_guardrails"\)/);
  assert.match(js, /optional_guardrails: form\.getAll\("optional_guardrails"\)/);
  assert.match(js, /const forbidden = form\.getAll\("forbidden_guardrails"\)/);
  assert.match(css, /\.guardrail-picker-table table/);
});

test("routes view includes service route registrations", () => {
  assert.match(js, /Registered service routes/);
  assert.match(js, /function serviceRouteTable\(rows\)/);
  assert.match(js, /route_pattern/);
  assert.match(js, /allowed_methods/);
});

test("service methods use explicit checkbox controls", () => {
  assert.match(js, /function methodSelect\(selected = \[\]\)/);
  assert.match(js, /class="checkbox-group"/);
  assert.match(js, /name="allowed_methods" type="checkbox"/);
  assert.match(js, /form\.getAll\("allowed_methods"\)/);
  assert.match(css, /\.checkbox-group/);
});

test("services expose route choices and cost mode guidance", () => {
  assert.match(js, /service-routes/);
  assert.match(js, /placeholder="temp-service-2"/);
  assert.match(js, /Use lowercase letters, numbers, and hyphens/);
  assert.match(js, /function serviceRouteOptions\(\)/);
  assert.match(js, /class="service-stack"/);
  assert.match(js, /Import from Studio/);
  assert.match(js, /function studioImportTable\(rows\)/);
  assert.match(js, /async function syncSelectedStudioServices\(event\)/);
  assert.match(js, /\/admin-ui\/admin\/services\/sync/);
  assert.match(js, /data-import-sync/);
  assert.match(js, /function importDiffTemplate/);
  assert.match(js, /Fixed records the configured estimate per request/);
  assert.match(js, /Passthrough records provider-reported response cost/);
  assert.match(js, /function pricingRulesEditor\(rules\)/);
  assert.match(js, /data-pricing-rule-editor/);
  assert.match(js, /name="pricing_rules"/);
  assert.match(js, /data-pricing-rule-action="add"/);
  assert.match(js, /data-pricing-rule-field="json_pointer"/);
  assert.match(js, /Use JSON Pointer selectors such as \/model or \/payload\/page_count/);
  assert.match(js, /function openApiEndpointPricingEditor\(service\)/);
  assert.match(js, /name="endpoint_pricing_rules"/);
  assert.match(js, /openapi_source_path: patch \? nullableString/);
  assert.match(js, /data-openapi-action="preview"/);
  assert.match(js, /\/openapi\/preview/);
  assert.match(js, /\/openapi\/sync/);
  assert.match(js, /New Relayna endpoints default to none/);
  assert.match(js, /does not forward service credentials/);
  assert.doesNotMatch(js, /<label>Pricing rules<textarea/);
  assert.match(css, /\.pricing-rule-row/);
  assert.match(css, /\.service-stack/);
  assert.match(css, /\.help/);
});

test("studio import modal constrains and scrolls wide service tables", () => {
  assert.match(js, /class="modal-form"/);
  assert.match(js, /class="modal-scroll"/);
  assert.match(js, /studio-import-table/);
  assert.match(js, /service-picker-table/);
  assert.match(css, /\.modal-scroll/);
  assert.match(css, /max-height: calc\(100vh - 32px\)/);
  assert.match(css, /\.studio-import-table table/);
  assert.match(css, /\.service-picker-table table/);
});

test("usage view exposes project key service and route drilldown filters", () => {
  assert.match(js, /api\("\/admin-ui\/admin\/projects"\)/);
  assert.match(js, /api\("\/admin-ui\/admin\/keys"\)/);
  assert.match(js, /api\("\/admin-ui\/admin\/services"\)/);
  for (const field of ["project_id", "key_id", "service", "route", "method", "endpoint", "provider", "model", "task_id", "run_id", "trace_id", "status", "status_code", "time_preset", "from", "to", "interval", "min_cost_usd", "breakdown_limit", "sort_by", "limit"]) {
    assert.match(js, new RegExp(`name="${field}"`));
  }
  for (const preset of ["last_1h", "last_6h", "last_24h", "last_7d", "last_30d", "today", "yesterday", "this_week", "this_month", "custom"]) {
    assert.match(js, new RegExp(`value="${preset}"`));
  }
  assert.match(js, /type="datetime-local"/);
  assert.match(js, /query\.set\("from", range\.from\)/);
  assert.match(js, /query\.set\("to", range\.to\)/);
  assert.match(js, /query\.set\("interval", interval\)/);
  assert.match(js, /Usage start time must be before the end time/);
  assert.match(js, /function usageDateRange\(form\)/);
  assert.match(js, /function usageFilterValuesQueryFromForm\(formElement = document\.querySelector\("#usage-form"\)\)/);
  assert.match(js, /const filterQuery = usageFilterValuesQueryFromForm\(/);
  assert.match(sourceJs, /filterQuery\.set\("field", field\)/);
  assert.match(sourceJs, /filterQuery\.set\("q", input\.value\.trim\(\)\)/);
  assert.match(js, /\/admin-ui\/admin\/usage\/summary/);
  assert.match(js, /\/admin-ui\/admin\/usage\/events/);
  assert.match(js, /\/admin-ui\/admin\/usage\/filter-values/);
  assert.match(js, /\/admin-ui\/admin\/usage\/export\.\$\{format\}/);
  assert.match(js, /value="json">JSON/);
  assert.match(js, /value="csv">CSV/);
  assert.match(js, /\/admin-ui\/admin\/tasks\/\$\{encodeURIComponent\(taskId\)\}\/usage/);
  assert.match(js, /async function usageExportAction\(event\)/);
  for (const field of ["export_limit", "export_from", "export_to", "export_offset"]) {
    assert.match(sourceJs, new RegExp(`name="${field}"`));
  }
  assert.match(sourceJs, /value="all">All rows \(download\)/);
  assert.match(sourceJs, /function usageExportDateRange\(form\)/);
  assert.match(sourceJs, /function usageQueryFromForm\(formElement = document\.querySelector\("#usage-form"\), \{ includeDateRange = true \} = \{\}\)/);
  assert.match(sourceJs, /const exportRange = data \? usageExportDateRange\(data\) : null;\s+const query = usageQueryFromForm\(undefined, \{ includeDateRange: !exportRange \}\);/);
  assert.match(sourceJs, /function usageExportHeaders\(\)/);
  assert.match(sourceJs, /state\.session\?\.csrf_token/);
  assert.match(sourceJs, /headers: usageExportHeaders\(\)/);
  assert.match(sourceJs, /function syncUsageExportControls\(\)/);
  assert.match(sourceJs, /button\.dataset\.usageExportAction === "preview"/);
  assert.match(sourceJs, /Export start time must be before the end time/);
  assert.match(sourceJs, /All rows requires a bounded start and end time/);
  assert.match(sourceJs, /query\.set\("stream", "true"\)/);
  assert.match(sourceJs, /response\.body\.pipeTo\(writable/);
  assert.match(sourceJs, /class="actions usage-export-actions"/);
  assert.match(css, /\.usage-export-form/);
  assert.match(css, /\.usage-export-actions/);
  assert.match(js, /GATEWAY_OPERATOR_TOKEN/);
  assert.match(js, /data-debug-request/);
  assert.match(sourceJs, /\["endpoints", "Endpoints"\]/);
  assert.match(sourceJs, /section === "project-key-services"/);
  assert.match(js, /function usageProjectKeyServiceHierarchy\(rows\)/);
  assert.match(js, /function usageProjectKeyServiceTable\(rows\)/);
  assert.match(js, /data-usage-project=/);
  assert.match(js, /data-usage-key=/);
  assert.match(js, /projectName\(projectId\)/);
  assert.match(js, /keyName\(keyId\)/);
  assert.match(js, /row\.service_name == null \? "Unattributed"/);
  assert.match(js, /row\.endpoint_template \|\| row\.endpoint_path/);
  assert.match(js, /esc\(row\.status_code\)/);
  assert.match(js, /async function loadTaskUsage\(event\)/);
  assert.match(js, /function usageTimeseriesTable\(rows\)/);
  assert.match(js, /Service timeseries/);
  assert.match(js, /function usageServiceTimeseriesTable\(rows\)/);
  assert.match(sourceJs, /section === "service-timeseries"/);
  assert.match(js, /Rows per page/);
  assert.match(js, /function resetUsagePagination\(\)/);
  assert.match(js, /function usagePagedTable\(title, section, tableMarkup, page = \{\}, rowCount = 0\)/);
  assert.match(js, /query\.set\("timeseries_limit", String\(pageSize\)\)/);
  assert.match(js, /query\.set\("service_timeseries_offset", String\(state\.usagePagination\.serviceTimeseriesOffset\)\)/);
  assert.match(js, /data-usage-page-direction="next"/);
  assert.match(css, /\.table-pager/);
  assert.match(css, /\.usage-hierarchy-project/);
  assert.match(css, /\.usage-hierarchy-key/);
});

test("audit view exposes read-only operator event filters and redacted snapshots", () => {
  assert.match(js, /async function audit\(\)/);
  assert.match(js, /async function loadAuditEvents\(event\)/);
  assert.match(js, /function auditEventTable\(rows\)/);
  assert.match(js, /\/admin-ui\/admin\/audit-events/);
  for (const field of ["action", "target_type", "target_id", "actor_token_id", "limit"]) {
    assert.match(js, new RegExp(`name="${field}"`));
  }
  assert.match(js, /Before\/after/);
  assert.doesNotMatch(js, /data-audit-action/);
});

test("governance and provider intelligence controls are present", () => {
  assert.match(js, /async function policyLayerAction\(event\)/);
  assert.match(js, /data-policy-layer-action="delete"/);
  assert.match(js, /\/admin-ui\/admin\/policy-layers\/\$\{layerId\}/);
  assert.match(js, /method: "DELETE"/);
  assert.match(js, /async function saveProviderHealthState\(event\)/);
  assert.match(js, /\/admin-ui\/admin\/provider-health\/state", \{ method: "POST"/);
  assert.match(js, /data-health-state-edit/);
  assert.match(js, /active_check_ok/);
  assert.match(js, /passive_success_count/);
  assert.match(js, /circuit_state/);
});

test("virtual keys expose explicit no-expiration controls", () => {
  assert.match(js, /name="no_expires_at" type="checkbox"/);
  assert.match(js, /No expiration/);
  assert.match(js, /function keyExpiry\(key\)/);
  assert.match(js, /non-expiring/);
});

test("virtual keys expose policy simulator presets and lifecycle controls", () => {
  for (const field of [
    "preset",
    "rotation_due_at",
    "max_requests_per_day",
    "max_tokens_per_day",
    "max_cost_per_request",
    "max_request_body_bytes",
    "max_response_body_bytes",
    "allowed_hours_utc",
    "service_name",
  ]) {
    assert.match(js, new RegExp(`name="${field}"`));
  }
  assert.match(js, /developer/);
  assert.match(js, /production_worker/);
  assert.match(js, /external_partner/);
  assert.match(js, /async function simulatePolicy\(event\)/);
  assert.match(js, /data-policy-sim-service/);
  assert.match(js, /const serviceMode = provider === "internal-service" \|\| path\.startsWith\("\/services\/"\)/);
  assert.match(js, /const serviceName = serviceMode \? form\.get\("service_name"\) \|\| null : null/);
  assert.match(js, /clearPolicySimulationResult\(\)/);
  assert.match(js, /function validatePolicySimulationServicePath\(path, serviceName\)/);
  assert.match(js, /state\.services\.find\(\(item\) => item\.name === serviceName\)/);
  assert.match(js, /policySimulationPathMatchesRoutePattern\(trimmedPath, service\.route_pattern\)/);
  assert.match(js, /function policySimulationPathMatchesRoutePattern\(path, routePattern\)/);
  assert.match(js, /trimmedPath\.includes\("\*"\)/);
  assert.match(js, /trimmedPath === "\/services" \|\| trimmedPath === "\/services\/"/);
  assert.match(js, /path === prefix \|\| path\.startsWith\(`\$\{prefix\}\/`\)/);
  assert.match(js, /Path service \$\{segments\[1\]\} does not match selected service \$\{serviceName\}/);
  assert.match(js, /if \(!serviceMode && serviceSelect\) serviceSelect\.value = ""/);
  assert.match(js, /service_name: serviceName/);
  assert.match(js, /Choose a concrete service path such as/);
  assert.match(js, /Policy warnings/);
  assert.match(js, /applied_layers/);
  assert.match(js, /async function savePolicyLayer\(event\)/);
  assert.match(js, /api\("\/admin-ui\/admin\/policy\/simulate"/);
  assert.match(js, /api\("\/admin-ui\/admin\/policy-layers"/);
});

test("floating notifications auto-dismiss and still support manual close", () => {
  assert.match(js, /let noticeTimer/);
  assert.match(js, /const delay = tone === "success" \? (4000|4e3) : (9000|9e3)/);
  assert.match(js, /setTimeout\(dismiss, delay\)/);
  assert.match(js, /data-close-message/);
  assert.match(js, /mouseenter/);
  assert.match(js, /focusin/);
});

test("global overlays stay above sticky shell chrome on every view", () => {
  const cssLayer = (selector) => {
    const escapedSelector = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const layers = [...css.matchAll(new RegExp(`${escapedSelector}\\s*\\{[^}]*?z-index:\\s*(\\d+)`, "g"))].map((match) => Number(match[1]));
    assert.ok(layers.length > 0, `missing z-index for ${selector}`);
    return Math.max(...layers);
  };

  const shellLayer = Math.max(cssLayer(".global-toolbar"), cssLayer(".action-menu"), cssLayer(".nav-backdrop"), cssLayer(".sidebar"));
  assert.ok(cssLayer(".modal-backdrop") > shellLayer, "dialogs and drawers must cover the complete application shell");
  assert.ok(cssLayer(".message-box") > cssLayer(".modal-backdrop"), "notifications must remain visible above dialogs");
  assert.ok(cssLayer(".skip-link") > cssLayer(".message-box"), "the focused skip link must remain the top accessibility layer");
});

test("overview ignores clean provider health rows without a status field", () => {
  const overviewRisks = Function("reliability", `return (${sourceFunction("overviewRisks")})`)(reliability);
  const cleanRow = {
    name: "clean-provider",
    request_count: 10,
    error_count: 0,
    timeout_count: 0,
    fallback_count: 0,
  };
  assert.deepEqual(overviewRisks([cleanRow]), []);
  assert.equal(overviewRisks([{ ...cleanRow, error_count: 1 }]).length, 0);
  assert.equal(overviewRisks([{ ...cleanRow, request_count: 20, error_count: 1 }]).length, 1);
});

test("top dialog selection is independent of later section elements", () => {
  const calls = [];
  const firstBackdrop = { closeDialog: () => calls.push("first") };
  const topBackdrop = { closeDialog: (value) => calls.push(["top", value]) };
  const document = {
    querySelectorAll(selector) {
      assert.equal(selector, ".modal-backdrop");
      return [firstBackdrop, topBackdrop];
    },
  };
  const closeTopDialog = Function("document", `return (${sourceFunction("closeTopDialog")})`)(document);
  closeTopDialog(true);
  assert.deepEqual(calls, [["top", true]]);
});

test("service configuration exposes health check endpoint fields", () => {
  assert.match(js, /name="health_check_path"/);
  assert.match(js, /name="health_check_method"/);
  assert.match(js, /function healthCheckLabel\(row\)/);
  assert.match(js, /health_check_path: patch \? nullableString/);
  assert.match(js, /health_check_method: form\.get\("health_check_method"\) \|\| "GET"/);
});

test("service editor closes after a successful save", () => {
  assert.match(
    js,
    /async function patchService\(event\) \{[\s\S]*await api\(`\/admin-ui\/admin\/services\/\$\{serviceName\}`,[\s\S]*state\.editingServiceName = null;[\s\S]*await services\(\);[\s\S]*\}/,
  );
});

test("guardrail drawer closes after a successful save", () => {
  assert.match(
    js,
    /async function submitGuardrail\(event\) \{[\s\S]*await api\(path,[\s\S]*state\.editingGuardrailName = null;[\s\S]*await guardrails\(\);[\s\S]*\}/,
  );
});

test("admin portal escapes rendered user-controlled values", () => {
  assert.match(js, /function esc\(value\)/);
  for (const replacement of ["&amp;", "&lt;", "&gt;", "&quot;", "&#039;"]) {
    assert.match(js, new RegExp(replacement.replace("&", "&")));
  }
});

test("admin portal remains usable on narrow screens", () => {
  assert.match(css, /@media \(max-width: 760px\)/);
  assert.match(css, /grid-template-columns: 1fr/);
  assert.match(css, /overflow-x: auto/);
});

// DOM clears currentTarget after dispatch; confirmation resumes asynchronously.
for (const [handlerName, path] of [["deleteManagedIdentity", "managed-identities"], ["deleteManagedIdentityProject", "managed-identity-projects"]]) {
  for (const confirmed of [true, false]) {
    let settle;
    const confirmation = new Promise((resolve) => { settle = resolve; });
    const calls = [];
    const handler = new Function("confirmAction", "api", "managedIdentities", `return async ${sourceFunction(handlerName)}`)(
      () => confirmation, async (url, options) => calls.push({url, method:options.method}), async () => {},
    );
    const event = {currentTarget:{dataset:{identityId:"fixture-binding"}}};
    const pending = handler(event);
    event.currentTarget = null;
    settle(confirmed);
    await pending;
    assert.deepEqual(calls, confirmed ? [{url:`/admin-ui/admin/${path}/fixture-binding`,method:"DELETE"}] : []);
  }
  console.log(`ok - ${handlerName} retains identity across confirmation and respects cancellation`);
}

function bindProjectScope(state) {
  return new Function('state', `${sourceFunction('synchronizeProjectScope')}; return synchronizeProjectScope;`)(state);
}

const navigationSource = sourceJs.slice(sourceJs.indexOf('async function navigateToView('), sourceJs.indexOf('\nfunction syncNavigation('));
for (const outcome of ['cancel', 'pending', 'accept']) {
  const navState = {workspace:'admin',view:'projects',projectScope:'original',usageFilters:{project_id:'original',key_id:'original-key'}};
  const oldState = structuredClone(navState);
  const loc = {hash:'#/projects?project=original'};
  let shellChanges = 0;
  const env = {
    state:navState, synchronizeProjectScope:bindProjectScope(navState), pendingWrites:outcome === 'pending' ? 1 : 0,
    setNotice(){}, hasDirtyForms:()=>true, confirmAction:async()=>outcome === 'accept', clearDirtyForms(){},
    viewIds:new Set(['usage']), viewAllowed:()=>true, resetUsagePagination(){}, configurePortalShell(){shellChanges++;},
    monitoringHash:()=>`?project=${navState.projectScope}`, location:loc, history:{replaceState(){}},
    syncNavigation(){}, closeNavigation(){}, closeGovernedMenu(){}, window:{scrollTo(){}}, refresh(){},
  };
  const navigate = new Function('env', `const {${Object.keys(env).join(',')}} = env; ${navigationSource}; return navigateToView;`)(env);
  await navigate('usage',{monitoring:{projectScope:'requested',usageFilters:{project_id:'requested',key_id:'requested-key'}}});
  if (outcome === 'accept') {
    assert.equal(navState.projectScope,'requested');
    assert.equal(navState.usageFilters.key_id,'requested-key');
    assert.equal(loc.hash,'#/usage?project=requested');
    assert.equal(shellChanges,1);
  } else {
    assert.deepEqual(navState,oldState);
    assert.equal(loc.hash,'#/projects?project=original');
    assert.equal(shellChanges,0);
  }
}
console.log('ok - usage drilldown scope commits only after accepted navigation');

test('Usage breakdown buttons toggle back to all sections and retain that choice on refresh', () => {
  const state = { usageTab: 'Recent requests', usageFilters: { project_id: 'project', status: 'failure' } };
  const filtersBefore = structuredClone(state.usageFilters);
  // Minimal DOM adapter for the actual tabulateUsage handler; browser checks cover layout and keys.
  function mount() {
    const nodes = [];
    const document = { createElement(tag) {
      const node = { tag, textContent: '', hidden: false, attributes: {}, listeners: {},
        setAttribute(name, value) { this.attributes[name] = value; },
        appendChild() {}, before() {}, after() {},
        addEventListener(name, callback) { this.listeners[name] = callback; },
      };
      nodes.push(node);
      return node;
    } };
    const headings = ['Recent requests', 'By project', 'By service'].map(textContent => ({
      textContent, nextElementSibling: null, before() {}, matches: () => true,
    }));
    const root = { querySelector: () => null, querySelectorAll: () => headings };
    new Function('state', 'document', 'root', `${sourceFunction('tabulateUsage')}; tabulateUsage(root);`)(state, document, root);
    return { buttons: nodes.filter(node => node.tag === 'button'), sections: nodes.filter(node => node.tag === 'section') };
  }
  let ui = mount();
  const visible = () => ui.sections.map(section => !section.hidden);
  const pressed = () => ui.buttons.map(button => button.attributes['aria-pressed']);
  assert.deepEqual(visible(), [true, false, false]);
  for (let index = 0; index < 3; index++) {
    if (index) ui.buttons[index].listeners.click();
    assert.deepEqual(pressed(), ui.buttons.map((_, i) => String(i === index)));
    ui.buttons[index].listeners.click();
    assert.deepEqual(visible(), [true, true, true]);
    assert.deepEqual(pressed(), ['false', 'false', 'false']);
    assert.equal(state.usageTab, null);
    ui = mount();
    assert.deepEqual(visible(), [true, true, true], 'data refresh must preserve cleared selection');
  }
  ui.buttons[0].listeners.click();
  ui.buttons[2].listeners.click();
  assert.deepEqual(visible(), [false, false, true], 'switching directly selects only the new breakdown');
  assert.deepEqual(state.usageFilters, filtersBefore, 'breakdown toggles must preserve query filters');
});

{
  const paths = ["/providers", "/keys", "/projects"];
  for (const operatorToken of [true, false]) {
    const calls = [];
    const viewController = new AbortController();
    const load = new Function("token", "viewController", "api", `return async ${sourceFunction("loadAdminCatalog")}`)(
      () => operatorToken, viewController, (path, options) => new Promise((resolve) => calls.push({ path, options, resolve })),
    );
    const result = load(paths);
    if (operatorToken) {
      for (const [index, path] of paths.entries()) {
        assert.deepEqual(calls.map((call) => call.path), paths.slice(0, index + 1));
        assert.deepEqual(calls[index].options, { signal: viewController.signal, retryAuthentication: true });
        calls[index].resolve(path);
        await Promise.resolve();
      }
    } else {
      assert.deepEqual(calls.map((call) => call.path), paths);
      for (const { path, options, resolve } of calls) {
        assert.equal(options, undefined);
        resolve(path);
      }
    }
    assert.deepEqual(await result, paths);
  }
  for (const name of ["providers", "routes"]) {
    assert.match(sourceFunction(name), /await loadAdminCatalog\(\[/);
  }
}
console.log("ok - Providers and Routes serialize reads only in operator-token mode");

{
  for (const scenario of [
    { statuses: [503, 200], code: "authentication_overloaded", attempts: 2 },
    { statuses: [503, 503], code: "authentication_overloaded", attempts: 2, rejects: /authentication_overloaded/ },
    { statuses: [503], code: "authentication_overloaded", attempts: 1, cancel: true, rejects: { name: "AbortError" } },
    { statuses: [503], code: "gateway_overloaded", attempts: 1, rejects: /gateway_overloaded/ },
    { statuses: [401], code: "invalid_operator_token", attempts: 1, rejects: /invalid_operator_token/ },
  ]) {
    const sleeps = [];
    const viewController = new AbortController();
    let requests = 0;
    const env = {
      token: () => "fixture", state: {}, pendingWrites: 0,
      fetchWithTimeout: async () => {
        const status = scenario.statuses[requests++];
        return status === 200
          ? Response.json(["loaded"])
          : Response.json({ error: { code: scenario.code } }, { status, headers: { "Retry-After": "1" } });
      },
      setTimeout: (callback, delay) => {
        sleeps.push(delay);
        if (scenario.cancel) viewController.abort();
        callback();
      },
    };
    const call = new Function("env", `let { ${Object.keys(env).join(", ")} } = env; return async ${sourceFunction("api")};`)(env);
    const result = call("/catalog", { signal: viewController.signal, retryAuthentication: true });
    if (scenario.rejects) await assert.rejects(result, scenario.rejects);
    else assert.deepEqual(await result, ["loaded"]);
    assert.equal(requests, scenario.attempts);
    assert.deepEqual(sleeps, scenario.code === "authentication_overloaded" ? [1000] : []);
  }
}
console.log("ok - Catalog reads honor Retry-After once and stop on cancellation or other errors");

for (const [name, data, prefix, refreshName] of [
  ['keyAction', {keyId:'sample'}, '/keys/sample', 'keys'],
  ['providerAction', {providerId:'sample'}, '/providers/sample', 'providers'],
  ['liteLlmCredentialMappingAction', {mappingId:'sample'}, '/providers/litellm-credentials/sample', 'providers'],
  ['openaiRouteAction', {routeId:'sample'}, '/openai-routes/sample', 'routes'],
  ['anthropicRouteAction', {routeId:'sample'}, '/anthropic-routes/sample', 'routes'],
  ['serviceAction', {serviceName:'sample'}, '/services/sample', 'services'],
]) {
  for (const approved of [true, false]) {
    const calls = []; let refreshes = 0;
    const env = { confirmAction: async () => approved, api: async (path, options) => calls.push([path, options.method]), setNotice() {}, [refreshName]: async () => refreshes++ };
    const run = new Function('env', `const {${Object.keys(env).join(',')}} = env; return async ${sourceFunction(name)};`)(env);
    for (const action of ['disable', 'enable']) await run({currentTarget:{dataset:{...data, [name === 'liteLlmCredentialMappingAction' ? 'litellmMappingAction' : name]:action}}});
    assert.deepEqual(calls, approved ? [['/admin-ui/admin'+prefix+'/disable','POST'], ['/admin-ui/admin'+prefix+'/enable','POST']] : []);
    assert.equal(refreshes, approved ? 2 : 0);
  }
}
console.log('ok - resource Enable/Disable actions reverse direction, refresh state and respect Cancel');

for (const [name, path, field, datasetField, refreshName] of [
  ['toggleManagedIdentity', 'managed-identities', 'enabled', 'enabled', 'managedIdentities'],
  ['toggleManagedIdentityProject', 'managed-identity-projects', 'enabled', 'enabled', 'managedIdentities'],
  ['updateMemberAdmin', 'members', 'admin', 'memberAdmin', 'members'],
]) {
  const calls = []; let refreshes = 0;
  const env = { api: async (url, options) => calls.push([url, options.method, JSON.parse(options.body)]), setNotice() {}, [refreshName]: async () => refreshes++ };
  const run = new Function('env', `const {${Object.keys(env).join(',')}} = env; return async ${sourceFunction(name)};`)(env);
  for (const enabled of ['false', 'true']) await run({currentTarget:{dataset:{identityId:'sample',memberId:'sample',[datasetField]:enabled}}});
  assert.deepEqual(calls, [false, true].map(value => [`/admin-ui/admin/${path}/sample`, 'PATCH', {[field]:value}]));
  assert.equal(refreshes, 2);
}
console.log('ok - identity and admin-role actions send both states and refresh authoritative data');

for (const selected of ['deleted-project','another-project']) {
  const projectState = {projectScope:selected,usageFilters:{project_id:selected,key_id:'key-filter'}};
  const calls = [];
  const action = new Function('state','confirmAction','api','setNotice','projects','resetUsagePagination','persistMonitoringHash','navigateToView','synchronizeProjectScope', `return async ${sourceFunction('projectAction')}`)(
    projectState, async()=>true, async(path)=>calls.push(path), ()=>{}, async()=>{}, ()=>{}, ()=>{}, async()=>{}, bindProjectScope(projectState),
  );
  await action({currentTarget:{dataset:{projectAction:'delete',projectId:'deleted-project'}}});
  assert.deepEqual(calls,['/admin-ui/admin/projects/deleted-project']);
  assert.equal(projectState.projectScope,selected === 'deleted-project' ? '' : selected);
  assert.equal(projectState.usageFilters.key_id,selected === 'deleted-project' ? '' : 'key-filter');
}
console.log('ok - successful selected-project deletion clears its scope without clearing other selections');

for (const newProject of ['original', 'next-project', '']) {
  const filterState = {projectScope:'original',trafficFilters:{key_id:'old-key'},usageFilters:{project_id:'original',key_id:'old-key',status:'failure'}};
  let resetCount = 0;
  const apply = new Function('state','resetUsagePagination','syncProjectScope','persistMonitoringHash','synchronizeProjectScope', `${sourceFunction('applyTrafficFilters')}; return applyTrafficFilters;`)(filterState,()=>resetCount++,()=>{},()=>{},bindProjectScope(filterState));
  const submitted = {project_id:newProject,key_id:'old-key',outcome:'failures'};
  apply(submitted);
  assert.equal(submitted.key_id,newProject === 'original' ? 'old-key' : '');
  assert.equal(filterState.trafficFilters.key_id,submitted.key_id);
  assert.equal(filterState.projectScope,newProject);
  assert.equal(filterState.usageFilters.project_id,newProject);
  assert.equal(filterState.usageFilters.key_id,newProject === 'original' ? 'old-key' : '');
  assert.equal(filterState.usageFilters.status,'failure');
  assert.equal(resetCount,newProject === 'original' ? 0 : 1);
}
{
  const filterState = {projectScope:'original',trafficFilters:{key_id:'old-key'},usageFilters:{key_id:'old-key'}};
  const apply = new Function('state','resetUsagePagination','syncProjectScope','persistMonitoringHash','synchronizeProjectScope', `${sourceFunction('applyTrafficFilters')}; return applyTrafficFilters;`)(filterState,()=>{},()=>{},()=>{},bindProjectScope(filterState));
  const submitted = {project_id:'next-project',key_id:'new-key'};
  apply(submitted);
  assert.equal(submitted.key_id,'new-key','a key explicitly submitted with its new project must remain applied');
  assert.equal(filterState.usageFilters.key_id,'','stale Usage key still clears on project change');
}
console.log('ok - Traffic project changes synchronize Usage and discard cross-project key filters');

for (const newProject of ['original', 'next-project', '']) {
  const filterState = {projectScope:'original',usageFilters:{project_id:'original',key_id:'old-key'}};
  const keyField = {value:'old-key'};
  const form = {elements:{namedItem:()=>keyField}};
  class TestFormData {
    constructor() { return new Map([['project_id',newProject],['key_id',keyField.value],['status','failure']]); }
  }
  let loadedKey, persistedKey;
  const apply = new Function('state','FormData','synchronizeProjectScope','persistMonitoringHash','syncProjectScope','resetUsagePagination','loadUsage', `return async ${sourceFunction('applyUsageFilters')}`)(
    filterState,TestFormData,bindProjectScope(filterState),()=>{persistedKey=filterState.usageFilters.key_id;},()=>{},()=>{},async()=>{loadedKey=keyField.value;},
  );
  await apply({preventDefault(){},currentTarget:form,target:form});
  const expectedKey = newProject === 'original' ? 'old-key' : '';
  assert.equal(filterState.usageFilters.key_id,expectedKey);
  assert.equal(persistedKey,expectedKey);
  assert.equal(loadedKey,expectedKey);
  assert.equal(filterState.usageFilters.status,'failure');
}
console.log('ok - Usage project submissions clear the key in saved filters, URL and queried form');

const sharedScope = {projectScope:'old',usageFilters:{key_id:'old-key'},trafficFilters:{key_id:'old-key'}};
bindProjectScope(sharedScope)('created-project');
assert.equal(sharedScope.usageFilters.project_id,'created-project');
assert.equal(sharedScope.trafficFilters.project_id,'created-project');
assert.equal(sharedScope.usageFilters.key_id,'');
assert.equal(sharedScope.trafficFilters.key_id,'');
console.log('ok - shared project changes clear stale keys in both monitoring views');

const ownerChartState = {overviewWindow:'7d',ownerDashboardFilters:{range:'6h'}};
const ownerLabel = new Function('state', `${sourceFunction('ownerChartLabel')}; return ownerChartLabel;`)(ownerChartState);
const ownerBuckets = [{bucket_start:'2026-09-05T08:00:00Z'},{bucket_start:'2026-09-05T09:00:00Z'}];
assert.notEqual(ownerLabel(ownerBuckets[0]),ownerLabel(ownerBuckets[1]));
ownerChartState.ownerDashboardFilters.range = '24h';
assert.notEqual(ownerLabel(ownerBuckets[0]),ownerLabel(ownerBuckets[1]));
ownerChartState.ownerDashboardFilters.range = '7d';
ownerChartState.overviewWindow = '24h';
assert.equal(ownerLabel(ownerBuckets[0]),ownerLabel(ownerBuckets[1]));
console.log('ok - owner chart label granularity follows the owner range independently of admin range');

// Exercise the actual save handler: false must be sent when restoring verification,
// while saved Entra fields survive both transitions and conflicting modes never save.
for (const [unverified, apigee, expectedWrites] of [[true, false, 1], [false, false, 1], [true, true, 0]]) {
  const values = new Map(Object.entries({
    tenant_id: "tenant", audience: "audience", issuer: "https://issuer.example",
    oidc_discovery_url: "https://issuer.example/discovery", entra_enabled: "on",
    relayna_key_header: "x-litellm-key", accepted_algorithms: "RS256",
    ...(unverified ? { unverified_bearer_enabled: "on" } : {}),
    ...(apigee ? { apigee_trusted_header_enabled: "on" } : {}),
  }));
  const writes = [];
  const notices = [];
  const env = {
    state: { authSettings: { source: "persisted", apigee: {} } },
    FormData: class { constructor() { return values; } },
    api: async (url, request) => { writes.push({ url, body: JSON.parse(request.body) }); return {}; },
    setNotice: (...args) => notices.push(args), settings: async () => {},
    nullableText: value => value?.trim() || null,
    csv: value => value ? value.split(",") : [],
    numberOrDefault: (value, fallback) => value == null ? fallback : Number(value),
  };
  const save = new Function("env", `const {${Object.keys(env).join(",")}} = env; return async ${sourceFunction("saveAuthSettings")}`)(env);
  await save({ preventDefault() {}, target: {} });
  assert.equal(writes.length, expectedWrites);
  if (expectedWrites) {
    assert.equal(writes[0].body.unverified_bearer_enabled, unverified);
    assert.equal(writes[0].body.entra_enabled, true);
    assert.equal(writes[0].body.issuer, values.get("issuer"));
    assert.equal(writes[0].body.relayna_key_header, "x-litellm-key");
  } else {
    assert.match(notices[0][0], /Disable Apigee trusted headers/);
  }
}
console.log("ok - unverified bearer save, restoration and Apigee conflict regression");

test("endpoint access form preserves isolated audiences and channel limits", () => {
  const parse = new Function(`${sourceFunction("csv")}\n${sourceFunction("nullableString")}\n${sourceFunction("endpointAccessFromForm")}\nreturn endpointAccessFromForm;`)();
  const form = new FormData();
  assert.deepEqual(parse(form), { skip_entra: false, entra: null, accessa: null });
  form.set("endpoint_entra_mode", "required");
  form.set("accessa_enabled", "on");
  for (const [key, value] of Object.entries({ endpoint_audience: " api://accessa ", endpoint_scopes: "run, read", endpoint_roles: "invoke", endpoint_groups: "staff", accessa_app: "tara", accessa_channel: "web", socket_idle_ms: "30000", socket_connections: "10", socket_key_connections: "2", socket_frame_bytes: "4096" })) form.set(key, value);
  assert.deepEqual(parse(form), {
    skip_entra: false,
    entra: { audience: "api://accessa", required_scopes: ["run", "read"], required_roles: ["invoke"], allowed_groups: ["staff"], allow_apigee: false },
    accessa: { app: "tara", channel: "web", idle_timeout_ms: 30000, max_connections: 10, max_connections_per_key: 2, max_frame_bytes: 4096 },
  });
  form.delete("endpoint_audience");
  assert.deepEqual(parse(form).entra, { required_scopes: ["run", "read"], required_roles: ["invoke"], allowed_groups: ["staff"], allow_apigee: false });
  form.set("forward_user_token", "on");
  form.set("user_token_header", "X-Employee-JWT");
  assert.deepEqual(parse(form).user_token_forwarding, {enabled:true,header:"x-employee-jwt"});
  form.delete("forward_user_token");
  form.set("user_token_configured", "true");
  assert.deepEqual(parse(form).user_token_forwarding, {enabled:false,header:"x-employee-jwt"});
  form.delete("accessa_enabled");
  assert.equal(parse(form).user_token_forwarding, undefined);
  form.set("endpoint_audience", "api://internal-service");
  form.set("endpoint_apigee", "on");
  assert.equal(parse(form).accessa, null);
  assert.equal(parse(form).entra.audience, "api://internal-service");
  assert.equal(parse(form).entra.allow_apigee, true);
});


test("protocol labels distinguish Accessa run sockets from ordinary HTTP endpoints", () => {
  const render = new Function("accessaRunPath", `${sourceFunction("esc")}\n${sourceFunction("serviceProtocolSummary")}\nreturn serviceProtocolSummary;`)(accessaRunPath);
  const http = '<span class="badge">HTTP</span>';
  assert.equal(render({}), http);
  assert.equal(render({ route_pattern: "/services/internal/*", allowed_methods: ["GET"], access: { entra: { audience: "internal" } } }), http);
  const general = { route_pattern: "/services/events/*", allowed_methods: ["GET", "POST"], access: { websocket: {} } };
  assert.match(render(general), />HTTP \+ WS</);
  assert.match(render(general), /GET <code>\/services\/events\/\*<\/code>/);
  assert.equal(render({ ...general, allowed_methods: ["POST"] }), http);
  assert.equal(render({ ...general, foundry: {} }), http);
  assert.equal(render({ route_pattern: "/channel/web/v1/me", allowed_methods: ["GET"], access: { accessa: { app: null, channel: "web" } } }), http);
  const service = { route_pattern: "/app/tara/channel/web/v1/*", allowed_methods: ["GET", "POST"], access: { accessa: { app: "tara", channel: "web" } } };
  assert.match(render(service), />HTTP \+ WS</);
  assert.match(render(service), />WS<\/span> GET <code>\/app\/tara\/channel\/web\/v1\/run<\/code>/);
  assert.equal(render({ ...service, allowed_methods: ["POST"] }), http);
  assert.equal(render({ ...service, allowed_methods: undefined }), http);
  assert.equal(render({ ...service, route_pattern: "/services/alias/*" }), http);
  assert.match(render({ ...service, enabled: false }), />HTTP \+ WS</, "protocol and availability remain separate");
  const agent = { ...service, route_pattern: "/app/tara/channel/web/agent/*" };
  assert.match(render(agent), /agent\/\{agent\}\/v1\/run/);
  assert.equal(render({ ...agent, access: { accessa: { ...agent.access.accessa, http_only: true } } }), http);
  assert.equal(render({ ...service, route_pattern: "/app/tara/channel/web" }), http);
  const hostile = { ...service, route_pattern: '/app/tara/channel/<img>/v1/*', access: { accessa: { app: "tara", channel: "<img>" } } };
  assert.match(render(hostile), /&lt;img&gt;/);
  assert.doesNotMatch(render(hostile), /<img>/);
  for (const name of ["serviceTable", "serviceRouteTable", "serviceEditForm"]) assert.match(sourceFunction(name), /serviceProtocolSummary\(/);
  assert.match(sourceFunction("providerRouteTable"), />HTTP</);
});

test("general WebSocket forms preserve limits without altering Accessa or identity", () => {
  const parse = new Function(`${sourceFunction("csv")}\n${sourceFunction("nullableString")}\n${sourceFunction("endpointAccessFromForm")}\nreturn endpointAccessFromForm;`)();
  const form = new FormData();
  form.set("websocket_enabled", "on");
  for (const [name, value] of Object.entries({ websocket_idle_ms: "15000", websocket_connections: "20", websocket_key_connections: "2", websocket_frame_bytes: "4096", websocket_duration_seconds: "300" })) form.set(name, value);
  assert.deepEqual(parse(form), { skip_entra: false, entra: null, accessa: null, websocket: {
    idle_timeout_ms: 15000, max_connections: 20, max_connections_per_key: 2, max_frame_bytes: 4096, max_session_duration_seconds: 300,
  } });
  form.set("accessa_enabled", "on");
  assert.throws(() => parse(form), /Choose Accessa or general WebSocket/);
  form.delete("accessa_enabled"); form.delete("websocket_enabled");
  assert.equal(parse(form).websocket, undefined);
  const render = new Function(`${sourceFunction("esc")}\n${sourceFunction("attr")}\n${sourceFunction("websocketTransportFields")}\nreturn websocketTransportFields;`)();
  const markup = render({ websocket: { idle_timeout_ms: 15000 } }, true);
  assert.match(markup, /Caller-owned LiteLLM keys only/);
  assert.match(markup, /Relayna-governed sessions are not supported/);
  assert.match(markup, /name="websocket_idle_ms"[^>]*value="15000"/);
  assert.match(markup, /name="websocket_enabled"[^>]*checked/);
});


test("endpoint identity controls select explicit modes without retaining hidden policy", () => {
  const parse = new Function(`${sourceFunction("csv")}\n${sourceFunction("nullableString")}\n${sourceFunction("endpointAccessFromForm")}\nreturn endpointAccessFromForm;`)();
  const form = new FormData();
  form.set("endpoint_audience", "api://old");
  form.set("endpoint_scopes", "old");
  form.set("endpoint_entra_mode", "disabled");
  assert.deepEqual(parse(form), { skip_entra: true, entra: null, accessa: null });
  form.set("endpoint_entra_mode", "inherit");
  assert.deepEqual(parse(form), { skip_entra: false, entra: null, accessa: null });
  form.set("endpoint_entra_mode", "required");
  assert.equal(parse(form).entra.audience, "api://old");
  form.set("endpoint_audience", "");
  assert.deepEqual(parse(form).entra, { required_scopes: ["old"], required_roles: [], allowed_groups: [], allow_apigee: false });
  form.set("endpoint_entra_mode", "invalid");
  assert.throws(() => parse(form), /Choose a Route authentication mode/);
  form.set("endpoint_entra_mode", "disabled");
  form.set("accessa_enabled", "on");
  assert.throws(() => parse(form), /Accessa requires/);
  form.set("profiles_saved", "true");
  for (const mode of ["inherit", "required", "disabled"]) {
    form.set("endpoint_entra_mode", mode);
    assert.throws(() => parse(form), /saved authentication profiles.*not supported/);
  }
  const badge = new Function(`${sourceFunction("esc")}\n${sourceFunction("endpointIdentityBadge")}\nreturn endpointIdentityBadge;`)();
  assert.match(badge(), /Gateway setting/);
  assert.match(badge({ skip_entra: true }), /No Entra/);
  assert.match(badge({ entra: {} }), /Gateway audience/);
  assert.match(badge({ entra: { audience: "<unsafe>" } }), /&lt;unsafe&gt;/);
  assert.match(sourceFunction("routes"), /route-identities/);
  assert.match(sourceFunction("editRouteIdentity"), /method: "PUT"/);
});

test("service presets produce supported access contracts and preserve operator-owned values", () => {
  const names = ["serviceTypePresets", "suggestedServiceRoute", "applyServiceTypePreset", "updateServiceRouteSuggestion", "updateServiceTransportFields", "bindServiceTypePresets", "bindServiceTransportFields", "endpointAccessFromForm", "csv", "nullableString"];
  const api = new Function(`${names.map(sourceFunction).join("\n")}\nreturn {serviceTypePresets, applyServiceTypePreset, updateServiceRouteSuggestion, bindServiceTypePresets, endpointAccessFromForm};`)();
  const fields = {};
  const identity = { open: false };
  const fieldNames = ["service_type", "name", "route_pattern", "upstream_base_url", "credential", "cost_mode", "timeout_ms", "health_check_path", "endpoint_entra_mode", "endpoint_audience", "endpoint_scopes", "endpoint_roles", "endpoint_groups", "endpoint_apigee", "accessa_enabled", "accessa_app", "accessa_channel", "accessa_http_only", "socket_idle_ms", "socket_connections", "socket_key_connections", "socket_frame_bytes", "websocket_enabled"];
  for (const name of fieldNames) {
    const label = { hidden: false };
    fields[name] = { value: "", checked: false, events: {}, dispatchEvent(event) { this.lastEvent = event; }, closest: (tag) => tag === "details" ? identity : label, addEventListener(event, fn) { this.events[event] = fn; } };
  }
  fields.name.value = "orders";
  fields.upstream_base_url.value = "http://orders:8080";
  fields.credential.value = "operator-entered";
  fields.cost_mode.value = "fixed";
  const methods = ["GET", "POST", "PUT", "PATCH", "DELETE"].map(value => ({value, checked:false}));
  const help = {textContent:""};
  const form = {dataset:{}, elements:{namedItem:name=>fields[name]}, querySelector:()=>help, querySelectorAll:()=>methods};
  const access = () => {
    const data = new FormData();
    for (const [name, field] of Object.entries(fields)) {
      if (["accessa_enabled", "accessa_http_only", "endpoint_apigee", "websocket_enabled"].includes(name)) { if(field.checked) data.set(name,"on"); }
      else data.set(name,String(field.value));
    }
    return api.endpointAccessFromForm(data);
  };
  const select = type => { fields.service_type.value = type; api.applyServiceTypePreset(form,type); };
  api.bindServiceTypePresets(form);
  assert.equal(fields.accessa_app.closest("label").hidden,true);
  assert.equal(api.serviceTypePresets().length,9);
  for (const type of ["internal_http","relayna_http","entra_http","apigee_http","accessa_channel","accessa_agents","accessa_metadata","accessa_discovery"]) {
    select(type);
    assert.equal(fields.upstream_base_url.value,"http://orders:8080");
    assert.equal(fields.credential.value,"operator-entered");
    assert.equal(fields.cost_mode.value,"fixed");
    assert.equal(fields.endpoint_audience.value, "", "an empty field uses the Gateway audience");
    assert.equal(fields.accessa_enabled.checked,type.startsWith("accessa_"));
    if (["internal_http","relayna_http"].includes(type)) {
      assert.equal(fields.route_pattern.value,"/services/orders/*");
      assert.equal(access().entra,null);
      assert.equal(identity.open,false);
    } else {
      assert.equal(identity.open,true);
      assert.equal(Object.hasOwn(access().entra, "audience"), false);
      fields.endpoint_audience.value="api://orders";
      assert.equal(access().entra.audience,"api://orders");
      assert.equal(access().entra.allow_apigee,type==="apigee_http");
    }
    if(type==="accessa_channel") {
      assert.equal(fields.route_pattern.value,"/app/tara/channel/web/v1/*");
      assert.deepEqual(methods.filter(m=>m.checked).map(m=>m.value),["GET","POST","PUT","PATCH","DELETE"]);
      assert.equal(access().accessa.app,"tara");
      assert.equal(access().accessa.max_frame_bytes,1048576);
    }
    if(type==="accessa_agents") {
      assert.equal(fields.route_pattern.value,"/app/tara/channel/web/agent/*");
      fields.accessa_http_only.checked=true;
      assert.equal(access().accessa.http_only,true);
    }
    if(type==="accessa_metadata") {
      assert.equal(fields.route_pattern.value,"/app/tara/channel/web");
      assert.deepEqual(methods.filter(m=>m.checked).map(m=>m.value),["GET"]);
    }
    if(type==="accessa_discovery") {
      assert.equal(fields.route_pattern.value,"/channel/web/v1/me");
      assert.equal(access().accessa.app,null);
      assert.deepEqual(methods.filter(m=>m.checked).map(m=>m.value),["GET"]);
    }
  }
  fields.profiles_saved = { value: "true" };
  for (const type of ["internal_http", "entra_http", "accessa_channel"]) {
    select(type);
    assert.equal(fields.endpoint_entra_mode.value, "profiles");
    assert.equal(fields.endpoint_entra_mode.lastEvent.detail, "profiles");
    assert.equal(identity.open, true);
  }
  delete fields.profiles_saved;
  select("relayna_http");
  assert.equal(fields.health_check_path.value,"/health");
  assert.equal(fields.timeout_ms.value,120000);
  select("accessa_channel");
  fields.accessa_channel.value="mobile";
  fields.accessa_channel.events.input();
  assert.equal(fields.route_pattern.value,"/app/tara/channel/mobile/v1/*");
  fields.route_pattern.value="/custom/operator-route/*";
  fields.name.value="renamed";
  fields.name.events.input();
  assert.equal(fields.route_pattern.value,"/custom/operator-route/*");
  select("custom");
  assert.equal(fields.route_pattern.value,"/custom/operator-route/*");
  assert.equal(fields.accessa_enabled.checked,true,"custom preserves the transport");
  fields.accessa_enabled.checked=false;
  fields.accessa_enabled.events.change();
  assert.equal(fields.accessa_app.closest("label").hidden,true);
  select("internal_http");
  assert.equal(access().accessa,null,"switching away clears Accessa binding");
  assert.equal(access().entra,null,"switching away clears stale identity requirements");
  fields.name.value="";
  api.updateServiceRouteSuggestion(form);
  assert.equal(fields.route_pattern.value,"");
  fields.name.value="next";
  fields.name.events.input();
  assert.equal(fields.route_pattern.value,"/services/next/*");
});

test("Foundry verification uses the protected admin API namespace", () => {
  assert.match(sourceJs, /api\(`\/admin-ui\/admin\/providers\/\$\{provider\.id\}\/verify-connection`, \{ method: "POST" \}\)/);
  assert.match(sourceJs, /data-foundry-check=/);
});

test("provider creation has one shared entry point for every provider", () => {
  assert.match(sourceJs, /mountProviderCreate\(\{ restoreFocus: createButton, onSave: createProvider \}\)/);
  assert.doesNotMatch(sourceJs, /Add Azure Foundry|id="provider-form"/);
});


test("editing an ordinary service reveals and enables forwarding controls immediately", () => {
  const bind = new Function(`${sourceFunction("updateServiceTransportFields")}\n${sourceFunction("bindServiceTransportFields")}\nreturn bindServiceTransportFields;`)();
  const fields = new Map();
  const forwarding = {hidden:true,disabled:true};
  for (const name of ["accessa_app","accessa_channel","accessa_http_only","socket_idle_ms","socket_connections","socket_key_connections","socket_frame_bytes"]) {
    const label = {hidden:true}; fields.set(name,{closest:()=>label});
  }
  let change;
  const checkbox = {checked:false,addEventListener:(name,fn)=>{assert.equal(name,"change");change=fn;}};
  fields.set("accessa_enabled",checkbox);
  const form = {elements:{namedItem:name=>fields.get(name)},querySelector:()=>forwarding};
  bind(form);
  assert.equal(forwarding.hidden,true);
  checkbox.checked=true; change();
  assert.equal(forwarding.hidden,false);
  assert.equal(forwarding.disabled,false);
  for(const name of ["accessa_app","accessa_channel"]) assert.equal(fields.get(name).closest().hidden,false);
  checkbox.checked=false; change();
  assert.equal(forwarding.hidden,true);
  assert.equal(forwarding.disabled,true);
  assert.match(sourceFunction("services"),/bindServiceTransportFields\(document.querySelector\("#service-edit-form"\)\)/);
});
