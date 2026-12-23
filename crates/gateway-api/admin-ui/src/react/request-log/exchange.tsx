import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Button, Dialog, NativeSelect } from "../../components/ui";
import { names, post, title, type Api, type Part, type Row, type Side } from "./types";

const reasons: Record<string, string> = {
  restricted: "Your account can see metadata only.",
  disabled: "Content is disabled by policy.",
  not_captured: "No content was captured for this side.",
  unavailable: "The content could not be safely processed.",
  expired: "The retention period has ended.",
  empty: "No body was received.",
  unsupported_media: "Unsupported, binary or encoded content.",
  incomplete: "The body was incomplete.",
  interrupted: "Only completed stream events are shown.",
  size_limit: "The body exceeded the capture limit.",
  unsafe_or_invalid: "This format could not be safely redacted.",
};

const formatValue = (value: unknown) => typeof value === "string" ? value : JSON.stringify(value, null, 2);
type Context = { row: Row; api: Api; side: Side };

function Reveal({ row, api, side, trigger, close }: Context & { trigger: HTMLElement; close: () => void }) {
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const [seconds, setSeconds] = useState(0);
  const cancel = useRef<HTMLButtonElement>(null);
  const text = useRef<HTMLPreElement>(null);
  const request = useRef(new AbortController());
  const deadline = useRef(0);
  const confirmed = useRef(false);

  // A reveal lives solely in this temporary text node. Never put it into
  // the inspector, the search result cache, browser storage or a URL.
  useLayoutEffect(() => {
    const clear = () => {
      text.current?.replaceChildren();
      request.current.abort();
    };
    const hide = () => { clear(); close(); };
    const blur = () => { if (confirmed.current) hide(); };
    const visibility = () => { if (document.hidden) hide(); };
    const timer = window.setInterval(() => {
      if (!deadline.current) return;
      const left = Math.ceil((deadline.current - Date.now()) / 1000);
      if (left <= 0) hide();
      else setSeconds(left);
    }, 250);
    window.addEventListener("blur", blur);
    window.addEventListener("pagehide", hide);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      clearInterval(timer);
      window.removeEventListener("blur", blur);
      window.removeEventListener("pagehide", hide);
      document.removeEventListener("visibilitychange", visibility);
      clear();
    };
  }, [close]);

  async function reveal() {
    confirmed.current = true;
    const { signal } = request.current;
    setBusy(true);
    setError(false);
    try {
      const part = await post<Part>(api, `${row.id}/reveal`, { side, reason, confirm: true }, signal);
      if (signal.aborted) return;
      const until = Math.min(Date.now() + 60_000, Date.parse(part.expires_at!));
      if (part.state !== "revealed" || part.side !== side || !(until > Date.now()) || document.hidden) {
        setError(true);
        return;
      }
      text.current!.textContent = formatValue(part.value);
      deadline.current = until;
      setSeconds(Math.ceil((until - Date.now()) / 1000));
      cancel.current!.focus();
    } catch {
      if (!signal.aborted) setError(true);
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }

  return <Dialog title={seconds ? `Sensitive ${side}` : `Reveal sensitive ${side}?`}
    description={`${title(row)} · ${row.request_id}`} initialFocus={cancel} onClose={close} restoreFocus={trigger}
    footer={<div className="log-equal">
      <Button ref={cancel} onClick={close}>{seconds ? "Hide now" : "Cancel"}</Button>
      {!seconds && <Button disabled={!reason || busy} variant="destructive" onClick={reveal}>
        {busy ? "Authorizing…" : "Reveal and audit"}
      </Button>}
    </div>}>
    {seconds ? <p className="log-warning">Access recorded. Hides in {seconds} s or when you leave this window.</p> : <>
      <p>This may expose personal or confidential data for up to 60 seconds. Only continue if you need it for this investigation. Permanently removed fields stay hidden.</p>
      <p className="log-warning">The audit log records your identity, this {side}, the time, reason and outcome of your attempt.</p>
      <label>Reason for access<NativeSelect value={reason} disabled={busy} onChange={e => setReason(e.target.value)}>
        <option value="">Choose a reason</option>
        <option value="incident">Incident investigation</option>
        <option value="support">Support case</option>
        <option value="redaction_review">Redaction review</option>
      </NativeSelect></label>
      {error && <p role="alert">Could not authorize and audit access to this content. It may have expired.</p>}
    </>}
    <pre className="log-payload" hidden={!seconds} ref={text} />
  </Dialog>;
}

function Preview({ value }: { value: unknown }) {
  const [json, setJson] = useState(false);
  const obj = value as { messages?: unknown; choices?: unknown; output_text?: unknown; text?: unknown };
  const items = obj?.messages ?? obj?.choices;
  const blocks = Array.isArray(items) ? items.map(item => item?.message ?? item)
    .filter(item => typeof item?.content === "string") : [];
  const text = obj?.output_text ?? obj?.text;
  if (!blocks.length && typeof text !== "string") return <pre className="log-payload">{formatValue(value)}</pre>;
  return <>
    <Button size="sm" variant="ghost" onClick={() => setJson(!json)}>{json ? "Readable view" : "View JSON"}</Button>
    {json ? <pre className="log-payload">{formatValue(value)}</pre> : blocks.length ?
      blocks.map((item, index) => <div className="log-message" key={index}>
        <strong>{typeof item.role === "string" ? item.role : "Message"}</strong>
        <p>{item.content}</p>
      </div>) : <p className="log-message">{String(text)}</p>}
  </>;
}

