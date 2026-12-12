import { useEffect, useId, useRef, useState, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { Button, Field, Input, NativeSelect } from "../components/ui";
import { customerSpendDates, LiteLlmCustomerSpend } from "./litellm-customer-spend";

const nativePath = "/admin-ui/admin/usage/customers";
const usd = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", minimumFractionDigits: 4, maximumFractionDigits: 8 });

type LiteLlmProps = ComponentProps<typeof LiteLlmCustomerSpend>;
type DateRange = ReturnType<typeof customerSpendDates>;
type CustomerPage = {
  customers: { customer_id: string; requests: number; total_tokens: number | null; recorded_cost_usd: number | null; requests_with_cost: number }[];
  next_after: string | null;
};
type Props = Pick<LiteLlmProps, "from" | "to"> & {
  projectId: string | null;
  keyId: string | null;
  projectLabel?: string | null;
  keyLabel?: string | null;
  api: (path: string, options: { signal: AbortSignal }) => Promise<unknown>;
  onExport: (path: string, dates: DateRange, signal: AbortSignal) => Promise<void>;
  onCopyExport: (path: string) => Promise<void>;
  onShowLiteLlmSpend: () => void;
};

export function CustomerUsage(props: Props) {
  const { api, keyId, from, to } = props;
  const [hasLiteLlm, setHasLiteLlm] = useState(false);
  const [sourceError, setSourceError] = useState(false);
  const [source, setSource] = useState("gateway");
  useEffect(() => {
    if (!keyId) return;
    const request = new AbortController();
    api(`/admin-ui/admin/keys/${encodeURIComponent(keyId)}/customer-usage-sources`, { signal: request.signal })
      .then(value => { if (!request.signal.aborted) setHasLiteLlm((value as { litellm: boolean }).litellm === true); })
      .catch(() => { if (!request.signal.aborted) setSourceError(true); });
    return () => request.abort();
  }, [keyId, api]);
  const liteLlmKey = hasLiteLlm && source === "litellm" ? keyId : null;
  return <section className="breakdown-section" aria-label="Customer usage">
    <div className="panel-heading"><h4>Customer usage</h4></div>
    {hasLiteLlm && <div className="form-grid"><Field label="Customer usage source"><NativeSelect value={source} onChange={event => setSource(event.target.value)}>
      <option value="gateway">Relayna Gateway</option><option value="litellm">LiteLLM</option>
    </NativeSelect></Field></div>}
    {sourceError && <p role="status">LiteLLM source availability could not be checked.</p>}
    {liteLlmKey ? <>
      <Button onClick={props.onShowLiteLlmSpend}>View LiteLLM reported spend</Button>
      <LiteLlmCustomerSpend keyId={liteLlmKey} keyLabel={props.keyLabel} from={from} to={to} api={(path, options) => api(path, options) as ReturnType<LiteLlmProps["api"]>}
        onExport={(dates, signal) => props.onExport(liteLlmExportPath(liteLlmKey, dates), dates, signal)}
        onCopyExport={dates => props.onCopyExport(liteLlmExportPath(liteLlmKey, dates))} />
    </> : <GatewayCustomerUsage {...props} />}
  </section>;
}

function liteLlmExportPath(keyId: string, dates: DateRange) {
  return `/admin-ui/admin/keys/${encodeURIComponent(keyId)}/litellm-customer-spend/export.csv?${new URLSearchParams(dates)}`;
}

function GatewayCustomerUsage({ projectId, projectLabel, keyId, keyLabel, from, to, api, onExport, onCopyExport }: Props) {
  const scopeId = useId();
  const [dates, setDates] = useState(() => customerSpendDates(from, to));
  const [id, setId] = useState("");
  const [page, setPage] = useState<CustomerPage | null>(null);
  const [after, setAfter] = useState<(string | null)[]>([null]);
  const [busy, setBusy] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState("");
  const [exportStatus, setExportStatus] = useState("");
  const loadRequest = useRef<AbortController | null>(null);
  const exportRequest = useRef<AbortController | null>(null);
  useEffect(() => () => { loadRequest.current?.abort(); exportRequest.current?.abort(); }, []);

  const parameters = () => {
    const days = (Date.parse(dates.end_date) - Date.parse(dates.start_date)) / 86400000 + 1;
    if (!Number.isFinite(days) || days < 1 || days > 366) {
      setError("Choose a range of 1–366 inclusive UTC days.");
      return null;
    }
    const exact = id.trim();
    if (exact && !/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(exact)) {
      setError("Use up to 128 letters, digits, periods, underscores, colons, or hyphens, starting with a letter or digit.");
      return null;
    }
    const query = new URLSearchParams(dates);
    if (projectId) query.set("project_id", projectId);
    if (keyId) query.set("key_id", keyId);
    if (exact) query.set("customer_id", exact);
    return query;
  };
  const reset = () => { setPage(null); setAfter([null]); setError(""); setExportStatus(""); };
  const load = async (cursors: (string | null)[]) => {
    const query = parameters();
    if (!query) return;
    const cursor = cursors.at(-1);
    if (cursor) query.set("after", cursor);
    const request = new AbortController();
    loadRequest.current = request;
    setBusy(true); setError("");
    try {
      const result = await api(`${nativePath}?${query}`, { signal: request.signal }) as CustomerPage;
      if (!request.signal.aborted) { setPage(result); setAfter(cursors); }
    } catch {
      if (!request.signal.aborted) setError("Gateway customer usage is unavailable. Retry or choose a shorter date range.");
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  };
  const exportCsv = async (copy: boolean) => {
    const query = parameters();
    if (!query) return;
    const path = `${nativePath}/export.csv?${query}`;
    if (copy) {
      try { await onCopyExport(path); setExportStatus("Export curl copied."); }
      catch { setExportStatus("Could not copy the export command."); }
      return;
    }
    const request = new AbortController();
    exportRequest.current = request;
    setExporting(true); setExportStatus("Exporting Gateway customer usage…");
    try {
      await onExport(path, dates, request.signal);
      if (!request.signal.aborted) setExportStatus("Customer CSV saved.");
    } catch {
      if (!request.signal.aborted) setExportStatus("Export could not finish. Retry or use Copy export curl.");
    } finally {
      if (!request.signal.aborted) setExporting(false);
    }
  };
  if (!projectId && !keyId) return <p>Select a project or virtual key and apply filters to view Gateway customer usage.</p>;

  return <div className="grid min-w-0 gap-[var(--rg-space-4)]">
    <p className="help">Relayna Gateway groups requests by the x-customer-id header. Choose whole UTC days and optionally filter by exact customer ID.</p>
    <form id="gateway-customer-usage-form" className="form-grid" onSubmit={event => { event.preventDefault(); void load([null]); }}>
      <Field label="From (UTC day)"><Input type="date" required disabled={busy || exporting} value={dates.start_date} onChange={event => { setDates({ ...dates, start_date: event.target.value }); reset(); }} /></Field>
      <Field label="To (UTC day)"><Input type="date" required disabled={busy || exporting} value={dates.end_date} onChange={event => { setDates({ ...dates, end_date: event.target.value }); reset(); }} /></Field>
      <Field label="Customer ID (exact)"><Input type="search" maxLength={128} disabled={busy || exporting} value={id} onChange={event => { setId(event.target.value); reset(); }} /></Field>
      <div className="actions wide-field"><Button type="submit" disabled={busy}>{busy ? "Loading customer usage…" : "Load customer usage"}</Button></div>
    </form>
    <p id={scopeId} className="subtle min-w-0 break-words">
      <strong>Report and CSV</strong> · {projectId && <>Project {projectLabel || projectId} · </>}
      {keyId ? <>Key {keyLabel || keyId}</> : "All keys"} · {id.trim() ? <>Customer {id.trim()}</> : "All customers"} ·{" "}
      {dates.start_date && dates.end_date ? <>{dates.start_date} through {dates.end_date} UTC</> : "Choose both UTC dates"}.
      <br />Provider, model, status and other Usage filters do not apply. Export includes all matching pages.
    </p>
    <div className="actions">
      <Button aria-describedby={scopeId} disabled={exporting} onClick={() => void exportCsv(false)}>Export Gateway customers (CSV)</Button>
      {exporting && <Button onClick={() => { exportRequest.current?.abort(); setExporting(false); setExportStatus("Export cancelled."); }}>Cancel export</Button>}
      <Button aria-describedby={scopeId} onClick={() => void exportCsv(true)}>Copy export curl</Button>
    </div>
    <p role="status" className={exportStatus ? "help" : "sr-only"}>{exportStatus}</p>
    {error && <p role="alert">{error}</p>}
    {page && <div className="grid min-w-0 gap-[var(--rg-space-3)]" aria-busy={busy}>
      {page.customers.length ? <div className="table-wrap"><table>
        <caption className="sr-only">Gateway customer usage for the applied scope and UTC days</caption>
        <thead><tr><th scope="col">Customer ID</th><th scope="col">Requests</th><th scope="col">Recorded tokens</th><th scope="col">Recorded cost (USD)</th><th scope="col">Requests with cost</th></tr></thead>
        <tbody>{page.customers.map(row => <tr key={row.customer_id}>
          <th scope="row"><code>{row.customer_id}</code></th><td>{row.requests.toLocaleString()}</td><td>{row.total_tokens?.toLocaleString() ?? "—"}</td>
          <td>{row.recorded_cost_usd === null ? "—" : usd.format(row.recorded_cost_usd)}</td><td>{row.requests_with_cost.toLocaleString()}</td>
        </tr>)}</tbody>
      </table></div> : <p>No tagged requests for the selected scope and dates.</p>}
      {(after.length > 1 || page.next_after) && <div className="actions" role="group" aria-label="Customer pagination">
        <Button disabled={busy || after.length === 1} onClick={() => void load(after.slice(0, -1))}>Previous customer page</Button>
        <Button disabled={busy || !page.next_after} onClick={() => void load([...after, page.next_after])}>Next customer page</Button>
      </div>}
    </div>}
  </div>;
}

export function mountCustomerUsage(host: HTMLElement, props: Props) {
  const root = createRoot(host);
  root.render(<CustomerUsage {...props} />);
  return () => root.unmount();
}
