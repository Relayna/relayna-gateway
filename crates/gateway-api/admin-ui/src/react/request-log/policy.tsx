import { useState } from "react";
import { Button, Input, NativeSelect } from "../../components/ui";
import { providerName } from "../../provider-brand";

type Rule = { kind: "field"; path: string; action: string } | { kind: "text"; pattern: string };
type Scope = "providers" | "connections" | "services";
type Defaults = {
  request: boolean; response: boolean; retain_originals: boolean; allow_reveal: boolean;
  retention_days: number; original_hours: number;
};
type Override = { [K in keyof Defaults]?: Defaults[K] | null };
export type Policy = Defaults & Record<Scope, Record<string, Override>> & {
  enabled: boolean;
  max_bytes: number;
  include_tools: boolean;
  rules: Rule[];
  service_allowlists: Record<string, string[]>;
};
export type Config = { settings: Policy; revision: number; encryption_ready: boolean; reveal_ready: boolean };
export type Catalog = Record<Scope, Record<string, string>>;
type Edit = { policy: Policy; change: (patch: Partial<Policy>) => void };

export const providers = Object.fromEntries(
  ["litellm", "openai-compatible", "anthropic", "internal-service", "vllm", "sglang", "ollama", "azure-foundry"]
    .map(id => [id, providerName(id)]));
const scopes: Record<Scope, string> = { providers: "Provider", connections: "Connection", services: "Service" };
const toggles = { request: "Requests", response: "Responses", retain_originals: "Encrypted originals", allow_reveal: "Audited reveal" };

