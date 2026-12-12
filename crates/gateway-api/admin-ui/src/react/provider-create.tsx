/// <reference types="vite/client" />

import { useId, useRef, useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";
import { providerCatalog } from "../provider-brand";
import { Button, Dialog, Field, Input, NativeSelect, Select } from "../components/ui";
import { FoundryIdentityFields } from "./foundry-editor";

type Props = {
  onSave: (body: Record<string, unknown>) => Promise<void>;
  draft?: ProviderDraft;
  onClose: (draft?: ProviderDraft) => void;
  onOpenLiteLlmSettings?: () => void;
  restoreFocus?: HTMLElement | null;
};

const providerOptions = Object.entries(providerCatalog).map(([value, { label, light, dark }]) => ({
  value,
  label,
  icon: <span className="provider-mark" aria-hidden="true">
    <img src={light} alt="" className={dark ? "provider-mark-light" : undefined} />
    {dark && <img src={dark} alt="" className="provider-mark-dark" />}
  </span>,
}));

const nativeProviders = {
  "openai-compatible": { endpoint: "https://api.openai.com", authentication: "Gateway sends the key as an Authorization bearer." },
  anthropic: { endpoint: "https://api.anthropic.com", authentication: "Gateway sends the key in the x-api-key header." },
};

const serviceProviders = {
  vllm: "http://vllm:8000",
  sglang: "http://sglang:30000",
  ollama: "http://ollama:11434",
  litellm: "http://litellm:4000",
};

// Only copy known non-secret fields. Never keep the form, its FormData or a password input.
function readProviderDraft(form: HTMLFormElement, provider: string, serviceName: string, headerMode: string) {
  const value = (name: string) => form.querySelector<HTMLInputElement | HTMLSelectElement>(`[name="${name}"]`)?.value ?? "";
  const endpoint = value("base_url");
  return {
    provider, serviceName, headerMode,
    name: value("name"),
    // An invalid origin may include userinfo, a signed query or a fragment.
    endpoint: /[@?#]/.test(endpoint) ? "" : endpoint,
    enabled: form.querySelector<HTMLInputElement>('input[name="enabled"]')!.checked,
    headerName: value("credential_header_name"),
    headerFormat: value("credential_header_value_format"),
    identity: { method: value("foundry_method"), tenant_id: value("tenant_id"), client_id: value("client_id") },
  };
}
type ProviderDraft = ReturnType<typeof readProviderDraft>;

export function ProviderCreate({ draft, onSave, onClose, onOpenLiteLlmSettings, restoreFocus }: Props) {
  const form = useRef<HTMLFormElement>(null);
  const grantHint = useId();
  const [initial, setInitial] = useState(draft);
  const [provider, setProvider] = useState(draft?.provider ?? "");
  const [serviceName, setServiceName] = useState(draft?.serviceName ?? "");
  const [headerMode, setHeaderMode] = useState(draft?.headerMode ?? "authorization_bearer");
  const [discarding, setDiscarding] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const foundry = provider === "azure-foundry";
  const native = nativeProviders[provider as keyof typeof nativeProviders];
  const serviceEndpoint = serviceProviders[provider as keyof typeof serviceProviders];
  const dismiss = () => {
    if (!busy) onClose(provider ? readProviderDraft(form.current!, provider, serviceName, headerMode) : undefined);
  };
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!provider || busy || discarding) return;
    const data = new FormData(event.currentTarget);
    const value = (name: string) => String(data.get(name) || "").trim();
    const body: Record<string, unknown> = { provider, name: value("name"), base_url: value("base_url"), enabled: data.has("enabled") };
    if (serviceEndpoint) body.service_name = value("service_name");
    if (foundry) {
      const method = value("foundry_method");
      body.foundry = { method, tenant_id: value("tenant_id") || null, client_id: value("client_id") || null };
      if (method === "client_secret") body.credential = String(data.get("credential") || "");
    } else {
      const secret = String(data.get("credential") || "");
      if (secret) body.credential = secret;
      if (!native) {
        body.credential_header_mode = headerMode;
        body.credential_header_name = headerMode === "custom_header" ? value("credential_header_name") : null;
        body.credential_header_value_format = headerMode === "custom_header" ? value("credential_header_value_format") : "raw";
      }
    }
    setBusy(true); setError("");
    try { await onSave(body); setBusy(false); onClose(); }
    catch (error) { setError(String(error instanceof Error ? error.message : error)); setBusy(false); }
  };
  return <Dialog layout="drawer" title="Add provider" description="Closing keeps this draft on the Providers page and clears credentials." restoreFocus={restoreFocus} onClose={dismiss}>
    <form ref={form} onSubmit={submit} className="grid gap-4">
      <fieldset disabled={busy || discarding} className="grid min-w-0 gap-4">
        <Field label="Provider"><Select value={provider} options={providerOptions} placeholder="Select a provider" disabled={busy || discarding} required
          onValueChange={value => { setInitial(undefined); setDiscarding(false); setProvider(value); setServiceName(value); setHeaderMode("authorization_bearer"); setError(""); }} /></Field>
        {provider && <div key={provider} className="grid gap-4">
          <div className="editor-section-heading"><i className="ti ti-server-2" aria-hidden="true" />Upstream connection</div>
          <Field label="Name"><Input name="name" required defaultValue={initial?.name} /></Field>
          <Field label={foundry ? "Project endpoint" : "Endpoint"} help={foundry ? "Copy the project endpoint from Foundry: https://ACCOUNT.services.ai.azure.com/api/projects/PROJECT. Use the project URL, not an agent or deployment URL." : (native || serviceEndpoint) ? "Enter the upstream origin. Gateway adds the route path." : "The upstream base URL reachable from the gateway."}>
            <Input name="base_url" required type="url" defaultValue={initial?.endpoint ?? native?.endpoint} placeholder={foundry ? "https://account.services.ai.azure.com/api/projects/project" : serviceEndpoint || "https://upstream.example.com"} />
          </Field>
          <label className="flex items-center gap-2 text-xs text-muted-foreground"><input name="enabled" type="checkbox" defaultChecked={initial?.enabled ?? true} />Enabled</label>
          {serviceEndpoint && <>
            <div className="editor-section-heading"><i className="ti ti-route" aria-hidden="true" />Service route</div>
            <Field label="Service name" help="Gateway registers this route in Services. Use a distinct name for each deployment.">
              <Input name="service_name" aria-describedby={grantHint} required maxLength={64} pattern="[a-z0-9](?:[a-z0-9\x2d]{0,62}[a-z0-9])?" value={serviceName} onChange={event => setServiceName(event.target.value)} />
            </Field>
            <div className="grid gap-1">
              <code className="break-all" aria-live="polite">/services/{serviceName || provider}/*</code>
              <p className="text-xs text-muted-foreground" id={grantHint}>A virtual key needs a grant for this service. The grant can reach upstream APIs, including management endpoints.</p>
            </div>
          </>}
          {foundry ? <FoundryIdentityFields identity={initial?.identity} /> : native ? <>
            <div className="editor-section-heading"><i className="ti ti-key" aria-hidden="true" />Authentication</div>
            <Field label="API key" help={native.authentication}><Input name="credential" type="password" autoComplete="new-password" required /></Field>
          </> : <>
            <div className="editor-section-heading"><i className="ti ti-key" aria-hidden="true" />Credential routing</div>
            <Field label="Default credential (optional)" help="Write-only upstream credential. Leave blank if this provider does not require a shared credential."><Input name="credential" type="password" autoComplete="new-password" /></Field>
            <Field label="Credential mode"><NativeSelect value={headerMode} onChange={event => setHeaderMode(event.target.value)}><option value="authorization_bearer">Authorization bearer</option><option value="custom_header">Custom header</option></NativeSelect></Field>
            {headerMode === "custom_header" && <>
              <Field label="Custom header"><Input name="credential_header_name" defaultValue={initial?.headerName} required placeholder="x-api-key" /></Field>
              <Field label="Header value" help="Choose Bearer credential if the upstream expects the value to start with Bearer."><NativeSelect name="credential_header_value_format" defaultValue={initial?.headerFormat}><option value="raw">Raw credential</option><option value="bearer">Bearer credential</option></NativeSelect></Field>
            </>}
          </>}
        </div>}
        {provider === "litellm" && onOpenLiteLlmSettings && <section aria-label="Existing LiteLLM routing" className="grid gap-2 text-sm text-muted-foreground">
          <h3 className="editor-section-heading"><i className="ti ti-route" aria-hidden="true" />Existing LiteLLM routing</h3>
          <p>Review legacy passthrough and credential mappings, plus the sensitive-path rules that apply to this connection.</p>
          <div><Button onClick={() => { dismiss(); onOpenLiteLlmSettings(); }}>Open LiteLLM routing</Button></div>
        </section>}
      </fieldset>
      {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
      <div className="editor-form-actions">
        {discarding ? <>
          <span role="alert">Discard this provider draft?</span>
          <Button autoFocus onClick={() => setDiscarding(false)}>Keep editing</Button>
          <Button variant="destructive" onClick={() => onClose()}>Discard</Button>
        </> : <>
          {provider && <Button type="submit" variant="default" disabled={busy}>{busy ? "Saving…" : "Save provider"}</Button>}
          <Button disabled={busy} onClick={dismiss}>{provider ? "Close" : "Cancel"}</Button>
          {provider && <Button variant="ghost" disabled={busy} onClick={() => setDiscarding(true)}>Discard draft</Button>}
        </>}
      </div>
    </form>
  </Dialog>;
}

export function mountProviderCreate({ onDraftChange, signal, ...props }: Omit<Props, "onClose"> & {
  onDraftChange: Props["onClose"];
  signal: AbortSignal;
}) {
  const host = document.createElement("div"); host.dataset.reactUi = ""; document.body.append(host);
  const root = createRoot(host);
  const close = () => {
    signal.removeEventListener("abort", close);
    root.unmount();
    host.remove();
  };
  signal.addEventListener("abort", close);
  root.render(<ProviderCreate {...props} onClose={draft => { onDraftChange(draft); close(); }} />);
  return close;
}
