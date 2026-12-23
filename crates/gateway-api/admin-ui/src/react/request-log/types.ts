export type Api = (path: string, options?: RequestInit) => Promise<unknown>;
export const base = "/admin-ui/admin/request-logs";
export const dimensions = {
  project: "Project",
  key: "Virtual key",
  provider: "Provider",
  connection: "Connection",
  service: "Service",
  model: "Model",
  kind: "Type",
  outcome: "Outcome",
  http: "HTTP class",
  status: "HTTP status",
  latency: "Latency",
  content: "Content",
};
export type Dimension = keyof typeof dimensions;
export type Option = { value: string; label: string; count: number };
export type Filters = Partial<Record<Dimension, Option[]>>;
export type Params = {
  from: string;
  to: string;
  project_id?: string;
  search: string;
  filters: Partial<Record<Dimension, string[]>>;
  group_by: Dimension[];
  order: string;
  offset: number;
};
type Attempt = {
  attempt: number;
  provider: string | null;
  upstream_status: number | null;
  failure_code: string | null;
  dns_us: number | null;
  tcp_connect_us: number | null;
  tls_handshake_us: number | null;
  response_headers_ms: number | null;
  first_body_byte_ms: number | null;
  first_token_ms: number | null;
  total_ms: number | null;
};
export type Row = Record<Dimension, string> & {
  id: string;
  completed_at: string;
  request_id: string;
  project_label: string;
  key_label: string;
  connection_label: string;
  failed: boolean;
  streaming: boolean;
  method: string;
  endpoint: string | null;
  duration: number;
  protocol: string;
  request_reason: string | null;
  response_reason: string | null;
  request_state: string | null;
  response_state: string | null;
  attempts: number;
  failure_code: string | null;
  failure_source: string | null;
  failure_stage: string | null;
  upstream_status: number | null;
  routing_mode: string | null;
  timings: Attempt[];
  usage: {
    input_tokens: number | null;
    output_tokens: number | null;
    total_tokens: number | null;
    estimated_cost_usd: number | null;
    cost_source: string | null;
    trace_id: string | null;
    service_version: string | null;
  } | null;
  group_0: number;
  failures_0: number;
  group_1: number;
  failures_1: number;
};
export type Page = {
  rows: Row[];
  total: number;
  failures: number;
  page_size: number;
  can_read: boolean;
  can_reveal: boolean;
};
export type Side = "request" | "response";
export type Part = {
  side: Side;
  state: string;
  format: string;
  reason: string | null;
  source_bytes: number;
  summary: Record<string, number> | null;
  value: unknown;
  expires_at: string | null;
  can_reveal: boolean;
};

export function post<T>(api: Api, path: string, body: object, signal: AbortSignal) {
  return api(`${base}/${path}`, {
    signal, method: "POST", cache: "no-store", body: JSON.stringify(body),
  }) as Promise<T>;
}
export const names: Record<string, string> = {
  llm: "LLM", service: "Service", unknown: "Unknown", succeeded: "Succeeded", failed: "Failed",
  interrupted: "Stream interrupted", blocked: "Blocked", not_captured: "Not captured",
  redacted: "Redacted", partial: "Partial", expired: "Expired", disabled: "Disabled",
  restricted: "Restricted", unavailable: "Metadata only",
  fast: "Under 500 ms", normal: "500 ms to < 2 s", slow: "2 s or longer",
};

export function label(field: Dimension, text: string) {
  if (!text) return "Unspecified";
  return ["kind", "outcome", "content", "latency"].includes(field) ? names[text] : text;
}

export function millis(n: number | null | undefined) {
  if (n == null) return "—";
  return n >= 1000 ? `${(n / 1000).toFixed(2)} s` : `${n} ms`;
}

export function title(row: Row) {
  return row.service || row.model || row.endpoint || "Unknown route";
}
