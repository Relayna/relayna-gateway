import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";
import "./admin-ui-monitoring-visuals.test.mjs";

let source = readFileSync(new URL("../crates/gateway-api/admin-ui/src/gateway-status.ts", import.meta.url), "utf8");
const visualsSource = readFileSync(new URL("../crates/gateway-api/admin-ui/src/monitoring-visuals.ts", import.meta.url), "utf8");
const visualsUrl = `data:text/javascript;base64,${Buffer.from(visualsSource).toString("base64")}`;
source = source.replace('"./monitoring-visuals"', JSON.stringify(visualsUrl));
const { gatewayStatusPath, selectGatewayStatus, gatewayQuantile, gatewayStatusView, gatewayCpuUtilization, mountHealthGatewayStatus, mountTrafficGatewayStatus } = await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);
const now = Date.now();
const sampled_at = new Date(now).toISOString();
const cpuSample = (usage, timestamp) => ({ instances: [{ instance_id: "cpu-fixture", sampled_at, runtime: { sampled_at_unix_ms: timestamp, process: { cgroup_cpu_usage_usec: usage, cgroup_cpu_limit_cores: 2 } } }] });
assert.equal(gatewayCpuUtilization(cpuSample(1_500_000, now), cpuSample(1_000_000, now - 1000)), 25);
assert.equal(gatewayCpuUtilization(cpuSample(1_500_000, now), null), null);
assert.equal(gatewayCpuUtilization(cpuSample(500_000, now), cpuSample(1_000_000, now - 1000)), null);
assert.equal(gatewayCpuUtilization(cpuSample(1_500_000, now), cpuSample(1_000_000, now)), null);
assert.equal(gatewayCpuUtilization(cpuSample(null, now), cpuSample(null, now - 1000)), null);
assert.equal(gatewayCpuUtilization(cpuSample(3_600_000_000, now), cpuSample(null, now - 1000)), null);
assert.equal(gatewayCpuUtilization(cpuSample(null, now), cpuSample(1_000_000, now - 1000)), null);
assert.equal(gatewayCpuUtilization(cpuSample(0, now), cpuSample(0, now - 1000)), 0);
const histogram = { sample_count: 20, p50_ms: 1, p95_ms: 25, p99_ms: 50 };
const runtime = {
  schema_version: 1, window_seconds: 60, observed_seconds: 60, instance_count: 1,
  uptime_seconds: 500, incompatible_instances: 0,
  counters: { completed: 0 }, active: { http: 0, sse: 2, websocket: 1 },
  body_capacity: { max_requests: 8, used_requests: 3, free_requests: 5, max_bytes: 100, used_bytes: 25, free_bytes: 75 },
  latency: { http_success_duration: histogram },
  admission_denials: { concurrency: 0, bytes: 2, other: 0 },
  process: { rss_bytes: 0, cgroup_memory_current_bytes: null, restarts: null },
};
const envelope = { scope: "cluster", sampled_at, partial: false, unavailable: false, instances: [{ instance_id: "one", sampled_at, stale: false, runtime }], aggregate: runtime };
const restartedFleet = { ...envelope, instances: [
  { instance_id: "old", sampled_at, runtime: { ...runtime, counters: { started: 6000 }, observed_seconds: 60 } },
  { instance_id: "new", sampled_at, runtime: { ...runtime, counters: { started: 100 }, observed_seconds: 1 } },
] };
assert.equal(selectGatewayStatus(restartedFleet, { now }).arrivalsPerSecond, 200, "fleet rate sums per-instance rates across unequal uptimes");
assert.equal(selectGatewayStatus(restartedFleet, { now, instanceId: "new" }).arrivalsPerSecond, 100);
assert.equal(selectGatewayStatus(restartedFleet, { now: now + 6000 }).arrivalsPerSecond, null);
const esc = (value) => String(value ?? "").replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
const helpers = { esc, attr: esc, badge: (value, tone) => `<span class="badge ${esc(tone)}">${esc(value)}</span>`, table: (headers, rows) => `<table><thead><tr>${headers.map((value) => `<th>${esc(value)}</th>`).join("")}</tr></thead><tbody>${rows.map((row) => `<tr>${row.map((value) => `<td>${value}</td>`).join("")}</tr>`).join("")}</tbody></table>` };

