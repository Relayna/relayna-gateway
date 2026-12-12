// Exercise the shipped, minified console in its own Node process. Keep pending
// responses under test control rather than racing real timers or a server.
import assert from "node:assert/strict";
import { setImmediate as settle } from "node:timers/promises";
import { JSDOM } from "jsdom";

const { window } = new JSDOM('<div id="root"></div>', {
  url: "https://gateway.example/admin-ui#/overview?project=sample",
});
window.matchMedia = () => ({ matches: false, addEventListener() {} });
for (const name of [
  "window", "document", "location", "history", "sessionStorage", "MutationObserver", "CustomEvent",
  "HTMLElement", "HTMLButtonElement", "HTMLCanvasElement", "Node", "Element", "AbortController",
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
} finally {
  window.close();
}
