import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mountLogSettings, mountRequestLog, RequestLog } from "../crates/gateway-api/admin-ui/src/react/request-log";
import { LogSettings } from "../crates/gateway-api/admin-ui/src/react/request-log/settings";
import { Exchange } from "../crates/gateway-api/admin-ui/src/react/request-log/exchange";
import { label, millis, title, type Row } from "../crates/gateway-api/admin-ui/src/react/request-log/types";
import { toggle } from "../crates/gateway-api/admin-ui/src/react/request-log/queries";

const base = "/admin-ui/admin/request-logs";
const first: Row = {
  id: "record-a", request_id: "shared-id", kind: "llm", service: "", model: "Model A", streaming: true,
  provider: "litellm", connection: "conn-01", connection_label: "Primary",
  project: "p-01", project_label: "Research", key: "key-01", key_label: "Index worker", method: "POST",
  endpoint: "/v1/chat/completions", duration: 1450, protocol: "sse", latency: "normal",
  completed_at: "2026-07-03T12:00:00Z", failed: true, outcome: "interrupted", status: "200", http: "2xx",
  request_state: "redacted", response_state: "partial", request_reason: null, response_reason: "interrupted", content: "partial",
  attempts: 2, upstream_status: 200, failure_source: "upstream", failure_stage: "stream", failure_code: "stream_interrupted",
  routing_mode: "managed_by_gateway", group_0: 5, failures_0: 2, group_1: 3, failures_1: 2,
  timings: [
    { attempt: 1, provider: "test", failure_code: "retry", upstream_status: 500, dns_us: null, tcp_connect_us: null,
      tls_handshake_us: null, response_headers_ms: null, first_body_byte_ms: null, first_token_ms: null, total_ms: 300 },
    { attempt: 2, provider: null, failure_code: null, upstream_status: 200, dns_us: 20, tcp_connect_us: 50,
      tls_handshake_us: 41, response_headers_ms: 12, first_body_byte_ms: 16, first_token_ms: 20, total_ms: 1150 },
  ],
  usage: { input_tokens: 1, output_tokens: 4, total_tokens: 5, estimated_cost_usd: 0.001,
    cost_source: "catalog", trace_id: null, service_version: null },
};
const second = { ...first, id: "record-b", kind: "service", model: "", service: "invoice-parser",
  connection: "", connection_label: "", provider: "internal-service", method: "GET", endpoint: "/services/:name",
  failed: false, failure_code: null, outcome: "succeeded", status: "204", timings: [], usage: null, duration: 0,
  request_state: "disabled", response_state: "not_captured", response_reason: "size_limit", content: "disabled",
  streaming: false, failures_1: 0, key: "key-02", key_label: "Billing" };
const third = { ...second, id: "record-c", project: "", project_label: "Unassigned", key: "", service: "",
  request_state: null, response_state: null, response_reason: null, status: "", failures_0: 0 };
const page = { rows: [first, second, third], page_size: 3, total: 6, failures: 2, can_read: true, can_reveal: true };
const option = { value: "key-01", label: "Index worker", count: 5 };
const part = (side: string, changes = {}) => ({
  side, state: side === "request" ? "redacted" : "partial", format: "json", reason: null, source_bytes: 734,
  summary: { EMAIL: 2 }, value: { state: "[EMAIL_1]" }, can_reveal: true, expires_at: new Date(Date.now() + 600_000).toISOString(),
  ...changes,
});
const config = {
  settings: { enabled: true, request: true, response: true, retain_originals: false, allow_reveal: false,
    max_bytes: 65536, retention_days: 7, original_hours: 24, include_tools: false,
    providers: {}, connections: {}, services: {}, service_allowlists: {}, rules: [] },
  encryption_ready: true, reveal_ready: true, revision: 7,
};