assert.equal(gatewayStatusPath("one&window_seconds=900", 300), "/admin-ui/admin/gateway/status?instance_id=one%26window_seconds%3D900&window_seconds=300");
assert.ok(gatewayStatusPath("all", 123).endsWith("window_seconds=60"));
assert.equal(gatewayQuantile(undefined, 95), "Unknown");
assert.equal(gatewayQuantile({ sample_count: 0, p95_ms: null }, 95), "No samples");
assert.equal(gatewayQuantile({ sample_count: 1, p95_ms: null }, 95), "Above histogram range");
assert.equal(gatewayQuantile({ sample_count: 1, p95_ms: 0 }, 95), "≤ 0 ms");
assert.equal(selectGatewayStatus(envelope, { now }).label, "Current snapshot");
assert.equal(selectGatewayStatus(envelope, { now: now + 5_000 }).label, "Current snapshot");
assert.equal(selectGatewayStatus(envelope, { now: now - 5_000 }).label, "Current snapshot");
assert.equal(selectGatewayStatus(envelope, { now: now + 6_000 }).label, "Stale snapshot");
assert.equal(selectGatewayStatus(envelope, { now: now - 6_000 }).label, "Stale snapshot");
assert.equal(selectGatewayStatus({ ...envelope, partial: true }, { now }).label, "Partial snapshot");
assert.equal(selectGatewayStatus({ ...envelope, unavailable: true }, { now }).label, "Unavailable");
assert.equal(selectGatewayStatus(envelope, { now, failed: true }).label, "Refresh failed");
assert.equal(selectGatewayStatus(envelope, { now, windowSeconds: 900 }).runtime, null);
assert.equal(selectGatewayStatus(envelope, { now, instanceId: "missing" }).runtime, null);
assert.equal(selectGatewayStatus({ ...envelope, aggregate: { ...runtime, incompatible_instances: 1 } }, { now }).label, "Partial snapshot");
assert.equal(selectGatewayStatus({ ...envelope, aggregate: { ...runtime, schema_version: 2 } }, { now }).label, "Unknown");
const localFallback = selectGatewayStatus({ ...envelope, unavailable: true }, { now });
assert.equal(localFallback.label, "Unavailable");
assert.equal(localFallback.runtime, runtime);
assert.ok(localFallback.message.includes("Cluster collection is unavailable"));
assert.ok(localFallback.message.includes("Only reporting instances are included"));
assert.ok(!localFallback.message.includes("Gateway status is unavailable"));
assert.ok(selectGatewayStatus({ ...envelope, unavailable: true, instances: [], aggregate: null }, { now }).message.includes("Gateway status is unavailable"));

