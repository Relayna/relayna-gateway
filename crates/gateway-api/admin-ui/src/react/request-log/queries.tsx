import { useEffect, useState } from "react";
import { Button, Dialog, Input, NativeSelect } from "../../components/ui";
import { dimensions, label, post, type Api, type Dimension, type Filters, type Option, type Params } from "./types";

export function fields(filters: Filters) {
  return (Object.keys(filters) as Dimension[]).flatMap(key =>
    filters[key]!.map(option => ({ key, ...option })));
}

export function toggle(filters: Filters, key: Dimension, option: Option) {
  const values = filters[key] ?? [];
  const list = values.some(v => v.value === option.value)
    ? values.filter(v => v.value !== option.value)
    : [...values, option];
  const result = { ...filters, [key]: list };
  if (!list.length) delete result[key];
  return result;
}

export function values(filters: Filters) {
  return Object.fromEntries(Object.entries(filters).map(([key, options]) =>
    [key, options.map(o => o.value)]));
}

type Modal = { close: () => void; trigger: HTMLElement; canRead: boolean };

function choices(read: boolean, except?: string) {
  return Object.entries(dimensions).filter(([key]) => key !== except && (read || key !== "content"))
    .map(([key, text]) => <option key={key} value={key}>{text}</option>);
}

export function FilterDialog({ api, params, filters, trigger, canRead, close, apply }: Modal & {
  api: Api; params: Params; filters: Filters; apply: (draft: Filters) => void;
}) {
  const [draft, setDraft] = useState(filters);
  const [field, setField] = useState<Dimension>("key");
  const [find, setFind] = useState("");
  const [items, setItems] = useState<Option[] | null>(null);
  const [error, setError] = useState(false);
  const [retry, setRetry] = useState(0);
  const selected = draft[field] ?? [];
  const count = fields(draft).length;
  // Facets ignore their own selections, so toggling a checkbox never
  // refetches the list under the pointer or moves keyboard focus.
  const otherFilters = JSON.stringify({ ...values(draft), [field]: undefined });
  useEffect(() => {
    const request = new AbortController();
    setItems(null);
    setError(false);
    const timer = window.setTimeout(async () => {
      try {
        const page = await post<{ rows: Option[] }>(api, "search", {
          ...params, filters: JSON.parse(otherFilters), facet: field, offset: 0, find,
        }, request.signal);
        if (!request.signal.aborted) setItems(page.rows);
      } catch {
        if (!request.signal.aborted) setError(true);
      }
    }, find ? 250 : 0);
    return () => { clearTimeout(timer); request.abort(); };
  }, [api, params, field, find, otherFilters, retry]);

  return <Dialog title="Filter requests" description="Match any value within a filter and all applied filters together."
    restoreFocus={trigger} onClose={close} footer={<div className="log-equal">
      <Button onClick={() => setDraft({})}>Clear filters</Button>
      <Button onClick={close}>Cancel</Button>
      <Button variant="default" onClick={() => apply(draft)}>Apply ({count})</Button>
    </div>}>
    <div className="log-fields">
      <label>Filter by<NativeSelect value={field} onChange={e => { setField(e.target.value as Dimension); setFind(""); }}>
        {choices(canRead)}
      </NativeSelect></label>
      <label>Find values<Input type="search" autoComplete="off" maxLength={128} value={find} onChange={e => setFind(e.target.value)} /></label>
    </div>
    <p className="subtle">Up to 100 matches by frequency. Select up to 64 values per filter.</p>
    <div className="log-options" role="group" aria-label={dimensions[field]}>
      {error ? <div role="alert">Could not load values. <Button onClick={() => setRetry(retry + 1)}>Retry</Button></div>
        : !items ? <p role="status">Loading values…</p> : !items.length ? <p role="status">No matching values.</p>
        : items.map(item => {
          const checked = selected.some(o => o.value === item.value);
          return <label key={item.value} className="log-choice">
            <input type="checkbox" checked={checked} disabled={!checked && selected.length >= 64}
              onChange={() => setDraft(toggle(draft, field, item))} />
            <span>{label(field, item.label || item.value)}
              {item.label && item.label !== item.value && item.value && <small> · {item.value.slice(-8)}</small>}
            </span>
            <span className="subtle">{item.count.toLocaleString()}</span>
          </label>;
        })}
    </div>
  </Dialog>;
}

export function GroupDialog({ groups, canRead, trigger, close, apply }: Modal & {
  groups: Dimension[]; apply: (groups: Dimension[]) => void;
}) {
  const [first, setFirst] = useState<Dimension | "">(groups[0] || "");
  const [second, setSecond] = useState<Dimension | "">(groups[1] || "");
  return <Dialog title="Group requests" description="Totals include all matching requests in the time range, across pages."
    restoreFocus={trigger} onClose={close} footer={<div className="log-equal">
      <Button onClick={() => apply([])}>Ungroup</Button>
      <Button onClick={close}>Cancel</Button>
      <Button variant="default" onClick={() => apply([first, second].filter(Boolean) as Dimension[])}>Apply</Button>
    </div>}>
    <div className="log-fields">
      <label>Group by<NativeSelect value={first} onChange={e => {
        const value = e.target.value as Dimension;
        setFirst(value);
        if (!value || value === second) setSecond("");
      }}>
        <option value="">No groups</option>{choices(canRead)}
      </NativeSelect></label>
      <label>Then by<NativeSelect value={second} disabled={!first} onChange={e => setSecond(e.target.value as Dimension)}>
        <option value="">None</option>{choices(canRead, first)}
      </NativeSelect></label>
    </div>
  </Dialog>;
}

export function range(minutes: number) {
  const now = Date.now();
  return { from: new Date(now - minutes * 60_000).toISOString(), to: new Date(now).toISOString() };
}

function local(iso: string) {
  const date = new Date(iso);
  return new Date(date.valueOf() - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}

export function DateDialog({ params, trigger, close, apply }: Omit<Modal, "canRead"> & {
  params: Params; apply: (period: ReturnType<typeof range>) => void;
}) {
  const [start, setStart] = useState(local(params.from));
  const [end, setEnd] = useState(local(params.to));
  const delta = Date.parse(end) - Date.parse(start);
  const valid = delta > 0 && delta <= 7 * 86_400_000;
  return <Dialog title="Custom time range" description="Use local time. Choose up to seven days."
    restoreFocus={trigger} onClose={close} footer={<div className="log-equal">
      <Button onClick={close}>Cancel</Button>
      <Button variant="default" disabled={!valid} onClick={() => apply({
        from: new Date(start).toISOString(), to: new Date(end).toISOString(),
      })}>Apply range</Button>
    </div>}>
    <div className="log-fields">
      <label>From<Input type="datetime-local" value={start} onChange={e => setStart(e.target.value)} /></label>
      <label>To<Input type="datetime-local" value={end} onChange={e => setEnd(e.target.value)} /></label>
    </div>
    {!valid && <p role="alert">End time must be after the start and within seven days.</p>}
  </Dialog>;
}