const body = (init: RequestInit) => JSON.parse(init.body as string);
const mockApi = () => vi.fn(async (path, init) => {
  if (path === `${base}/settings`) {
    return init.method === "PUT" ? { ...config, settings: body(init).settings, revision: 8 } : config;
  }
  if (path.endsWith("/providers")) return [{ id: "conn-01", provider: "litellm", name: "Primary" }];
  if (path.endsWith("/services")) return [{ name: "invoice-parser" }];
  const args = body(init);
  if (path === `${base}/search`) {
    if (args.facet) return { rows: args.find === "missing" ? [] : [option, { value: "", label: "", count: 1 }] };
    if (args.search === "none") return { ...page, rows: [], total: 0, failures: 0 };
    return args.offset ? { ...page, rows: [second] } : page;
  }
  if (path.endsWith("/reveal")) return part(args.side, { state: "revealed", value: "temporary synthetic value" });
  return part(args.side);
});
const actions = { investigate: vi.fn(), usage: vi.fn() };
const props = (api = mockApi()) => ({ api, actions, project: "", settings: vi.fn() });
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const click = (name: string | RegExp) => fireEvent.click(button(name));
const choose = (label: string | RegExp, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const waitRows = () => screen.findByRole("button", { name: /Model A.*200/ });
const dialog = () => within(screen.getByRole("dialog"));
const shown = () => screen.queryByText("temporary synthetic value") !== null;
const requests = (api: ReturnType<typeof mockApi>) => api.mock.calls.map(([, opts]) => body(opts));
const deferred = () => {
  let resolve!: (result: unknown) => void;
  let reject!: () => void;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
};

beforeEach(() => {
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  vi.stubGlobal("requestAnimationFrame", (f: () => void) => { f(); return 1; });
});
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); vi.clearAllMocks(); });

