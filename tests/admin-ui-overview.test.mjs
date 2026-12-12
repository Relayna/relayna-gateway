// Exercise the shipped, minified console in its own Node process. Keep pending
// responses under test control rather than racing real timers or a server.
import assert from "node:assert/strict";
import { setImmediate as settle } from "node:timers/promises";
import { JSDOM } from "jsdom";

const { window } = new JSDOM('<div id="root"></div>', {
  url: "https://gateway.example/admin-ui#/overview?project=sample",
});
window.matchMedia = () => ({ matches: false, addEventListener() {} });
window.scrollTo = () => {};
// Exercise the console's no-canvas fallback in jsdom.
window.HTMLCanvasElement.prototype.getContext = undefined;
for (const name of [
  "window", "document", "location", "history", "sessionStorage", "MutationObserver", "CustomEvent",
  "HTMLElement", "HTMLButtonElement", "HTMLCanvasElement", "Node", "Element", "AbortController", "FormData", "Option",
]) {
  Object.defineProperty(globalThis, name, { configurable: true, value: window[name] });
}

const requests = [];
globalThis.fetch = async (path, { signal }) => {
  const url = new URL(path, location.href);
  if (url.pathname === "/admin-ui/auth/config") return Response.json({ enabled: true });
  if (url.pathname === "/admin-ui/auth/session") {
    return Response.json({ authenticated: true, member: { status: "active", roles: ["admin"] } });
  }
  const pending = Promise.withResolvers();
  requests.push({ path: url.pathname.replace(/^\/admin-ui\/(admin\/)?/, ""), url, signal, ...pending });
  return pending.promise;
};

function takeRequests() {
  const batch = new Map(requests.map(request => [request.path, request]));
  assert.equal(batch.size, requests.length, "each data source is read once per refresh");
  requests.length = 0;
  const respond = (path, body, status = 200) => {
    assert.ok(batch.has(path), `missing request for ${path}`);
    batch.get(path).resolve(Response.json(body, { status }));
    batch.delete(path);
  };
  return {
    batch, respond,
    fail: path => respond(path, { error: { code: "unavailable" } }, 503),
    finish() { for (const path of batch.keys()) respond(path, []); },
  };
}

