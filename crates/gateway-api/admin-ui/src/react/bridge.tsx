import { useState } from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { Button, CheckboxField, Field, Input, NativeSelect } from "../components/ui";

const limits = [
  ["idle_timeout_ms", "Idle timeout (ms)", 100, 600000, 60000],
  ["max_connections", "Connections per instance", 1, 10000, 100],
  ["max_connections_per_key", "Connections per key", 1, 10000, 10],
  ["max_frame_bytes", "Maximum message bytes", 125, 16777216, 1048576],
  ["max_session_duration_seconds", "Session duration (seconds)", 1, 86400, 3600],
] as const;
type Bridge = { websocket?: Partial<Record<typeof limits[number][0], number>>; mcp_tasks?: boolean };
type Preview = {
  backend: "rabbitmq_redis" | "spooltail";
  mode: "standard" | "interactive";
  history: boolean;
  cancellation: boolean;
  mcp_eligible: boolean;
};
type Settings = { relayna_tasks?: boolean; relayna_bridge?: Bridge; relayna_conversation?: boolean };
type Check = (path: string) => Promise<Preview>;

export function taskAccess(form: FormData): Settings {
  const mode = form.get("task_mode");
  if (mode === "generic") return form.has("saved_tasks") ? { relayna_tasks: false } : {};
  if (form.has("accessa_enabled") || form.has("websocket_enabled"))
    throw new Error("Turn off Accessa and general WebSocket transport for Relayna tasks.");
  if (mode === "tasks") return { relayna_tasks: true };
  if (form.get("endpoint_entra_mode") !== "required" || !String(form.get("endpoint_scopes") || "").split(",").some(value => value.trim()))
    throw new Error("Select Require Entra and enter a delegated scope for Relayna Bridge.");
  const methods = form.getAll("allowed_methods");
  if (!methods.includes("GET") || !methods.includes("POST"))
    throw new Error("Select GET and POST for discovery, task reads and submissions.");
  const bridge: Bridge = { mcp_tasks: form.has("bridge_mcp") };
  if (form.has("bridge_ws"))
    bridge.websocket = Object.fromEntries(limits.map(([name]) => [name, Number(form.get("bridge_" + name))]));
  return { relayna_tasks: true, relayna_bridge: bridge };
}

function Discovery({ check }: { check: () => Promise<Preview> }) {
  const [result, setResult] = useState<Preview | "loading" | "error" | null>(null);
  async function discover() {
    setResult("loading");
    try { setResult(await check()); }
    catch { setResult("error"); }
  }
  return <div className="grid gap-2">
    <div><Button onClick={discover} disabled={result === "loading"}>Check saved capabilities</Button></div>
    <div role="status" className="text-xs text-muted-foreground">
      {result === "loading" && "Reading the saved service…"}
      {result === "error" && "Check service update permission, saved credentials and the portable profile, then retry."}
      {result && typeof result === "object" && <>
        <strong>{result.backend === "spooltail" ? "Spooltail" : "RabbitMQ + Redis"} · {result.mode}</strong>
        <p>History {result.history ? "advertised" : "unconfirmed"} · Cancellation {result.cancellation ? "advertised" : "unconfirmed"}</p>
        <p>{result.mcp_eligible ? "Profile eligible for MCP Tasks." : "Profile does not qualify for MCP Tasks."}</p>
      </>}
    </div>
    <p className="help">Discovery uses the saved configuration. SDK 1.19 does not advertise WebSocket or MCP mounts. Verify both on the upstream before enabling them.</p>
  </div>;
}

export function BridgeEditor({ saved, check }: { saved: Settings; check: () => Promise<Preview> }) {
  const initial = saved.relayna_bridge;
  const [mode, setMode] = useState(initial ? "bridge" : saved.relayna_tasks ? "tasks" : "generic");
  const [socket, setSocket] = useState(Boolean(initial?.websocket));
  if (saved.relayna_conversation) return <p className="help">Conversation service. Use a separate origin and registration for Relayna Bridge.</p>;
  return <div data-react-ui="" className="grid gap-3">
    {saved.relayna_tasks && <input type="hidden" name="saved_tasks" value="true" />}
    <Field label="Task routing">
      <NativeSelect name="task_mode" value={mode} onChange={event => setMode(event.target.value)}>
        <option value="generic">General service</option>
        <option value="tasks">Portable tasks</option>
        <option value="bridge">Relayna Bridge</option>
      </NativeSelect>
    </Field>
    {initial && mode !== "bridge" && <p className="notice warn">Disable the saved service and drain active connections before removing Bridge ownership checks.</p>}
    {mode === "bridge" && <p className="help">HTTP and SSE use caller-owned tasks. Select GET and POST, Require Entra and a delegated scope. Use an isolated SDK origin and a separate service credential.</p>}
    {saved.relayna_tasks ? <Discovery check={check} /> : mode !== "generic" && <p className="help">Save and enable this task service to check its capabilities.</p>}
    <fieldset hidden={mode !== "bridge"} disabled={mode !== "bridge"} className="border-0 p-0">
      <div className="grid gap-3">
        <CheckboxField label="WebSocket task updates" name="bridge_ws" checked={socket} onChange={event => setSocket(event.target.checked)}
          help="Only GET /ws/{task_id} is exposed. Both WebSocket and SSE require streaming permission." />
        <fieldset disabled={!socket} hidden={!socket} className="border-0 p-0">
          <div className="grid gap-3 sm:grid-cols-2">
            {limits.map(([name, label, min, max, fallback]) => <Field key={name} label={label}>
              <Input name={"bridge_" + name} type="number" min={min} max={max} required defaultValue={initial?.websocket?.[name] ?? fallback} />
            </Field>)}
          </div>
        </fieldset>
        <CheckboxField label="Agent-facing MCP Tasks" name="bridge_mcp" defaultChecked={initial?.mcp_tasks}
          help="Requires a stateless task_server at /mcp with per-caller ownership. An MCPBridge worker calling another tool does not provide this endpoint." />
      </div>
    </fieldset>
  </div>;
}

export function mountBridgeEditor(host: HTMLElement, check: Check) {
  const form = host.closest("form")!;
  const saved = JSON.parse(host.dataset.bridge!) as Settings;
  const preview = () => check("/admin-ui/admin/services/" + encodeURIComponent(form.dataset.serviceName!) + "/bridge/preview");
  const root = createRoot(host);
  const render = (settings: Settings) => flushSync(() => root.render(<BridgeEditor saved={settings} check={preview} />));
  render(saved);
  const preset = form.querySelector<HTMLSelectElement>('[name="service_type"]');
  function reset() {
    if (preset!.value !== "custom") {
      flushSync(() => root.render(null));
      render({});
    }
  }
  preset?.addEventListener("change", reset);
  const observer = new MutationObserver(() => {
    if (!host.isConnected) {
      observer.disconnect();
      preset?.removeEventListener("change", reset);
      root.unmount();
    }
  });
  observer.observe(document.body, { childList: true, subtree: true });
}
