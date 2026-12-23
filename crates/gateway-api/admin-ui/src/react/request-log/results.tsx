import { useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { Button, NativeSelect } from "../../components/ui";
import { cost, Glyph, Inspector, Outcome, type Actions } from "./inspector";
import {
  dimensions, label, millis, names, title, type Api, type Dimension, type Page, type Row,
} from "./types";

export const views = { List: "layout-list", Compact: "list", Details: "list-details" };
export type View = keyof typeof views;

function line(row: Row, mode: View) {
  const time = new Date(row.completed_at);
  return <>
    <Glyph row={row} />
    <span className="log-target">
      <strong>{title(row)}</strong>
      {mode !== "Compact" && <small>{row.project_label} · {row.key_label}</small>}
    </span>
    <span className="log-result-meta">
      <Outcome row={row} />
      <small><time title={time.toLocaleString()} dateTime={row.completed_at}>
        {time.toLocaleTimeString([], { hour12: false })}</time> · {millis(row.duration)}</small>
    </span>
    {mode === "Details" && <span className="log-extras">
      <span>{row.method} {row.endpoint}</span>
      <span>{[row.connection_label || row.provider, row.model, row.failure_code || names[row.content]].filter(Boolean).join(" · ")}</span>
      <span>{row.request_id} · {row.usage?.total_tokens != null && `${row.usage.total_tokens} tokens · `}{cost(row)}</span>
    </span>}
  </>;
}

function groupText(row: Row, key: Dimension) {
  if (key === "project" || key === "key" || key === "connection") {
    const text = row[`${key}_label` as const];
    if (row[key]) return `${text} · ${row[key].slice(-8)}`;
    return text || "Unspecified";
  }
  return label(key, row[key]);
}

type Props = {
  api: Api; actions: Actions; page: Page; groups: Dimension[]; order: string; view: View;
  offset: number; sort: (order: string) => void; paginate: (offset: number) => void; reset: () => void;
};

export function Results({ api, actions, page, groups, order, view, offset, sort, paginate, reset }: Props) {
  const [selected, setSelected] = useState("");
  const [inspecting, setInspecting] = useState(false);
  const [collapsed, setCollapsed] = useState<string[]>([]);
  const container = useRef<HTMLDivElement>(null);
  const active = useRef<HTMLButtonElement>(null);
  const { rows, total, failures, page_size: size } = page;

  function groupId(row: Row, level: number) {
    return JSON.stringify(groups.slice(0, level + 1).map(key => row[key]));
  }
  const visible = rows.filter(r => groups.every((_, i) => !collapsed.includes(groupId(r, i))));
  const current = visible.find(r => r.id === selected) ?? visible[0];
  const index = visible.indexOf(current);

  useLayoutEffect(() => {
    const button = active.current;
    const list = button?.parentElement;
    if (!button || !list) return;
    const { top, bottom } = button.getBoundingClientRect();
    const bounds = list.getBoundingClientRect();
    if (top < bounds.top || bottom > bounds.bottom) list.scrollTop += top - bounds.top - list.clientHeight / 3;
  }, [view, current]);

  useLayoutEffect(() => {
    if (inspecting && window.matchMedia("(max-width: 760px)").matches) {
      const details = container.current!.querySelector<HTMLElement>(".log-inspector")!;
      details.focus({ preventScroll: true });
      details.scrollIntoView({ block: "start" });
    }
  }, [inspecting]);

  function choose(position: number) {
    setSelected(visible[position].id);
    setInspecting(true);
  }

  function move(event: KeyboardEvent) {
    if (!["ArrowUp", "ArrowDown"].includes(event.key)) return;
    event.preventDefault();
    const next = visible[index + (event.key === "ArrowUp" ? -1 : 1)];
    if (!next) return;
    setSelected(next.id);
    const buttons = container.current!.querySelectorAll<HTMLButtonElement>(".log-row");
    buttons[visible.indexOf(next)].focus({ preventScroll: true });
  }

  const lines: ReactNode[] = [];
  for (const [i, row] of rows.entries()) {
    for (const [level, key] of groups.entries()) {
      const id = groupId(row, level);
      const closed = collapsed.includes(id);
      if (!i || groupId(rows[i - 1], level) !== id) {
        const count = level ? row.group_1 : row.group_0;
        const errors = level ? row.failures_1 : row.failures_0;
        lines.push(<button type="button" key={id} className="log-group" data-level={level} aria-expanded={!closed}
          onClick={() => setCollapsed(closed ? collapsed.filter(v => v !== id) : [...collapsed, id])}>
          <i className={`ti ti-chevron-${closed ? "right" : "down"}`} aria-hidden="true" />
          <span>{dimensions[key]} · {groupText(row, key)}</span>
          <span>{count.toLocaleString()}{errors > 0 && <span className="log-failed"> · {errors} failed</span>}</span>
        </button>);
      }
      if (closed) break;
    }
    const position = visible.indexOf(row);
    if (position < 0) continue;
    const isSelected = row === current;
    lines.push(<button key={row.id} type="button" ref={isSelected ? active : undefined}
      aria-current={isSelected} className="log-row" data-mode={view}
      onClick={() => choose(position)} onFocus={() => setSelected(row.id)} onKeyDown={move}>
      {line(row, view)}
    </button>);
  }

  return <div className="log-split" ref={container} data-inspecting={inspecting && Boolean(current)}>
    <section className="log-results" aria-label="Matching requests">
      <header className="log-between">
        <strong role="status">{total.toLocaleString()} {total === 1 ? "request" : "requests"}{failures > 0 && <span className="log-failed"> · {failures.toLocaleString()} failed</span>}</strong>
        <label>Sort<NativeSelect value={order} onChange={e => sort(e.target.value)}>
          <option value="newest">Newest first</option><option value="oldest">Oldest first</option>
          <option value="slowest">Slowest first</option><option value="failures">Failures first</option>
        </NativeSelect></label>
      </header>
      <div className="log-list">
        {lines}
        {!rows.length && <div className="empty-state">
          <h3>No matching requests</h3><p>Try a wider time range or remove a filter.</p>
          <Button onClick={reset}>Reset search</Button>
        </div>}
      </div>
      {(offset > 0 || total > size) && <footer className="log-between">
        <span>{offset + 1}–{offset + rows.length} of {total.toLocaleString()}</span>
        <div className="log-equal">
          <Button size="sm" disabled={!offset} onClick={() => paginate(offset - size)}>Previous</Button>
          <Button size="sm" disabled={offset + size >= total} onClick={() => paginate(offset + size)}>Next</Button>
        </div>
      </footer>}
    </section>
    {current ? <Inspector row={current} api={api} actions={actions} canRead={page.can_read} canReveal={page.can_reveal}
      index={index} count={visible.length} select={choose}
      back={() => { setInspecting(false); requestAnimationFrame(() => active.current?.focus()); }} />
      : <div className="log-no-selection subtle">No request selected</div>}
  </div>;
}