const full = gatewayStatusView(selectGatewayStatus(envelope, { now }), helpers);
assert.ok(full.includes("5 free / 8"));
assert.ok(full.includes("75 B free / 100 B"));
assert.ok(full.includes("SSE<strong>2"));
assert.ok(full.includes("WebSocket<strong>1"));
assert.ok(full.includes("0 B"), "measured zero remains visible");
assert.ok(full.includes("Unknown"), "missing diagnostics stay unknown");
assert.ok(full.includes("WebSocket · session only"));
assert.ok(full.includes("No admission queue is used"));
assert.ok(gatewayStatusView(localFallback, helpers).includes("5 free / 8"), "local runtime measurements stay visible when cluster collection is unavailable");
{
  const idleBuffers = { ...runtime, active: { http: 2, sse: 0, websocket: 0 }, body_capacity: { max_requests: 200, used_requests: 0, free_requests: 200, max_bytes: 2684354560, used_bytes: 0, free_bytes: 2684354560 } };
  const selection = { ...selectGatewayStatus(envelope, { now }), runtime: idleBuffers };
  const dom = new JSDOM(gatewayStatusView(selection, helpers));
  const panel = dom.window.document.querySelector('[data-gateway-part="capacity"]');
  assert.match(panel.textContent, /Buffered body slots/);
  assert.match(panel.textContent, /Reserved body bytes/);
  assert.match(panel.textContent, /2 in flight/);
  assert.deepEqual([...panel.querySelectorAll('progress')].map(node => node.value), [0, 0], 'in-flight requests do not invent body-buffer occupancy');
  assert.match(panel.querySelector('.monitor-capacity-note').textContent, /in flight after buffers are released/);
  assert.match(panel.querySelector('.monitor-capacity-note').textContent, /Brief occupancy may fall between samples/);
  assert.match(gatewayStatusView(selection, helpers, { compact: true }), /Buffered body slots[\s\S]*Current reservations for managed request\/response body buffers/);
  dom.window.close();
}
assert.ok(!gatewayStatusView(selectGatewayStatus(envelope, { now }), helpers, { compact: true }).includes("Latency distribution"));
{
  const view = observations => new JSDOM(gatewayStatusView(selectGatewayStatus(envelope, { now }), helpers, { compact: true, observations }));
  const empty = view([]);
  assert.equal(empty.window.document.querySelector('.monitor-mini-trend h4').textContent, "Arrival rate");
  assert.match(empty.window.document.querySelector('[data-gateway-part="trend-empty"]').textContent, /Waiting for live observations/);
  assert.match(empty.window.document.body.textContent, /No fresh rate sample/);
  empty.window.close();
  const zero = view([{ at: now - 2000, rate: 0.25 }, { at: now, rate: 0 }]);
  assert.equal(zero.window.document.querySelector('[data-gateway-part="trend-value"]').textContent, "Last observed 0 req/s");
  assert.match(zero.window.document.querySelector('[data-gateway-part="trend-range"]').textContent, /Rolling 1 min rate · browser observations .+ – .+/);
  assert.equal(zero.window.document.querySelector('[data-gateway-part="trend-empty"]').textContent, "");
  assert.match(zero.window.document.querySelector('canvas').getAttribute('aria-label'), /requests per second.*Last observed 0 req\/s/);
  zero.window.close();
  const missing = view([{ at: now, rate: null }]);
  assert.match(missing.window.document.querySelector('[data-gateway-part="trend-empty"]').textContent, /No fresh arrival-rate samples/);
  assert.doesNotMatch(missing.window.document.body.textContent, /Last observed 0 req\/s/);
  missing.window.close();
}
const unknown = gatewayStatusView(selectGatewayStatus(null, { now }), helpers);
assert.ok(unknown.includes("Waiting for a gateway runtime snapshot"));
assert.ok(!unknown.includes("0 free /"), "unknown is not represented as zero capacity");
const malicious = gatewayStatusView({ runtime: null, label: '<img src=x onerror="bad()">', tone: "neutral", message: "<script>bad()</script>" }, helpers);
assert.ok(!malicious.includes("<img"));
assert.ok(!malicious.includes("<script"));

class Control {
  innerHTML = "";
  value = "all";
  disabled = false;
  listeners = new Map();
  attrs = new Map();
  addEventListener(type, listener) { this.listeners.set(type, listener); }
  removeEventListener(type) { this.listeners.delete(type); }
  setAttribute(name, value) { this.attrs.set(name, value); }
  change(value) { this.value = value; this.listeners.get("change")?.(); }
}
function host() {
  const controls = new Map(["window", "instance", "refresh", "status"].map((key) => [key, new Control()]));
  return { innerHTML: "", controls, querySelector(selector) { return controls.get(selector.match(/data-gateway-(\w+)/)[1]); } };
}
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
const content = host();
let fail = false;
const paths = [];
const dispose = mountHealthGatewayStatus({ content, ...helpers, refreshMs: 0, api: async (path) => { paths.push(path); if (fail) throw new Error("secret must never appear"); return envelope; } });
await tick();
assert.equal(paths.length, 1);
assert.ok(content.controls.get("status").innerHTML.includes("Latency distribution"));
fail = true;
content.controls.get("refresh").listeners.get("click")();
await tick();
assert.ok(content.controls.get("status").innerHTML.includes("Refresh failed"));
assert.ok(content.controls.get("status").innerHTML.includes("5 free / 8"), "last received capacity is retained with explicit failure");
assert.ok(!content.controls.get("status").innerHTML.includes("secret must never appear"));
content.controls.get("window").change("900");
await tick();
assert.ok(paths.at(-1).endsWith("window_seconds=900"));
dispose();
assert.equal(content.controls.get("window").listeners.size, 0);

