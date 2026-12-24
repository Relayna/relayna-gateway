import { useEffect, useMemo, useState } from "react";
import { createRoot } from "react-dom/client";
import { Button, Input, NativeSelect } from "../../components/ui";
import { DateDialog, fields, FilterDialog, GroupDialog, range, toggle, values } from "./queries";
import { Results, views, type View } from "./results";
import type { Actions } from "./inspector";
import { dimensions, label, post, type Api, type Dimension, type Filters, type Page } from "./types";
import { LogSettings } from "./settings";

type Props = { api: Api; project: string; actions: Actions; settings: () => void };
type DialogState = { name: "filters" | "groups" | "date"; trigger: HTMLElement };

function initial() {
  return {
    period: 60, dates: range(60), search: "", filters: {} as Filters,
    groups: ["project"] as Dimension[], order: "newest", offset: 0,
  };
}

export function RequestLog({ api, project, actions, settings }: Props) {
  const [view, setView] = useState<View>("List");
  const [query, setQuery] = useState(initial);
  const [text, setText] = useState("");
  const [showControls, setShowControls] = useState(false);
  const [modal, setModal] = useState<DialogState | null>(null);
  const [page, setPage] = useState<Page | null>(null);
  const [failed, setFailed] = useState(false);
  const { dates, groups, filters, search, order, offset, period } = query;
  const params = useMemo(() => ({
    ...dates, project_id: project || undefined, search, filters: values(filters), group_by: groups, order, offset,
  }), [dates, project, search, filters, groups, order, offset]);

  function change(patch: Partial<typeof query>) {
    setModal(null);
    setQuery(previous => ({ ...previous, offset: 0, ...patch }));
  }

  function refresh() {
    change({ dates: period ? range(period) : { ...dates } });
  }

  function reset() { setText(""); change(initial()); }

  useEffect(() => {
    if (text === search) return;
    const timer = window.setTimeout(() => change({ search: text }), 300);
    return () => clearTimeout(timer);
  }, [text, search]);

  useEffect(() => {
    const request = new AbortController();
    setPage(null);
    setFailed(false);
    post<Page>(api, "search", params, request.signal).then(data => {
      if (!request.signal.aborted) setPage(data);
    }).catch(() => {
      if (!request.signal.aborted) setFailed(true);
    });
    return () => request.abort();
  }, [api, params]);

  const active = fields(filters);
  const selected = filters.kind?.length === 1 ? filters.kind[0].value : "";
  const common = { canRead: Boolean(page?.can_read), close: () => setModal(null) };
  return <section className="panel request-log" aria-label="Request log explorer">
    <div className="log-tools">
      <div className="log-between">
        <div className="log-segments" role="group" aria-label="View">
          {(Object.keys(views) as View[]).map(mode =>
            <Button key={mode} size="sm" aria-pressed={view === mode} onClick={() => setView(mode)}>
              <i className={`ti ti-${views[mode]}`} aria-hidden="true" />{mode}
            </Button>)}
        </div>
        <div className="log-equal">
          <Button size="sm" className="log-mobile-filter" aria-expanded={showControls} aria-controls="log-query"
            onClick={() => setShowControls(!showControls)}>Search &amp; filters</Button>
          <Button size="sm" className="log-refresh" onClick={refresh}><i className="ti ti-refresh" aria-hidden="true" />Refresh</Button>
          <Button size="sm" onClick={settings}><i className="ti ti-settings" aria-hidden="true" />Log settings</Button>
        </div>
      </div>
      <div className="log-query" id="log-query" data-expanded={showControls}>
        <label className="log-search">Search metadata
          <Input type="search" maxLength={128} value={text} autoComplete="off" onChange={e => setText(e.target.value)}
            placeholder="ID, model, project, key or service" />
        </label>
        <label>Time range
          <NativeSelect value={period} onChange={e => {
            const minutes = Number(e.target.value);
            if (minutes) change({ period: minutes, dates: range(minutes) });
            else setModal({ name: "date", trigger: e.currentTarget });
          }}>
            <option value="5">Last 5 min</option><option value="15">Last 15 min</option>
            <option value="60">Last hour</option><option value="1440">Last 24 hours</option>
            <option value="10080">Last 7 days</option><option value="0">Custom range</option>
          </NativeSelect>
        </label>
        <div className="log-segments" role="group" aria-label="Request type">
          {["", "llm", "service"].map((kind, i) => <Button size="sm" key={kind} aria-pressed={selected === kind} onClick={() => {
            const next = { ...filters };
            if (!kind) delete next.kind;
            else next.kind = [{ value: kind, label: kind, count: 0 }];
            change({ filters: next });
          }}>{["All", "LLM", "Service"][i]}</Button>)}
        </div>
        <div className="log-equal">
          <Button onClick={e => setModal({ name: "filters", trigger: e.currentTarget })}>
            <i className="ti ti-adjustments-horizontal" aria-hidden="true" />Filters{active.length > 0 && ` (${active.length})`}
          </Button>
          <Button onClick={e => setModal({ name: "groups", trigger: e.currentTarget })}>
            <i className="ti ti-stack-2" aria-hidden="true" />Group by
          </Button>
        </div>
      </div>
      {(!period || !!groups.length || !!active.length) && <div className="log-chips">
        {!period && <Button size="sm" onClick={e => setModal({ name: "date", trigger: e.currentTarget })}>
          {new Date(dates.from).toLocaleString()} – {new Date(dates.to).toLocaleString()}
        </Button>}
        {groups.length > 0 && <Button size="sm" onClick={e => setModal({ name: "groups", trigger: e.currentTarget })}>
          <i className="ti ti-stack-2" aria-hidden="true" />Grouped by {groups.map(key => dimensions[key]).join(" → ")}
        </Button>}
        {active.map(({ key, ...item }) => {
          const text = `${dimensions[key]} · ${label(key, item.label || item.value)}`;
          return <Button key={`${key}/${item.value}`} size="sm" aria-label={`Remove ${text}`}
            onClick={() => change({ filters: toggle(filters, key, item) })}>
            {text}<i className="ti ti-x" aria-hidden="true" />
          </Button>;
        })}
        {!!active.length && <Button size="sm" variant="ghost" onClick={() => change({ filters: {} })}>Clear filters</Button>}
      </div>}
    </div>
    {modal?.name === "filters" && <FilterDialog {...common} trigger={modal.trigger} api={api} params={params} filters={filters} apply={filters => change({ filters })} />}
    {modal?.name === "groups" && <GroupDialog {...common} trigger={modal.trigger} groups={groups} apply={groups => change({ groups })} />}
    {modal?.name === "date" && <DateDialog {...common} trigger={modal.trigger} params={params} apply={dates => change({ period: 0, dates })} />}
    {failed ? <div role="alert" className="empty-state">
      <p>Request log unavailable. Check your permissions, time range and filters.</p>
      <div className="log-equal"><Button onClick={refresh}>Retry</Button><Button onClick={reset}>Reset search</Button></div>
    </div> : page ? <Results api={api} actions={actions} page={page} view={view} groups={groups} offset={offset}
      order={order} sort={order => change({ order })} paginate={offset => change({ offset })} reset={reset} />
      : <p className="empty-state" role="status">Loading requests…</p>}
  </section>;
}

export function mountRequestLog(host: HTMLElement, props: Props) {
  const root = createRoot(host);
  root.render(<RequestLog {...props} />);
  return () => root.unmount();
}

export function mountLogSettings(host: HTMLElement, api: Api) {
  const root = createRoot(host);
  root.render(<LogSettings api={api} />);
  return () => root.unmount();
}