describe("request log explorer", () => {
  it("uses the workspace scope, preserves the selected internal identity and never fetches bodies when navigating", async () => {
    const p = { ...props(), project: "p-01" };
    render(<RequestLog {...p} />);
    expect(screen.getByRole("status").textContent).toContain("Loading");
    const firstButton = await waitRows();
    expect(requests(p.api)[0]).toMatchObject({ project_id: "p-01", group_by: ["project"], order: "newest" });
    expect(screen.getAllByText("200 · Stream interrupted").length).toBe(2);
    fireEvent.keyDown(firstButton, { key: "ArrowUp" });
    fireEvent.keyDown(firstButton, { key: "Tab" });
    fireEvent.keyDown(firstButton, { key: "ArrowDown" });
    expect(document.activeElement?.textContent).toContain("invoice-parser");
    click("Compact");
    expect(button(/invoice-parser/).getAttribute("aria-current")).toBe("true");
    click("Details");
    expect(button(/invoice-parser/).textContent).toContain("shared-id");
    expect(screen.getByText("The body exceeded the capture limit.")).toBeTruthy();
    click("Timing");
    expect(screen.getByText("Upstream timings unavailable.")).toBeTruthy();
    click("Previous request");
    expect(screen.getByText("41 μs")).toBeTruthy();
    click("Diagnostics");
    expect(screen.getByText("record-a")).toBeTruthy();
    click("Investigate traffic");
    expect(actions.investigate).toHaveBeenCalledWith(first, expect.any(HTMLElement));
    click("Usage & cost");
    expect(actions.usage).toHaveBeenCalledWith(first);
    click("Next request");
    click("Next request");
    expect(screen.queryByRole("button", { name: "Usage & cost" })).toBeNull();
    click("Exchange");
    expect(screen.getAllByText("No content was captured for this side.")).toHaveLength(2);
    click("Log settings");
    expect(p.settings).toHaveBeenCalledOnce();
    expect(p.api).toHaveBeenCalledTimes(1);
    expect(millis(0)).toBe("0 ms");
    expect(title({ ...third, endpoint: null })).toBe("Unknown route");
    expect(label("latency", "fast")).toContain("500");
  });

  it("supports narrow layouts, keyboard focus, collapsed groups and paging", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: true }));
    const api = mockApi();
    const { container } = render(<RequestLog {...props(api)} />);
    const row = await waitRows();
    const original = row.getBoundingClientRect();
    vi.spyOn(row, "getBoundingClientRect").mockReturnValue({ ...original, top: 500, bottom: 535 });
    click("Search & filters");
    click("Compact");
    expect(row.parentElement!.scrollTop).toBeGreaterThan(0);
    fireEvent.click(row);
    expect(document.activeElement?.className).toBe("log-inspector");
    click("Back to results");
    expect(container.querySelector(".log-split")?.getAttribute("data-inspecting")).toBe("false");
    fireEvent.keyDown(row, { key: "ArrowDown" });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    click(/Project · Research/);
    click(/Project · Unassigned/);
    expect(screen.getByText("No request selected")).toBeTruthy();
    click(/Project · Research/);
    click("Next");
    await screen.findByText("4–4 of 6");
    expect(requests(api).at(-1).offset).toBe(3);
    click("Previous");
    await waitRows();
    choose("Sort", "failures");
    await waitRows();
    expect(requests(api).at(-1).order).toBe("failures");
  });

  it("searches all pages using typed filters, chips, facets, quick choices and reset", async () => {
    const api = mockApi();
    render(<RequestLog {...props(api)} />);
    await waitRows();
    click("Service");
    await waitRows();
    expect(requests(api).at(-1).filters.kind).toEqual(["service"]);
    click("All");
    await waitRows();
    click("LLM");
    await waitRows();
    click("Filters (1)");
    const key = await screen.findByRole("checkbox", { name: /Index worker/ });
    fireEvent.click(key);
    fireEvent.click(key);
    fireEvent.click(key);
    choose("Filter by", "provider");
    choose("Find values", "missing");
    await screen.findByText("No matching values.");
    choose("Find values", "litellm");
    fireEvent.click(await screen.findByRole("checkbox", { name: /Unspecified/ }));
    click("Apply (3)");
    await waitRows();
    expect(requests(api).at(-1).filters).toEqual({ provider: [""], kind: ["llm"], key: ["key-01"] });
    click("Remove Virtual key · Index worker");
    await waitRows();
    click("Filters (2)");
    fireEvent.click(dialog().getByRole("button", { name: "Clear filters" }));
    click("Cancel");
    expect(button("Filters (2)")).toBeTruthy();
    click("Clear filters");
    await waitRows();
    choose("Search metadata", "none");
    await screen.findByText("No matching requests");
    click("Reset search");
    await waitRows();
    expect(requests(api).at(-1).search).toBe("");
    expect(toggle({ key: [option, { ...option, value: "other" }] }, "key", option).key).toHaveLength(1);
  });

  it("uses distinct ordered group dimensions and supports custom dates and a frozen time range", async () => {
    const api = mockApi();
    render(<RequestLog {...props(api)} />);
    await waitRows();
    click("Grouped by Project");
    choose("Then by", "key");
    click("Apply");
    await waitRows();
    expect(requests(api).at(-1).group_by).toEqual(["project", "key"]);
    click(/Virtual key · Index worker/);
    expect(screen.queryByRole("button", { name: /Model A.*200/ })).toBeNull();
    click("Group by");
    choose("Group by", "key");
    expect((screen.getByLabelText("Then by") as HTMLSelectElement).value).toBe("");
    choose("Group by", "provider");
    choose("Then by", "model");
    click("Apply");
    await waitRows();
    expect(button(/Provider · litellm/)).toBeTruthy();
    click("Group by");
    choose("Group by", "connection");
    click("Apply");
    await waitRows();
    expect(button(/Connection · Unspecified/)).toBeTruthy();
    click("Group by");
    click("Ungroup");
    await waitRows();
    expect(requests(api).at(-1).group_by).toEqual([]);
    choose("Time range", "15");
    await waitRows();
    const { to, from } = requests(api).at(-1);
    expect(Date.parse(to) - Date.parse(from)).toBe(900000);
    choose("Time range", "0");
    choose("From", "2026-02-01T00:00");
    choose("To", "2026-02-11T00:00");
    expect((button("Apply range") as HTMLButtonElement).disabled).toBe(true);
    choose("To", "2026-02-02T00:00");
    click("Apply range");
    await waitRows();
    click(/2026.*–/);
    click("Cancel");
    const dates = requests(api).at(-1);
    click("Refresh");
    await waitRows();
    expect(requests(api).at(-1)).toEqual(dates);
  });

  it("does not label a failed query as empty, ignores stale results, retries facets and honors restricted permissions", async () => {
    const delayed = deferred();
    const api = mockApi().mockImplementationOnce(() => delayed.promise).mockRejectedValueOnce(new Error("failed"))
      .mockResolvedValueOnce({ ...page, can_read: false, failures: 0, total: 1, rows: [first] });
    render(<RequestLog {...props(api)} />);
    click("Refresh");
    await screen.findByRole("alert");
    click("Retry");
    await screen.findByText("Your account can see metadata only.");
    await act(async () => delayed.resolve(page));
    expect(screen.queryByRole("button", { name: "View redacted request" })).toBeNull();
    api.mockRejectedValueOnce(new Error("denied"));
    click("Filters");
    expect(screen.queryByRole("option", { name: "Content" })).toBeNull();
    await screen.findByRole("alert");
    click("Retry");
    await screen.findByRole("checkbox", { name: /Index worker/ });
    click("Cancel");
    api.mockRejectedValueOnce(new Error("failed"));
    click("Refresh");
    await screen.findByRole("alert");
    click("Reset search");
    await waitRows();
    const pending = deferred();
    api.mockImplementationOnce(() => pending.promise);
    click("Filters");
    await waitFor(() => expect(requests(api).at(-1).facet).toBe("key"));
    click("Cancel");
    await act(async () => pending.reject());
  });

  it("disposes both mounted surfaces and ignores errors on navigation", async () => {
    const host = document.createElement("div");
    const pending = deferred();
    const api = mockApi().mockImplementationOnce(() => pending.promise);
    let stop!: () => void;
    await act(async () => { stop = mountRequestLog(host, props(api)); });
    await act(async () => { stop(); pending.reject(); });
    expect(host.innerHTML).toBe("");
    await act(async () => { stop = mountLogSettings(host, api); });
    expect(host.querySelector("#log-policy")).toBeTruthy();
    act(stop);
  });
});

