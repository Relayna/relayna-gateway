import { useEffect, useState } from "react";
import { Button, Dialog, Input } from "../../components/ui";
import { providerName } from "../../provider-brand";
import { base, type Api } from "./types";
import { Overrides, Redaction, providers, type Catalog, type Config, type Policy } from "./policy";

const path = `${base}/settings`;
const clean = (policy: Policy) => ({
  ...policy,
  service_allowlists: Object.fromEntries(Object.entries(policy.service_allowlists).map(([name, paths]) =>
    [name, paths.map(p => p.trim()).filter(Boolean)])),
});
const projection = (s: Policy) => JSON.stringify([s.include_tools, s.rules, s.service_allowlists]);

export function LogSettings({ api }: { api: Api }) {
  const [config, setConfig] = useState<Config | null>(null);
  const [policy, setPolicy] = useState<Policy | null>(null);
  const [catalog, setCatalog] = useState<Catalog>({ providers, services: {}, connections: {} });
  const [limited, setLimited] = useState(false);
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [trigger, setTrigger] = useState<HTMLElement | null>(null);

  useEffect(() => {
    setError("");
    setLimited(false);
    const request = new AbortController();
    const get = (url: string) => api(url, { signal: request.signal, cache: "no-store" });
    get(path).then(result => {
      if (request.signal.aborted) return;
      const config = result as Config;
      setConfig(config);
      setPolicy(config.settings);
    }).catch(() => {
      if (!request.signal.aborted) setError("Unable to load the request log policy. Check your settings permission.");
    });
    const inventory = async (route: "providers" | "services") => {
      try {
        const result = await get(`/admin-ui/admin/${route}`) as { name: string; id: string; provider: string }[];
        if (request.signal.aborted) return;
        const key = route === "providers" ? "connections" : "services";
        const labels = Object.fromEntries(result.map(item => route === "providers"
          ? [item.id, `${item.name} · ${providerName(item.provider)}`] : [item.name, item.name]));
        setCatalog(previous => ({ ...previous, [key]: labels }));
      } catch {
        if (!request.signal.aborted) setLimited(true);
      }
    };
    void inventory("providers");
    void inventory("services");
    return () => request.abort();
  }, [api, attempt]);

  if (!policy || !config) return error
    ? <div className="notice" role="alert">{error} <Button onClick={() => setAttempt(attempt + 1)}>Retry</Button></div>
    : <p role="status">Loading request log settings…</p>;

  const dirty = config.settings !== policy;
  const change = (patch: Partial<Policy>) => {
    setSaved(false);
    setPolicy({ ...policy, ...patch });
  };
  const edited = clean(policy);
  const rulesChanged = projection(edited) !== projection(config.settings);
  const save = async () => {
    setTrigger(null);
    setError("");
    setBusy(true);
    try {
      const result = await api(path, {
        method: "PUT", body: JSON.stringify({ revision: config.revision, settings: edited }),
      }) as Config;
      setConfig(result);
      setPolicy(result.settings);
      setSaved(true);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return <form id="log-policy" data-dirty={dirty} className="log-policy" onSubmit={e => {
    e.preventDefault();
    setTrigger(e.currentTarget.querySelector<HTMLButtonElement>("button[type=submit]"));
  }}>
    <fieldset disabled={busy}>
      <section className="panel">
        <div className="log-between">
          <h3>Request logging</h3>
          <span className={`badge ${policy.enabled ? "good" : "neutral"}`}>{policy.enabled ? "Enabled" : "Off"}</span>
        </div>
        <label className="check"><input type="checkbox" checked={policy.enabled}
          onChange={e => change({ enabled: e.target.checked })} />Capture request log content</label>
        <p className="subtle">Turning this off stops capture and hides stored content across all scopes. Traffic, usage, and audit metadata remain available.</p>
        <div className="log-fields">
          <label className="check"><input type="checkbox" checked={policy.request}
            onChange={e => change({ request: e.target.checked })} />Capture requests by default</label>
          <label className="check"><input type="checkbox" checked={policy.response}
            onChange={e => change({ response: e.target.checked })} />Capture responses by default</label>
          <label>Preview retention · days (1–30)<Input type="number" required min={1} max={30} value={policy.retention_days || ""}
            onChange={e => change({ retention_days: Number(e.target.value) })} /></label>
          <label>Body limit · bytes per side (1,024–65,536)<Input type="number" required min={1024} max={65536} value={policy.max_bytes || ""}
            onChange={e => change({ max_bytes: Number(e.target.value) })} /></label>
        </div>
        <label className="check"><input type="checkbox" checked={policy.include_tools}
          onChange={e => change({ include_tools: e.target.checked })} />Include supported tool calls and results</label>
        <p className="subtle">Oversized bodies are skipped. Retention changes apply to new captures. Tool data may include customer information.</p>
      </section>
      <section className="panel">
        <h3>Encrypted originals and access</h3>
        <p className="subtle">Originals preserve values behind reversible masks. Recognized credentials and permanently removed fields are excluded. Reveal requires retention and a named admin, confirmation, a reason and a successful audit write.</p>
        {!config.encryption_ready && <p className="log-warning">Mount an encryption key file on every replica to enable retention.</p>}
        {!config.reveal_ready && <p className="subtle">Configure the reveal member list and encryption keys before enabling access.</p>}
        <div className="log-fields">
          <label className="check"><input type="checkbox" checked={policy.retain_originals} disabled={!policy.retain_originals && !config.encryption_ready}
            onChange={e => change({ retain_originals: e.target.checked, allow_reveal: e.target.checked && policy.allow_reveal })} />Retain encrypted originals by default</label>
          <label className="check"><input type="checkbox" checked={policy.allow_reveal}
            disabled={!policy.allow_reveal && (!config.reveal_ready || !policy.retain_originals)}
            onChange={e => change({ allow_reveal: e.target.checked })} />Allow audited reveal by default</label>
          <label>Original retention · hours (1–24)<Input type="number" min={1} max={24} required value={policy.original_hours || ""}
            onChange={e => change({ original_hours: Number(e.target.value) })} /></label>
        </div>
      </section>
      {limited && <p className="notice" role="alert">Some inventory is unavailable. Saved overrides are preserved.</p>}
      <Overrides policy={policy} change={change} catalog={catalog} config={config} />
      <Redaction policy={policy} change={change} />
    </fieldset>
    <div className="form-actions sticky-form-actions">
      {error && <span role="alert">{error}</span>}
      {saved && <span role="status">Request log settings saved.</span>}
      <Button variant="default" type="submit" disabled={!dirty || busy}>{busy ? "Saving…" : "Save log settings"}</Button>
    </div>
    {trigger && <Dialog title="Save request log settings?" restoreFocus={trigger} onClose={() => setTrigger(null)}
      description="This changes capture and access for the whole gateway. The update will be audited."
      footer={<div className="log-equal">
        <Button onClick={() => setTrigger(null)}>Cancel</Button>
        <Button variant="default" onClick={save}>Confirm and save</Button>
      </div>}>
      <p>{policy.enabled ? "New captures will use the updated defaults and overrides." : "Capture and content access will be disabled."}</p>
      {rulesChanged && <p className="log-warning">Changing tool capture, field allowlists or redaction rules permanently hides all previous request and response bodies.</p>}
    </Dialog>}
  </form>;
}