const deferred = [];
const compactContent = host();
const compactDispose = mountTrafficGatewayStatus({ content: compactContent, ...helpers, refreshMs: 0, api: (path, options) => new Promise((resolve) => deferred.push({ path, options, resolve })) });
compactContent.controls.get("instance").change("one");
assert.equal(deferred[0].options.signal.aborted, true, "new selection aborts obsolete request");
assert.ok(deferred[1].path.includes("instance_id=one"));
deferred[1].resolve(envelope);
await tick();
assert.ok(compactContent.controls.get("status").innerHTML.includes("3 / 8"));
assert.ok(!compactContent.controls.get("status").innerHTML.includes("Latency distribution"));
deferred[0].resolve({ ...envelope, aggregate: { ...runtime, body_capacity: null } });
await tick();
assert.ok(compactContent.controls.get("status").innerHTML.includes("3 / 8"), "late responses cannot overwrite the new selection");
compactContent.controls.get("refresh").listeners.get("click")();
compactDispose();
assert.equal(deferred.at(-1).options.signal.aborted, true);
const afterDispose = compactContent.controls.get("status").innerHTML;
deferred.at(-1).resolve(envelope);
await tick();
assert.equal(compactContent.controls.get("status").innerHTML, afterDispose);

const originalSetInterval = globalThis.setInterval;
const originalClearInterval = globalThis.clearInterval;
const timer = {};
let defaultRefreshMs, clearedTimer;
globalThis.setInterval = (_callback, milliseconds) => { defaultRefreshMs = milliseconds; return timer; };
globalThis.clearInterval = (value) => { clearedTimer = value; };
try {
  const defaultDispose = mountHealthGatewayStatus({ content: host(), ...helpers, api: async () => envelope });
  assert.equal(defaultRefreshMs, 2_000, "default refresh stays within the server's five-second freshness window");
  defaultDispose();
  assert.equal(clearedTimer, timer);
  await tick();
} finally {
  globalThis.setInterval = originalSetInterval;
  globalThis.clearInterval = originalClearInterval;
}
console.log("ok - gateway snapshot windows, stale/partial/unknown states, quantile samples, escaping, cancellation and teardown");

