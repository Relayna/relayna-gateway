import { useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";
import { Button, Dialog, Field, Input, NativeSelect } from "../components/ui";

type Identity = { method: string; tenant_id: string | null; client_id: string | null };
type Binding = { mode: string; provider_id: string; api?: string; deployment?: string; model_alias?: string; agent_name?: string; agent_version?: string | null };
export type FoundryRecord = { id?: string; name: string; base_url?: string; enabled?: boolean; credential_configured?: boolean; foundry?: Identity | Binding };
type Props = {
  kind: "provider" | "service";
  record?: FoundryRecord;
  deploymentProvider?: string;
  providers: FoundryRecord[];
  projects: { id: string; name: string }[];
  onSave: (body: Record<string, unknown>) => Promise<void>;
  onClose: () => void;
  restoreFocus?: HTMLElement | null;
};

export function FoundryIdentityFields({ identity, credentialConfigured = false }: { identity?: Identity; credentialConfigured?: boolean }) {
  const [method, setMethod] = useState(identity?.method || "workload_identity");
  return <>
        <div className="editor-section-heading"><i className="ti ti-fingerprint" aria-hidden="true" />Azure identity</div>
        <Field label="Azure identity"><NativeSelect name="foundry_method" value={method} onChange={e => setMethod(e.target.value)}>
          <option value="workload_identity">Workload identity (AKS)</option><option value="managed_identity">Managed identity (Azure VM)</option><option value="client_secret">Client secret</option>
        </NativeSelect></Field>
        {method !== "managed_identity" && <Field label="Tenant ID"><Input name="tenant_id" required defaultValue={identity?.tenant_id || ""} /></Field>}
        <Field label={method === "managed_identity" ? "Client ID (optional)" : "Client ID"} help="For a user-assigned identity, enter its client ID. Leave blank for the VM's system-assigned identity."><Input name="client_id" required={method !== "managed_identity"} defaultValue={identity?.client_id || ""} /></Field>
        {method === "client_secret" && <Field label={credentialConfigured ? "Replace client secret (optional)" : "Client secret"}><Input name="credential" type="password" autoComplete="new-password" required={!credentialConfigured} /></Field>}
        {method === "workload_identity" && <p className="text-xs text-muted-foreground">Configure the pod’s federated identity and AZURE_FEDERATED_TOKEN_FILE before invoking this connection.</p>}
  </>;
}

export function FoundryEditor({ kind, deploymentProvider, record, providers, projects, onSave, onClose, restoreFocus }: Props) {
  const identity = record?.foundry as Identity | undefined;
  const binding = record?.foundry as Binding | undefined;
  const [mode, setMode] = useState(binding?.mode || (deploymentProvider ? "model_deployment" : "registered_agent"));
  const deployment = mode === "model_deployment";
  const [api, setApi] = useState(binding?.api || "responses");
  const decision = mode === "microsoft_decision";
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const provider = kind === "provider";
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const value = (name: string) => String(data.get(name) || "").trim();
    let body: Record<string, unknown>;
    if (provider) {
      body = {
        name: value("name"), base_url: value("base_url"),
        foundry: { method: value("foundry_method"), tenant_id: value("tenant_id") || null, client_id: value("client_id") || null },
        ...(record ? {} : { provider: "azure-foundry", enabled: true }),
      };
      const secret = String(data.get("credential") || "");
      if (value("foundry_method") !== "client_secret") body.credential = null;
      else if (secret) body.credential = secret;
    } else {
      body = {
        foundry: { mode, provider_id: value("provider_id"), ...(deployment ? { api, model_alias: value("model_alias"), deployment: value("deployment") } : mode === "registered_agent" ? { agent_name: value("agent_name"), agent_version: value("agent_version") || null } : {}) },
        ...(record ? {} : {
          name: value("name"), project_id: value("project_id") || null,
          route_pattern: `/services/${value("name")}/*`, allowed_methods: ["POST"],
          timeout_ms: 120000,
          ...(decision ? {} : { max_body_bytes: 1048576 }),
          access: { skip_entra: value("caller_auth") === "key_only" },
        }),
      };
    }
    setBusy(true); setError("");
    try { await onSave(body); setBusy(false); onClose(); }
    catch (error) { setError(String(error instanceof Error ? error.message : error)); setBusy(false); }
  };
  return <Dialog layout="drawer" title={provider ? "Azure Foundry connection" : "Foundry service"} onClose={() => { if (!busy) onClose(); }} restoreFocus={restoreFocus}
    description={provider ? "Azure credentials are used only by the gateway. Caller authentication is configured on each service." : "Choose an existing connection and the Foundry API this service can call."}>
    <form onSubmit={submit} className="grid gap-4">
      {(provider || !record) && <Field label="Name"><Input name="name" required defaultValue={record?.name || ""} pattern={provider ? undefined : "[a-z0-9][a-z0-9-]{0,62}[a-z0-9]|[a-z0-9]"} placeholder={provider ? "Production Foundry" : "research-agent"} /></Field>}
      {provider ? <>
        <Field label="Project endpoint" help="Copy the project endpoint from Foundry. Use https://ACCOUNT.services.ai.azure.com/api/projects/PROJECT. Do not paste an agent or model deployment URL."><Input name="base_url" required type="url" defaultValue={record?.base_url || ""} placeholder="https://account.services.ai.azure.com/api/projects/project" /></Field>
        <FoundryIdentityFields identity={identity} credentialConfigured={record?.credential_configured} />
      </> : <>
        <Field label="Foundry connection"><NativeSelect name="provider_id" required defaultValue={binding?.provider_id || deploymentProvider || ""}><option value="">Choose a connection…</option>{providers.map(p => <option key={p.id} value={p.id}>{p.name}{p.enabled ? "" : " (disabled)"}</option>)}</NativeSelect></Field>
        {!providers.length && <p role="status" className="text-xs text-muted-foreground">Add an Azure Foundry connection in Providers first.</p>}
        <Field label="Integration mode"><NativeSelect value={mode} onChange={e => setMode(e.target.value)}><option value="registered_agent">Registered agent</option><option value="endpoint_passthrough">Foundry endpoint passthrough</option><option value="model_deployment">Model deployment</option><option value="microsoft_decision">Microsoft Decision 1.1</option></NativeSelect></Field>
        {deployment ? <>
          <Field label="Deployment API"><NativeSelect value={api} onChange={e => setApi(e.target.value)}>
            <option value="responses">OpenAI Responses</option>
            <option value="messages">Anthropic Messages</option>
            <option value="chat_completions">Chat completions</option>
            <option value="embeddings">Embeddings</option>
          </NativeSelect></Field>
          <Field label="Azure deployment name"><Input name="deployment" required pattern="[A-Za-z0-9_.\-]{1,128}" defaultValue={binding?.deployment} /></Field>
          <Field label="Client model alias" help="Use this name in model policies and client requests."><Input name="model_alias" required pattern="[A-Za-z0-9_.\-]{1,128}" defaultValue={binding?.model_alias} /></Field>
          <p className="text-xs text-muted-foreground">Register each API separately. To serve its canonical path, assign the deployment in Routes after saving.</p>
        </> : mode === "registered_agent" ? <>
          <Field label="Agent name" help="The existing Foundry agent's API name, not its display label or classic assistant ID. Use 1–128 letters, digits, hyphens or underscores. Callers cannot override this agent."><Input name="agent_name" pattern="[A-Za-z0-9_-]{1,128}" title="Use 1–128 letters, digits, hyphens or underscores." required defaultValue={binding?.agent_name || ""} /></Field>
          <Field label="Agent version (optional)" help="Pin a version for predictable deployments. Blank uses Foundry's default version selection."><Input name="agent_version" pattern="[A-Za-z0-9_-]{1,128}" title="Use 1–128 letters, digits, hyphens or underscores, or leave blank." defaultValue={binding?.agent_version || ""} /></Field>
        </> : decision ? <p className="text-xs text-muted-foreground">
          Send the deployment name in <code>model</code> with <code>state</code> and <code>questions</code>. For images, include base64 data in <code>assets</code> and reference each image as <code>image:filename</code>. The body limit includes encoded images.{!record && " New Decision services default to 10 MiB."}
        </p> : <p className="text-xs text-muted-foreground">Clients supply the model or agent reference. Only stateless POST responses is exposed; Azure management and conversation APIs remain closed.</p>}
        {!record && <>
          <Field label="Project (optional)"><NativeSelect name="project_id"><option value="">No project</option>{projects.map(p => <option key={p.id} value={p.id}>{p.name}</option>)}</NativeSelect></Field>
          <Field label="Caller authentication"><NativeSelect name="caller_auth"><option value="inherit">Use gateway settings</option><option value="key_only">Relayna key only</option></NativeSelect></Field>
          <p className="text-xs text-muted-foreground">Invoke /services/NAME/{decision ? "systemone" : deployment ? api.replace("_", "/") : "responses"} with a permitted Relayna key. After creating the service, use Edit to configure authentication profiles, limits and pricing.</p>
        </>}
      </>}
      {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
      <div className="editor-form-actions"><Button type="submit" variant="default" disabled={busy || (!provider && !providers.length)}>{busy ? "Saving…" : "Save"}</Button><Button disabled={busy} onClick={onClose}>Cancel</Button></div>
    </form>
  </Dialog>;
}

export function mountFoundryEditor(props: Omit<Props, "onClose">) {
  const host = document.createElement("div"); host.dataset.reactUi = ""; document.body.append(host);
  const root = createRoot(host);
  const close = () => { root.unmount(); host.remove(); };
  root.render(<FoundryEditor {...props} onClose={close} />);
  return close;
}