describe("inspecting protected content", () => {
  function exchange(api = mockApi(), row = first) {
    const result = render(<Exchange row={row} api={api} canRead canReveal />);
    return { ...result, api };
  }
  async function preview() {
    click("View redacted request");
    await screen.findByText("Hide request");
  }
  async function warn() {
    await preview();
    click("Reveal request…");
    expect((button("Reveal and audit") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/audit log records/)).toBeTruthy();
    choose("Reason for access", "incident");
  }
  it("loads one side per click, switches representations, compares and hides without a second read", async () => {
    const api = mockApi()
      .mockResolvedValueOnce(part("request", { value: { messages: [{ role: "user", content: "[REMOVED]" }, { content: "[]" }, {}] } }))
      .mockResolvedValueOnce(part("response", { value: { choices: [{ message: { role: "assistant", content: "[EMAIL_1]" } }] } }));
    exchange(api);
    expect(api).not.toHaveBeenCalled();
    await preview();
    expect(api).toHaveBeenCalledTimes(1);
    expect(api.mock.calls[0][0]).toBe(`${base}/record-a/preview`);
    expect(requests(api)).toEqual([{ side: "request" }]);
    expect(screen.getByText("user")).toBeTruthy();
    click("View JSON");
    expect(screen.getByText(/"messages"/)).toBeTruthy();
    click("Readable view");
    click("Compare");
    click("View redacted response");
    await screen.findByText("assistant");
    click("Close dialog");
    expect(screen.getByText("assistant")).toBeTruthy();
    click("Hide response");
    click("Hide request");
    expect(screen.queryByText("user")).toBeNull();
    expect(api).toHaveBeenCalledTimes(2);
  });

  it("warns first, audits exactly one side, does not retain plaintext in the inspector and hides automatically", async () => {
    const { api } = exchange();
    await warn();
    expect(api).toHaveBeenCalledTimes(1);
    click("Cancel");
    expect(api).toHaveBeenCalledTimes(1);
    vi.useFakeTimers();
    click("Reveal request…");
    choose("Reason for access", "redaction_review");
    await act(async () => click("Reveal and audit"));
    expect(requests(api).at(-1)).toEqual({ side: "request", reason: "redaction_review", confirm: true });
    expect(api.mock.calls[1][0]).toBe(`${base}/record-a/reveal`);
    expect(shown()).toBe(true);
    expect(document.querySelector(".log-parts")!.textContent).not.toContain("temporary synthetic value");
    act(() => vi.advanceTimersByTime(59_000));
    expect(shown()).toBe(true);
    act(() => vi.advanceTimersByTime(1000));
    expect(shown()).toBe(false);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(localStorage.length + sessionStorage.length).toBe(0);
  });

  it.each(["blur", "pagehide", "visibilitychange", "manual", "unmount"])("erases on %s", async event => {
    const { unmount } = exchange();
    await warn();
    click("Reveal and audit");
    const node = await screen.findByText("temporary synthetic value");
    if (event === "unmount") unmount();
    else if (event === "manual") click("Hide now");
    else if (event === "visibilitychange") {
      fireEvent(document, new Event(event));
      expect(shown()).toBe(true);
      vi.spyOn(document, "hidden", "get").mockReturnValue(true);
      fireEvent(document, new Event(event));
    } else fireEvent(window, new Event(event));
    expect(shown()).toBe(false);
    expect(node.textContent).toBe("");
  });

  it("fails closed on rejection or expired content and ignores a late result after cancel", async () => {
    const { api } = exchange();
    await warn();
    api.mockRejectedValueOnce(new Error("audit failure"));
    click("Reveal and audit");
    await screen.findByRole("alert");
    api.mockResolvedValueOnce(part("request", { state: "revealed", expires_at: "2000-01-01T00:00:00Z" }));
    click("Reveal and audit");
    await screen.findByRole("alert");
    expect(shown()).toBe(false);
    const pending = deferred();
    api.mockImplementationOnce(() => pending.promise);
    click("Reveal and audit");
    click("Cancel");
    expect(api.mock.calls.at(-1)![1].signal.aborted).toBe(true);
    await act(async () => pending.resolve(part("request", { state: "revealed", value: "temporary synthetic value" })));
    expect(shown()).toBe(false);
  });

  it("escapes data, handles preview errors, partial output, unavailable bodies and expiry", async () => {
    const api = mockApi().mockRejectedValueOnce(new Error("denied"))
      .mockResolvedValueOnce(part("request", { value: "<script>never()</script>", summary: null, can_reveal: false }))
      .mockResolvedValueOnce(part("response", { value: { text: "[REMOVED]" }, state: "partial", reason: "interrupted" }))
      .mockResolvedValueOnce(part("request", { state: "expired", expires_at: null }));
    exchange(api);
    click("View redacted request");
    await screen.findByRole("alert");
    await preview();
    expect(screen.getByText(/<script>/).tagName).toBe("PRE");
    expect(document.querySelector("script")).toBeNull();
    click("View redacted response");
    await screen.findByText("[REMOVED]");
    click("Hide request");
    click("View redacted request");
    await screen.findByText("The retention period has ended.");
    click("Hide response");
    vi.useFakeTimers();
    api.mockResolvedValueOnce(part("response", { expires_at: new Date(Date.now() + 100).toISOString() }));
    await act(async () => click("View redacted response"));
    act(() => vi.advanceTimersByTime(110));
    expect(button("View redacted response")).toBeTruthy();
  });

  it("aborts a comparison mid-load and does not repopulate an unmounted panel", async () => {
    const { api, unmount } = exchange();
    const pending = deferred();
    api.mockImplementationOnce(() => pending.promise);
    click("Compare");
    click("View redacted response");
    click("Close dialog");
    await act(async () => pending.resolve(part("response")));
    expect(button("View redacted response")).toBeTruthy();
    const stale = deferred();
    api.mockImplementationOnce(() => stale.promise);
    click("View redacted request");
    unmount();
    await act(async () => stale.reject());
  });
});