type Load = Part | "loading" | "error";
type Loads = Partial<Record<Side, Load>>;

function Panel({ row, api, side, canReveal, part, setPart }: Context & {
  canReveal: boolean; part?: Load; setPart: (part?: Load) => void;
}) {
  const request = useRef<AbortController | null>(null);
  const [trigger, setTrigger] = useState<HTMLElement | null>(null);
  useLayoutEffect(() => () => request.current?.abort(), []);
  const dismiss = useCallback(() => setTrigger(null), []);
  const current = typeof part === "object" ? part : null;
  const state = current?.state || row[`${side}_state` as const] || "not_captured";
  const reason = current?.reason || row[`${side}_reason` as const];
  const available = ["redacted", "partial"].includes(state);
  const open = available && current;
  async function load() {
    const controller = new AbortController();
    request.current = controller;
    setPart("loading");
    try {
      const result = await post<Part>(api, `${row.id}/preview`, { side }, controller.signal);
      if (!controller.signal.aborted) setPart(result);
    } catch {
      if (!controller.signal.aborted) setPart("error");
    }
  }
  const heading = side === "request" ? "Request" : "Response";
  return <section className="log-part" aria-label={heading}>
    <header className="log-between">
      <h4><i className={`ti ti-arrow-${side === "request" ? "up-right" : "down-left"}`} aria-hidden="true" /> {heading}</h4>
      <span className={`badge ${state === "partial" ? "warn" : "neutral"}`}>{names[state]}</span>
    </header>
    {(!available || reason) && <p className="subtle">{reasons[reason || state]}</p>}
    {available && !open && <>
      {part === "error" && <p role="alert">Preview unavailable. Check permissions or retry.</p>}
      <Button size="sm" disabled={part === "loading"} onClick={load}>
        <i className="ti ti-eye" aria-hidden="true" />
        {part === "loading" ? "Loading…" : `View redacted ${side}`}
      </Button>
    </>}
    {open && <>
      <div className="log-between">
        <span className="subtle">{open.format.toUpperCase()} · {open.source_bytes.toLocaleString()} bytes</span>
        <Button variant="ghost" size="sm" onClick={() => setPart()}>Hide {side}</Button>
      </div>
      <Preview value={open.value} />
      <p className="subtle">{Object.entries(open.summary ?? {}).map(([k, n]) => `${k} × ${n}`).join(" · ")}</p>
      {canReveal && open.can_reveal && <Button size="sm" onClick={e => setTrigger(e.currentTarget)}>
        <i className="ti ti-lock-open" aria-hidden="true" />Reveal {side}…
      </Button>}
      {trigger && <Reveal row={row} api={api} side={side} trigger={trigger} close={dismiss} />}
    </>}
  </section>;
}

export function Exchange({ row, api, canRead, canReveal }: Omit<Context, "side"> & {
  canRead: boolean; canReveal: boolean;
}) {
  const [expanded, setExpanded] = useState<HTMLElement | null>(null);
  const [parts, setParts] = useState<Loads>({});
  const available = [row.request_state, row.response_state].some(s => s === "partial" || s === "redacted");
  const loading = Object.values(parts).includes("loading");
  // Keep the two redacted previews across comparison layouts, but discard
  // both on expiry, a different request, changing tab, or leaving the page.
  useEffect(() => {
    const expiries = Object.values(parts).flatMap(p => typeof p === "object" && p.expires_at ? [Date.parse(p.expires_at)] : []);
    if (!expiries.length) return;
    const timer = window.setTimeout(() => setParts({}), Math.min(2_147_483_647, Math.min(...expiries) - Date.now()));
    return () => clearTimeout(timer);
  }, [parts]);
  if (!canRead) return <p className="subtle">{reasons.restricted}</p>;
  const body = <div className="log-parts">
    {(["request", "response"] as const).map(side => <Panel
      key={side} side={side} row={row} api={api} part={parts[side]} canReveal={canReveal}
      setPart={next => setParts(prev => ({ ...prev, [side]: next }))} />)}
  </div>;
  return <>
    {available && <div className="log-between log-security">
      <span><i className="ti ti-shield-lock" aria-hidden="true" /> Every content view is audited.</span>
      <Button size="sm" disabled={loading} onClick={e => setExpanded(e.currentTarget)}>
        <i className="ti ti-arrows-maximize" aria-hidden="true" />Compare
      </Button>
    </div>}
    {expanded ? <Dialog title="Compare request and response" description={`${title(row)} · Every content view is audited.`}
      restoreFocus={expanded} layout="comparison" onClose={() => {
        if (loading) setParts({});
        setExpanded(null);
      }}>{body}</Dialog> : body}
  </>;
}