// Health actions rerender the controller directly, bypassing refresh()'s
// navigation cleanup. Exercise the real pulse mount through that controller.
const mainSource = readFileSync(new URL("../crates/gateway-api/admin-ui/src/main.ts", import.meta.url), "utf8");
const cacheSource = mainSource.slice(mainSource.indexOf("const monitoringCache ="), mainSource.indexOf("async function readiness()"));
const healthStart = mainSource.indexOf("async function health() {");
const healthSource = mainSource.slice(healthStart, mainSource.indexOf("\nfunction healthTable(", healthStart));
const dom = new JSDOM('<main id="content"></main>');
const intervals = new Map(), liveCharts = new Set(), signals = [];
let intervalId = 0, statusReads = 0;
let history = null, stateUnavailable = false;
class PulseChart {
  constructor(canvas, config) { this.canvas = canvas; this.data = config.data; this.options = config.options; liveCharts.add(this); }
  update() {}
  destroy() { liveCharts.delete(this); }
}
globalThis.setInterval = (callback) => { const id = ++intervalId; intervals.set(id, callback); return id; };
globalThis.clearInterval = (id) => { intervals.delete(id); };
const noOp = () => {};
const controllerHelpers = {
  ...helpers, Chart: PulseChart, state: {}, readiness: async () => ({ status: "ready" }),
  location: { origin: "http://localhost" }, emptyState: esc,
  stat: (label, value) => `<span>${esc(label)}</span><strong>${esc(value)}</strong>`,
  healthTable: () => "", healthStateTable: () => "", serviceImportVersionsTable: () => "",
  debugBundleView: () => "", handleAsync: (fn) => fn, runHealthChecks: noOp,
  saveProviderHealthState: noOp, fillProviderHealthStateForm: noOp, loadDebugBundle: noOp,
  bindInvestigationActions: noOp, rollbackImportVersion: noOp, organizeView: noOp, refresh: noOp,
};
const controllerNames = Object.keys(controllerHelpers);
const healthController = new Function("document", "content", "mountHealthGatewayStatus", "api", ...controllerNames, `
  let renderGeneration = 0, stopGatewayStatus = null;
  ${cacheSource}
  ${healthSource}
  return { health, leave() { ++renderGeneration; stopGatewayStatus?.(); stopGatewayStatus = null; } };
`)(dom.window.document, dom.window.document.querySelector("main"), mountHealthGatewayStatus, async (path, options) => {
  if (path.startsWith("/admin-ui/admin/provider-health?")) {
    if (history === null) throw new Error("Reporting down");
    return history;
  }
  if (path.endsWith("/state") && stateUnavailable) throw new Error("Current availability down");
  if (!options) return [];
  ++statusReads; signals.push(options.signal); return envelope;
}, ...controllerNames.map(name => controllerHelpers[name]));
try {
  const historyPanel = () => dom.window.document.querySelector(".monitor-history-summary").parentElement;
  const metrics = () => [...historyPanel().querySelectorAll("strong")].map(node => node.textContent);
  await healthController.health();
  await tick();
  assert.deepEqual(metrics(), ["ready", "Unavailable", "Unavailable", "Unavailable"], "a failed history read leaves independent readiness intact");
  assert.match(historyPanel().textContent, /Reliability observations are unavailable/);
  assert.ok(dom.window.document.querySelector("[data-retry-monitoring]"));
  history = [];
  await healthController.health();
  assert.deepEqual(metrics(), ["ready", "0", "No samples", "0"], "a successful empty result has no error rate");
  assert.match(historyPanel().textContent, /No requests recorded/);
  history = [{ request_count: 20, error_count: 0, fallback_count: 0 }];
  await healthController.health();
  assert.deepEqual(metrics(), ["ready", "1", "0.0%", "0"], "measured zero is a valid rate");
  history = null;
  await healthController.health();
  assert.deepEqual(metrics(), ["ready", "1", "0.0%", "0"]);
  assert.match(historyPanel().textContent, /Stale data/);
  assert.match(dom.window.document.querySelector(".notice").textContent, /stale data from/);
  history = [{ request_count: 4, error_count: 1, fallback_count: 0 }, { request_count: 16, error_count: 1, fallback_count: 3 }];
  stateUnavailable = true;
  await healthController.health();
  await tick();
  assert.deepEqual(metrics(), ["ready", "2", "10.0%", "3"], "rates weight recorded requests across all rows");
  assert.doesNotMatch(historyPanel().textContent, /Stale data/, "a different source failing cannot mark history as stale");
  stateUnavailable = false;
  assert.equal(intervals.size, 1);
  assert.ok(liveCharts.size > 0);
  const firstCharts = [...liveCharts];
  await healthController.health();
  await tick();
  assert.equal(intervals.size, 1, "direct Health rerender replaces the previous poller");
  assert.equal(signals[0].aborted, true, "rerender aborts the previous pulse request");
  assert.ok(firstCharts.every(chart => !liveCharts.has(chart)), "rerender destroys detached charts");
  const readsBeforeTick = statusReads;
  for (const callback of intervals.values()) callback();
  await tick();
  assert.equal(statusReads, readsBeforeTick + 1, "only the current mount polls");
  await Promise.all([healthController.health(), healthController.health()]);
  await tick();
  assert.equal(intervals.size, 1, "overlapping Health renders retain a single pulse owner");
  healthController.leave();
  assert.equal(intervals.size, 0, "navigation releases every pulse poller");
  assert.equal(liveCharts.size, 0, "navigation releases every chart");
  assert.ok(signals.every(signal => signal.aborted));
} finally {
  healthController.leave();
  globalThis.setInterval = originalSetInterval;
  globalThis.clearInterval = originalClearInterval;
  dom.window.close();
}
console.log("ok - repeated and overlapping Health renders dispose pulse polling, requests and charts before navigation");
