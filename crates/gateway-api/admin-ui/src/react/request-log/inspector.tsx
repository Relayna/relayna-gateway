import { useState } from "react";
import { Button } from "../../components/ui";
import { Exchange } from "./exchange";
import { millis, names, title, type Api, type Row } from "./types";

export type Actions = {
  investigate: (row: Row, trigger: HTMLElement) => void;
  usage: (row: Row) => void;
};

export function Outcome({ row }: { row: Row }) {
  return <span className={`badge ${row.failed ? "bad" : "good"}`}>
    {row.status && `${row.status} · `}{names[row.outcome]}
  </span>;
}

export function Glyph({ row }: { row: Row }) {
  return <span className="log-glyph" aria-hidden="true">
    <i className={`ti ti-${row.kind === "llm" ? "robot" : "cube"}`} />
  </span>;
}

export function cost(row: Row) {
  const usd = row.usage?.estimated_cost_usd;
  return usd == null ? "—" : usd.toLocaleString("en-US", {
    style: "currency", currency: "USD", minimumFractionDigits: 4, maximumFractionDigits: 8,
  });
}

function Pairs({ items }: { items: Record<string, string | number | null | undefined> }) {
  return <dl className="log-pairs">{Object.entries(items).map(([key, value]) =>
    <div key={key}><dt>{key}</dt><dd>{value === "" || value == null ? "—" : value}</dd></div>)}</dl>;
}

function Timing({ row }: { row: Row }) {
  return <>
    <h4>Gateway · {millis(row.duration)}</h4>
    <p className="subtle">A dash means no measurement was recorded. Response milestones start at the beginning of each attempt.</p>
    {row.timings.map(t => <section key={t.attempt} className="log-part">
      <h4>Attempt {t.attempt} · {t.provider || row.service}</h4>
      <Pairs items={{
        DNS: t.dns_us == null ? null : `${t.dns_us} μs`,
        "TCP connect": t.tcp_connect_us == null ? null : `${t.tcp_connect_us} μs`,
        "TLS handshake": t.tls_handshake_us == null ? null : `${t.tls_handshake_us} μs`,
        "Response headers": millis(t.response_headers_ms), "First byte": millis(t.first_body_byte_ms),
        "First token": millis(t.first_token_ms), Total: millis(t.total_ms),
        "Upstream HTTP": t.upstream_status, "Failure code": t.failure_code,
      }} />
    </section>)}
    {!row.timings.length && <p>Upstream timings unavailable.</p>}
  </>;
}

function Diagnostics({ row, actions }: { row: Row; actions: Actions }) {
  const usage = row.usage;
  return <>
    <Pairs items={{
      "Completed": new Date(row.completed_at).toLocaleString(),
      "Request ID": row.request_id, "Traffic ID": row.id,
      Project: row.project_label, "Virtual key": row.key_label,
      Provider: row.provider, Connection: row.connection_label, Model: row.model, Service: row.service,
      "Service version": usage?.service_version, "Routing mode": row.routing_mode,
      Protocol: row.protocol, Attempts: row.attempts, "Client HTTP": row.status,
      "Upstream HTTP": row.upstream_status,
      "Failure source": row.failure_source, "Failure stage": row.failure_stage, "Failure code": row.failure_code,
      "Trace ID": usage?.trace_id, "Input tokens": usage?.input_tokens, "Output tokens": usage?.output_tokens,
      "Total tokens": usage?.total_tokens, "Estimated cost": cost(row), "Cost source": usage?.cost_source,
    }} />
    <div className="log-equal">
      <Button onClick={e => actions.investigate(row, e.currentTarget)}>Investigate traffic</Button>
      {(row.project || row.key) && <Button onClick={() => actions.usage(row)}>Usage &amp; cost</Button>}
    </div>
  </>;
}

export function Inspector({ row, api, actions, canRead, canReveal, index, count, select, back }: {
  row: Row; api: Api; actions: Actions; canRead: boolean; canReveal: boolean;
  index: number; count: number; select: (index: number) => void; back: () => void;
}) {
  const [tab, setTab] = useState("Exchange");
  const timing = row.timings.at(-1);
  return <section className="log-inspector" aria-label="Request details" tabIndex={-1}>
    <div className="log-between log-step">
      <Button size="sm" variant="ghost" className="log-back" onClick={back}>
        <i className="ti ti-arrow-left" aria-hidden="true" />Back to results
      </Button>
      <span className="subtle">{index + 1} of {count} on page</span>
      <div className="log-equal">
        <Button size="icon" disabled={!index} aria-label="Previous request" onClick={() => select(index - 1)}>
          <i className="ti ti-chevron-left" aria-hidden="true" />
        </Button>
        <Button size="icon" disabled={index === count - 1} aria-label="Next request" onClick={() => select(index + 1)}>
          <i className="ti ti-chevron-right" aria-hidden="true" />
        </Button>
      </div>
    </div>
    <div className="log-detail-body" key={row.id}>
      <div className="log-between"><h3><Glyph row={row} /> {title(row)}</h3><Outcome row={row} /></div>
      <p className="log-route">{row.method} {row.endpoint} {row.streaming && " · Streaming"}</p>
      <p className="subtle">{row.project_label} · {row.key_label} · {new Date(row.completed_at).toLocaleString()}</p>
      {row.failure_code && <p className="log-warning">{row.failure_code}</p>}
      <dl className="log-stats">
        <div><dt>Duration</dt><dd>{millis(row.duration)}</dd></div>
        {row.kind === "llm" ? <>
          <div><dt>First token</dt><dd>{millis(timing?.first_token_ms)}</dd></div>
          <div><dt>Tokens</dt><dd>{row.usage?.total_tokens?.toLocaleString() ?? "—"}</dd></div>
        </> : <>
          <div><dt>First byte</dt><dd>{millis(timing?.first_body_byte_ms)}</dd></div>
          <div><dt>Attempts</dt><dd>{row.attempts}</dd></div>
        </>}
        <div><dt>Est. cost</dt><dd>{cost(row)}</dd></div>
      </dl>
      <div className="log-segments" role="group" aria-label="Inspector section">
        {["Exchange", "Timing", "Diagnostics"].map(name => <Button size="sm" key={name}
          aria-pressed={tab === name} onClick={() => setTab(name)}>{name}</Button>)}
      </div>
      <div className="log-tab">
        {tab === "Exchange" && <Exchange row={row} api={api} canRead={canRead} canReveal={canReveal} />}
        {tab === "Timing" && <Timing row={row} />}
        {tab === "Diagnostics" && <Diagnostics row={row} actions={actions} />}
      </div>
    </div>
  </section>;
}