describe("request log policy", () => {
  it("edits defaults, scoped retention, exclusions and masks, then saves an audited revision", async () => {
    const api = mockApi();
    render(<LogSettings api={api} />);
    expect(screen.getByRole("status")).toBeTruthy();
    await screen.findByText("Request logging");
    const check = (label: string | RegExp) => fireEvent.click(screen.getByLabelText(label));
    check(/Capture requests by default/);
    check(/Capture responses by default/);
    choose(/Preview retention/, "5");
    choose(/Body limit/, "4096");
    check(/Include supported tool/);
    check(/Retain encrypted/);
    check(/Allow audited/);
    choose(/Original retention/, "2");
    choose("Provider", "litellm");
    choose("Requests", "false");
    choose("Responses", "false");
    choose("Requests", "");
    choose("Responses", "");
    expect(screen.queryByRole("button", { name: "Reset overrides" })).toBeNull();
    choose("Encrypted originals", "false");
    choose("Audited reveal", "false");
    choose(/Preview days/, "2");
    choose(/Original hours/, "1");
    choose(/Original hours/, "");
    choose("Scope", "connections");
    choose("Connection", "conn-01");
    choose("Requests", "false");
    click("Reset overrides");
    choose("Responses", "true");
    choose("Scope", "services");
    choose("Service", "invoice-parser");
    check(/Limit this service/);
    check(/Limit this service/);
    check(/Limit this service/);
    choose(/Allowed field paths/, " state \n\nitems[*].status");
    choose("Requests", "true");
    click(/Provider · LiteLLM/);
    expect((screen.getByLabelText("Encrypted originals") as HTMLSelectElement).value).toBe("false");
    click("Add field rule");
    choose("Field path", "contact.address");
    choose("Action", "remove");
    click("Add text rule");
    choose(/Text pattern/, "sample-[0-9]+");
    click("Add field rule");
    click("Delete rule 3");
    click("Save log settings");
    expect(screen.getByText(/permanently hides/)).toBeTruthy();
    click("Cancel");
    click("Save log settings");
    click("Confirm and save");
    await screen.findByText("Request log settings saved.");
    const [url, init] = api.mock.calls.at(-1)!;
    expect(url).toBe(`${base}/settings`);
    expect(init.method).toBe("PUT");
    expect(body(init)).toMatchObject({ revision: 7, settings: {
      request: false, response: false, retention_days: 5, max_bytes: 4096, allow_reveal: true, include_tools: true, original_hours: 2,
      providers: { litellm: { retention_days: 2, retain_originals: false, allow_reveal: false } },
      connections: { "conn-01": { response: true } }, services: { "invoice-parser": { request: true } },
      service_allowlists: { "invoice-parser": ["state", "items[*].status"] },
      rules: [{ kind: "field", path: "contact.address", action: "remove" }, { kind: "text", pattern: "sample-[0-9]+" }],
    } });
    expect((button("Save log settings") as HTMLButtonElement).disabled).toBe(true);
    check(/Retain encrypted/);
    expect((screen.getByLabelText(/Allow audited/) as HTMLInputElement).checked).toBe(false);
  });

  it("requires prerequisites, preserves orphan overrides and drafts on conflicts, and can disable content globally", async () => {
    const data = { ...config, encryption_ready: false, reveal_ready: false,
      settings: { ...config.settings, connections: { orphan: { response: false } }, service_allowlists: { previous: [] } } };
    const api = mockApi().mockRejectedValueOnce(new Error("offline")).mockRejectedValueOnce(new Error("failed"))
      .mockRejectedValueOnce(new Error("failed")).mockResolvedValueOnce(data).mockRejectedValueOnce(new Error("failed"));
    render(<LogSettings api={api} />);
    await screen.findByText(/Unable to load/);
    click("Retry");
    await screen.findByText("Request logging");
    expect(screen.getByText(/Some inventory/)).toBeTruthy();
    expect((screen.getByLabelText(/Retain encrypted/) as HTMLInputElement).disabled).toBe(true);
    click("Connection · orphan");
    expect((screen.getByLabelText("Responses") as HTMLSelectElement).value).toBe("false");
    click("Service · previous");
    expect((screen.getByLabelText(/Allowed field paths/) as HTMLTextAreaElement).value).toBe("");
    api.mockRejectedValueOnce(new Error("Revision changed"));
    fireEvent.click(screen.getByLabelText("Capture request log content"));
    click("Save log settings");
    expect(screen.getByText(/will be disabled/)).toBeTruthy();
    click("Confirm and save");
    await screen.findByText("Revision changed");
    expect((screen.getByLabelText("Capture request log content") as HTMLInputElement).checked).toBe(false);
    expect((button("Save log settings") as HTMLButtonElement).disabled).toBe(false);
  });

  it("aborts settings and catalog reads on leave", async () => {
    const configLoad = deferred(), services = deferred(), connections = deferred();
    const api = mockApi().mockImplementationOnce(() => configLoad.promise)
      .mockImplementationOnce(() => connections.promise).mockImplementationOnce(() => services.promise);
    const { unmount } = render(<LogSettings api={api} />);
    unmount();
    await act(async () => { configLoad.resolve(config); services.resolve([]); connections.reject(); });
    expect(api.mock.calls.every(([, init]) => init.signal.aborted)).toBe(true);
  });
});