const find = selector => document.querySelector(selector);
try {
  await import("../crates/gateway-api/src/static/admin-ui/app.js");
  await settle();
  const first = takeRequests();
  assert.equal(first.batch.get("usage/summary").url.searchParams.get("project_id"), "sample");
  assert.equal(first.batch.has("policy-layers"), false, "Overview does not render policy layers");
  first.respond("readyz", { status: "ready" });
  await settle();
  assert.match(find(".readiness-banner").textContent, /Gateway ready/);
  assert.ok(find('[data-overview-loading="summary"]'));

  first.respond("usage/summary", { request_count: 42, failure_count: 3 });
  first.respond("provider-health", [{ name: "example-service", request_count: 20, error_count: 3 }]);
  first.fail("usage/timeseries");
  await settle();
  assert.match(find(".page-insights").textContent, /42/);
  assert.match(find(".attention-panel").textContent, /example-service/);
  assert.match(find(".chart-panel").textContent, /Request volume is unavailable/);
  assert.ok(find("[data-retry-monitoring]"), "can retry without waiting for slow sources");
  assert.ok(find('[data-overview-loading="audit"]'));
  assert.ok(find('[data-overview-loading="inventory"]'));

  const projects = [{ id: "sample", name: "Research" }];
  first.respond("projects", projects);
  await settle();
  assert.match(find(".page-insights").textContent, /Research/);
  assert.match(find(".chart-panel").textContent, /Research/);

  find("[data-retry-monitoring]").click();
  await settle();
  const second = takeRequests();
  assert.ok(first.batch.get("audit-events").signal.aborted);
  second.fail("usage/summary");
  second.fail("usage/timeseries");
  second.fail("services");
  second.respond("projects", projects);
  second.respond("readyz", { status: "ready" });
  second.respond("audit-events", [{ action: "current-update" }]);
  second.finish();
  await settle();
  assert.match(find(".page-insights").textContent, /42/, "retry retains cached summary");
  assert.match(find("[data-overview-issues]").textContent, /summary: .*stale data from/);
  assert.match(find(".workflow-disclosure summary").textContent, /Unknown services/);
  assert.match(find("#content").textContent, /current-update/);
  assert.equal(find("[data-overview-loading]"), null);

  first.respond("audit-events", [{ action: "superseded-update" }]);
  first.finish();
  await settle();
  assert.doesNotMatch(find("#content").textContent, /superseded-update/);
  assert.match(find("#content").textContent, /current-update/);

  const range = find("#overview-window");
  range.value = "24h";
  range.dispatchEvent(new window.Event("change"));
  await settle();
  const third = takeRequests();
  third.fail("usage/summary");
  third.fail("usage/timeseries");
  third.respond("readyz", { status: "ready" });
  third.finish();
  await settle();
  assert.doesNotMatch(find(".page-insights").textContent, /42/, "different range cannot reuse stale values");
  assert.match(find("[data-overview-issues]").textContent, /summary: .*unavailable/);
  assert.equal(find("#content").getAttribute("aria-busy"), "false");
  console.log("ok - shipped Overview loads panels independently, retries, and isolates superseded and stale data");

  const navigate = async action => {
    const changed = new Promise(resolve => window.addEventListener("hashchange", resolve, { once: true }));
    action();
    await changed;
    await settle();
  };
  const services = ["alpha", "bravo", "charlie", "anthropic", "catalog & search"].map(name => ({
    name, request_count: 24, error_count: 4, fallback_count: 0, timeout_count: 0, total_latency_ms: 96,
  }));
  await navigate(() => { location.hash = "#/health?reliability=%3Cunknown%3E"; });
  const missing = takeRequests();
  missing.finish();
  await settle();
  assert.equal(document.activeElement, find("[data-reliability-missing]"));
  assert.match(document.activeElement.textContent, /<unknown> · No requests/);
  assert.equal(find("[data-reliability-filter]"), null);
  await navigate(() => { location.hash = "#/health?reliability=anthropic"; });
  const fallback = takeRequests();
  fallback.respond("provider-health", [{ ...services[3], error_count: 0, fallback_count: 4 }]);
  fallback.finish();
  await settle();
  assert.equal(find('[data-reliability-filter="provider"]').textContent, "View requests by provider");
  assert.equal(find('[data-reliability-filter="service"]').textContent, "View requests by service");

  for (const [period, days] of [["24h", 1], ["7d", 7], ["30d", 30]]) {
    await navigate(() => { location.hash = `#/overview?project=sample&range=${period}&usage.key_id=old`; });
    const overview = takeRequests();
    overview.respond("projects", projects);
    overview.respond("readyz", { status: "ready" });
    overview.respond("provider-health", services);
    overview.fail("usage/timeseries");
    overview.finish();
    await settle();
    assert.equal(find(".more-alerts summary").textContent, "View all 5 alerts");
    find(".more-alerts summary").click();
    const action = find('[aria-label="View reliability for catalog & search"]');
    assert.ok(action.closest("details").open);
    await navigate(() => action.click());
    const history = takeRequests();
    const params = history.batch.get("provider-health").url.searchParams;
    assert.equal(params.get("project_id"), "sample");
    assert.equal(Math.round((Date.parse(params.get("to")) - Date.parse(params.get("from"))) / 86400000), days);
    history.respond("provider-health", services);
    history.finish();
    await settle();
    const failed = find("[data-reliability-filter]");
    assert.equal(document.activeElement, failed);
    assert.equal(failed.getAttribute("aria-label"), "Failed requests for catalog & search");
    assert.match(failed.closest(".panel").textContent, /Research/);

    if (days === 30) {
      await navigate(() => failed.click());
      const usage = takeRequests();
      const query = usage.batch.get("usage/summary").url.searchParams;
      assert.equal(query.get("project_id"), "sample");
      assert.equal(query.get("status"), "failure");
      assert.equal(query.get("service"), "catalog & search");
      assert.equal(query.get("key_id"), null);
      assert.equal(find('[name="time_preset"]').value, "last_30d");
      assert.ok(!location.hash.includes("reliability="));
      usage.finish();
    } else {
      await navigate(() => find("[data-clear-reliability]").click());
      const direct = takeRequests();
      const query = direct.batch.get("provider-health").url.searchParams;
      assert.equal(query.get("project_id"), null);
      assert.equal(Math.round((Date.parse(query.get("to")) - Date.parse(query.get("from"))) / 3600000), 24);
      direct.finish();
      await settle();
      assert.equal(find("[data-reliability-filter]"), null);
    }
  }
  console.log("ok - alert navigation preserves service, project and range and opens filtered failures");
} finally {
  window.close();
}