export function Overrides({ policy, change, catalog, config }: Edit & { catalog: Catalog; config: Config }) {
  const [scope, setScope] = useState<Scope>("providers");
  const [target, setTarget] = useState("");
  const entries = policy[scope];
  const allowlists = policy.service_allowlists;
  const targets = new Set([...Object.keys(catalog[scope]), ...Object.keys(entries)]);
  if (scope === "services") Object.keys(allowlists).forEach(id => targets.add(id));
  const rules = Object.hasOwn(entries, target) ? entries[target] : {};
  const hasList = scope === "services" && Object.hasOwn(allowlists, target);

  function update(patch: Override) {
    const next = { ...entries };
    const entry = { ...rules, ...patch };
    if (Object.values(entry).every(v => v == null)) delete next[target];
    else next[target] = entry;
    change({ [scope]: next });
  }
  function setList(paths?: string[]) {
    const next = { ...allowlists };
    if (paths) next[target] = paths;
    else delete next[target];
    change({ service_allowlists: next });
  }
  const saved = (Object.keys(scopes) as Scope[]).flatMap(kind =>
    [...new Set([...Object.keys(policy[kind]), ...(kind === "services" ? Object.keys(allowlists) : [])])]
      .map(id => ({ kind, id })));

  return <section className="panel">
    <h3>Provider and service overrides</h3>
    <p className="subtle" id="log-inherit">Inherit uses the gateway defaults. Across matching overrides, Off wins and the shortest explicit retention applies. The gateway switch overrides every scope.</p>
    {!!saved.length && <div className="log-chips" aria-label="Configured overrides">
      {saved.map(({ kind, id }) => <Button key={kind + id} size="sm"
        onClick={() => { setScope(kind); setTarget(id); }}>
        {scopes[kind]} · {Object.hasOwn(catalog[kind], id) ? catalog[kind][id] : id}
      </Button>)}
    </div>}
    <div className="log-fields">
      <label>Scope<NativeSelect value={scope} onChange={e => { setScope(e.target.value as Scope); setTarget(""); }}>
        {Object.entries(scopes).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
      </NativeSelect></label>
      <label>{scopes[scope]}<NativeSelect value={target} onChange={e => setTarget(e.target.value)}>
        <option value="">Select {scopes[scope].toLowerCase()}</option>
        {[...targets].map(id => <option key={id} value={id}>{Object.hasOwn(catalog[scope], id) ? catalog[scope][id] : id}</option>)}
      </NativeSelect></label>
    </div>
    {target && <>
      <div className="log-fields">
        {(Object.keys(toggles) as (keyof typeof toggles)[]).map(key =>
          <label key={key}>{toggles[key]}<NativeSelect aria-describedby="log-inherit" value={String(rules[key] ?? "")}
            onChange={e => update({ [key]: e.target.value === "" ? null : e.target.value === "true" })}>
            <option value="">Inherit ({policy[key] ? "On" : "Off"})</option>
            <option value="true" disabled={(key === "retain_originals" && !config.encryption_ready) || (key === "allow_reveal" && !config.reveal_ready)}>On</option>
            <option value="false">Off</option>
          </NativeSelect></label>)}
        {(["retention_days", "original_hours"] as const).map((key, i) =>
          <label key={key}>{i ? "Original hours" : "Preview days"} · blank inherits {policy[key]}
            <Input type="number" min={1} max={i ? 24 : 30} value={rules[key] ?? ""}
              onChange={e => update({ [key]: e.target.value === "" ? null : e.target.valueAsNumber })} />
          </label>)}
      </div>
      {entries[target] && <Button size="sm" onClick={() => {
        const next = { ...entries };
        delete next[target];
        change({ [scope]: next });
      }}>Reset overrides</Button>}
      {scope === "services" && <>
        <label className="check">
          <input type="checkbox" checked={hasList} onChange={e => setList(e.target.checked ? [] : undefined)} />
          Limit this service to approved JSON fields
        </label>
        {hasList && <label>Allowed field paths · one per line
          <textarea rows={4} placeholder="items[*].status" value={allowlists[target].join("\n")}
            onChange={e => setList(e.target.value.split("\n"))} />
          <small>Blank excludes all fields. Unlisted fields are removed permanently from both sides.</small>
        </label>}
      </>}
    </>}
  </section>;
}

export function Redaction({ policy, change }: Edit) {
  const rules = policy.rules;
  function set(index: number, rule: Rule) {
    change({ rules: rules.map((r, i) => i === index ? rule : r) });
  }
  return <section className="panel">
    <h3>Redaction rules</h3>
    <p className="subtle">Built-in filters remove recognized credentials and mask common identifiers. Add rules for your data. Never paste real secrets or customer details into a rule.</p>
    <p className="subtle" id="log-rule-help">Use dots for nested fields and [*] for array items. Patterns apply to text. Removing a field also excludes it from encrypted originals.</p>
    {rules.map((rule, i) => <div className="log-rule" key={i}>
      {rule.kind === "field" ? <>
        <label>Field path<Input required maxLength={192} value={rule.path} placeholder="items[*].address" aria-describedby="log-rule-help"
          onChange={e => set(i, { ...rule, path: e.target.value })} /></label>
        <label>Action<NativeSelect value={rule.action} onChange={e => set(i, { ...rule, action: e.target.value })}>
          <option value="redact">Mask</option>
          <option value="pseudonymize">Pseudonymize</option>
          <option value="remove">Remove permanently</option>
        </NativeSelect></label>
      </> : <label>Text pattern · regular expression<Input required maxLength={192} value={rule.pattern} aria-describedby="log-rule-help"
        onChange={e => set(i, { ...rule, pattern: e.target.value })} /></label>}
      <Button aria-label={`Delete rule ${i + 1}`} onClick={() => change({ rules: rules.filter((_, n) => n !== i) })}>
        <i className="ti ti-trash" aria-hidden="true" />Delete
      </Button>
    </div>)}
    <div className="log-equal">
      <Button disabled={rules.length >= 32} onClick={() => change({ rules: [...rules, { kind: "field", path: "", action: "redact" }] })}>Add field rule</Button>
      <Button disabled={rules.length >= 32 || rules.filter(r => r.kind === "text").length >= 8}
        onClick={() => change({ rules: [...rules, { kind: "text", pattern: "" }] })}>Add text rule</Button>
    </div>
  </section>;
}
