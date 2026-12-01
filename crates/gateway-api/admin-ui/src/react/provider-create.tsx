/// <reference types="vite/client" />

import { useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";
import openAiLight from "../assets/providers/openai-light.svg?inline";
import openAiDark from "../assets/providers/openai-dark.svg?inline";
import anthropicLight from "../assets/providers/anthropic-light.svg?inline";
import anthropicDark from "../assets/providers/anthropic-dark.svg?inline";
import foundryIcon from "../assets/providers/azure-foundry.svg?inline";
import liteLlmIcon from "../assets/providers/litellm.svg?inline";
import vllmIcon from "../assets/providers/vllm.svg?inline";
import sglangIcon from "../assets/providers/sglang.svg?inline";
import ollamaIcon from "../assets/providers/ollama.svg?inline";
import ollamaDarkIcon from "../assets/providers/ollama-dark.svg?inline";
import relaynaLight from "../../../../../docs/assets/brand/logos/mark-small-light.svg?inline";
import relaynaDark from "../../../../../docs/assets/brand/logos/mark-small-dark.svg?inline";
import { Button, Dialog, Field, Input, NativeSelect, Select } from "../components/ui";
import { FoundryIdentityFields } from "./foundry-editor";

type Props = {
  onSave: (body: Record<string, unknown>) => Promise<void>;
  onClose: () => void;
  onOpenLiteLlmSettings?: () => void;
  restoreFocus?: HTMLElement | null;
};

const providerCatalog: Record<string, { label: string; light: string; dark?: string }> = {
  "openai-compatible": { label: "OpenAI", light: openAiLight, dark: openAiDark },
  anthropic: { label: "Anthropic", light: anthropicLight, dark: anthropicDark },
  "azure-foundry": { label: "Azure Foundry", light: foundryIcon },
  vllm: { label: "vLLM", light: vllmIcon },
  sglang: { label: "SGLang", light: sglangIcon },
  ollama: { label: "Ollama", light: ollamaIcon, dark: ollamaDarkIcon },
  litellm: { label: "LiteLLM", light: liteLlmIcon },
  "internal-service": { label: "Internal service", light: relaynaLight, dark: relaynaDark },
};

export function providerName(provider: string) {
  return Object.hasOwn(providerCatalog, provider) ? providerCatalog[provider].label : provider;
}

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

export function ProviderCreate({ onSave, onClose, onOpenLiteLlmSettings, restoreFocus }: Props) {
  const [provider, setProvider] = useState("");
  const [serviceName, setServiceName] = useState("");
  const [headerMode, setHeaderMode] = useState("authorization_bearer");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const foundry = provider === "azure-foundry";
  const native = nativeProviders[provider as keyof typeof nativeProviders];
  const serviceEndpoint = serviceProviders[provider as keyof typeof serviceProviders];
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!provider) return;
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
  return <Dialog layout="drawer" title="Add provider" description="Choose the upstream you want Gateway to use." restoreFocus={restoreFocus} onClose={() => { if (!busy) onClose(); }}>
    <form onSubmit={submit} className="grid gap-4">
      <fieldset disabled={busy} className="grid min-w-0 gap-4">
        <Field label="Provider"><Select value={provider} options={providerOptions} placeholder="Select a provider" disabled={busy} required
          onValueChange={value => { setProvider(value); setServiceName(value); setHeaderMode("authorization_bearer"); setError(""); }} /></Field>
        {provider && <div key={provider} className="grid gap-4">
          <div className="editor-section-heading"><i className="ti ti-server-2" aria-hidden="true" />Upstream connection</div>
          <Field label="Name"><Input name="name" required /></Field>
          <Field label={foundry ? "Project endpoint" : "Endpoint"} help={foundry ? "Copy the project endpoint from Foundry: https://ACCOUNT.services.ai.azure.com/api/projects/PROJECT. Use the project URL, not an agent or deployment URL." : (native || serviceEndpoint) ? "Enter the upstream origin. Gateway adds the route path." : "The upstream base URL reachable from the gateway."}>
            <Input name="base_url" required type="url" defaultValue={native?.endpoint} placeholder={foundry ? "https://account.services.ai.azure.com/api/projects/project" : serviceEndpoint || "https://upstream.example.com"} />
          </Field>
          <label className="flex items-center gap-2 text-xs text-muted-foreground"><input name="enabled" type="checkbox" defaultChecked />Enabled</label>
          {serviceEndpoint && <>
            <div className="editor-section-heading"><i className="ti ti-route" aria-hidden="true" />Service route</div>
            <Field label="Service name" help="Gateway registers this route in Services. A virtual key needs an explicit grant for this service, including any upstream management APIs.">
              <Input name="service_name" required maxLength={64} pattern="[a-z0-9](?:[a-z0-9\x2d]{0,62}[a-z0-9])?" value={serviceName} onChange={event => setServiceName(event.target.value)} />
            </Field>
            <code aria-live="polite">/services/{serviceName || provider}/*</code>
          </>}
          {foundry ? <FoundryIdentityFields /> : native ? <>
            <div className="editor-section-heading"><i className="ti ti-key" aria-hidden="true" />Authentication</div>
            <Field label="API key" help={native.authentication}><Input name="credential" type="password" autoComplete="new-password" required /></Field>
          </> : <>
            <div className="editor-section-heading"><i className="ti ti-key" aria-hidden="true" />Credential routing</div>
            <Field label="Default credential (optional)" help="Write-only upstream credential. Leave blank if this provider does not require a shared credential."><Input name="credential" type="password" autoComplete="new-password" /></Field>
            <Field label="Credential mode"><NativeSelect value={headerMode} onChange={event => setHeaderMode(event.target.value)}><option value="authorization_bearer">Authorization bearer</option><option value="custom_header">Custom header</option></NativeSelect></Field>
            {headerMode === "custom_header" && <>
              <Field label="Custom header"><Input name="credential_header_name" required placeholder="x-api-key" /></Field>
              <Field label="Header value" help="Choose Bearer credential if the upstream expects the value to start with Bearer."><NativeSelect name="credential_header_value_format"><option value="raw">Raw credential</option><option value="bearer">Bearer credential</option></NativeSelect></Field>
            </>}
          </>}
        </div>}
        {provider === "litellm" && onOpenLiteLlmSettings && <section aria-label="Existing LiteLLM routing" className="grid gap-2 text-sm text-muted-foreground">
          <h3 className="editor-section-heading"><i className="ti ti-route" aria-hidden="true" />Existing LiteLLM routing</h3>
          <p>Review legacy passthrough and credential mappings, plus the sensitive-path rules that apply to this connection.</p>
          <div><Button onClick={() => { onClose(); onOpenLiteLlmSettings(); }}>Open LiteLLM routing</Button></div>
        </section>}
      </fieldset>
      {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
      <div className="editor-form-actions">
        {provider && <Button type="submit" variant="default" disabled={busy}>{busy ? "Saving…" : "Save provider"}</Button>}
        <Button disabled={busy} onClick={onClose}>Cancel</Button>
      </div>
    </form>
  </Dialog>;
}

export function mountProviderCreate(props: Omit<Props, "onClose">) {
  const host = document.createElement("div"); host.dataset.reactUi = ""; document.body.append(host);
  const root = createRoot(host);
  const close = () => { root.unmount(); host.remove(); };
  root.render(<ProviderCreate {...props} onClose={close} />);
  return close;
}
