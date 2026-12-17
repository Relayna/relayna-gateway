type Provider = { id: string; name: string; provider: string; enabled?: boolean; service_name?: string };
type Service = {
  name: string;
  route_pattern: string;
  enabled: boolean;
  provider_config_id?: string;
  foundry?: { provider_id: string };
  missing_runtime_fields?: string[];
};
type RouteSetting = { route: string; route_id: string; enabled: boolean };
type RouteInventory = {
  upstreams: Record<string, string>;
  owners?: Record<string, { name: string; enabled: boolean; provider: string; service_name?: string; fallback_when_disabled: boolean }>;
  openai_routes: RouteSetting[];
  anthropic_routes: RouteSetting[];
};
type PolicyLayer = {
  kind: string;
  scope_id?: string | null;
  policy: {
    deny?: boolean;
    allowed_routes?: string[];
    allowed_providers?: string[];
    allowed_services?: string[];
  };
};

export type KeyProviderAccess = {
  id: string;
  label: string;
  path: string;
  policyRoute: string;
  provider: string;
  enabled: boolean;
  service?: string;
  kind?: string;
};

export function keyProviderAccessCatalog(
  providers: Provider[], services: Service[], inventory: RouteInventory | null,
) {
  const connections = new Map(providers.map(provider => [provider.id, provider]));
  const serviceOptions: KeyProviderAccess[] = services.map(service => {
    const connection = connections.get(service.provider_config_id ?? service.foundry?.provider_id ?? "");
    const canonicalServicePath = ["/summary", "/translation", "/ocr", "/embeddings"].includes(service.route_pattern);
    return {
      id: `service:${service.name}`,
      label: service.provider_config_id ? connection?.name || service.name : service.name,
      path: service.route_pattern,
      policyRoute: canonicalServicePath ? service.route_pattern : "/services/*",
      provider: "internal-service",
      enabled: service.enabled === true && !service.missing_runtime_fields?.length && connection?.enabled !== false,
      service: service.name,
      kind: connection?.provider ?? (service.foundry ? "azure-foundry" : undefined),
    };
  });
  const operationOptions: KeyProviderAccess[] = [];
  if (inventory) {
    const labels: Record<string, string> = {
      "chat-completions": "Chat completions",
      "responses": "Responses",
      "embeddings": "Embeddings",
      "audio-transcriptions": "Audio transcriptions",
      "rerank": "Rerank",
      "messages": "Messages",
      "messages-count-tokens": "Count message tokens",
      "message-batches": "Create and list message batches",
      "message-batch": "Get and delete a message batch",
      "message-batch-cancel": "Cancel a message batch",
      "message-batch-results": "Get message batch results",
      "models": "Models",
    };
    const routes = [...inventory.openai_routes, ...inventory.anthropic_routes];
    for (const route of routes) {
      const provider = inventory.upstreams[route.route];
      const owner = inventory.owners?.[route.route];
      if (owner && (owner.enabled || !owner.fallback_when_disabled)) {
        operationOptions.push({
          id: `operation:${route.route}`, label: `${labels[route.route_id] || route.route} · ${owner.name}`,
          path: route.route, policyRoute: route.route, provider, kind: owner.provider,
          service: owner.service_name || undefined, enabled: route.enabled && owner.enabled,
        });
        continue;
      }
      if (provider !== "openai-compatible" && provider !== "anthropic") continue;
      operationOptions.push({
        id: `operation:${route.route}`,
        label: labels[route.route_id] || route.route,
        path: route.route,
        policyRoute: route.route,
        provider,
        enabled: route.enabled === true,
      });
    }
  }
  const activeAdapters = new Set(Object.values(inventory?.upstreams ?? {}));
  for (const connection of providers) {
    if (connection.enabled && !connection.service_name) activeAdapters.add(connection.provider);
  }
  const policyOptions: { value: string; serviceKinds?: string[] }[] = ["openai-compatible", "anthropic", "litellm"]
    .filter(adapter => activeAdapters.has(adapter))
    .map(value => ({ value }));
  const serviceKinds = [...new Set(serviceOptions.filter(option => option.enabled)
    .map(option => option.kind ?? "internal-service"))];
  if (serviceKinds.length) policyOptions.push({ value: "internal-service", serviceKinds });
  return { serviceOptions, operationOptions, policyOptions };
}

export function keyProviderGrant(selection: KeyProviderAccess[], individual: boolean) {
  return {
    allowed_routes: [...new Set(selection.map(option => option.policyRoute))],
    allowed_providers: [...new Set(selection.map(option => option.provider))],
    service_names: individual ? [...new Set(selection.flatMap(option => option.service ? [option.service] : []))] : [],
  };
}

export function keyProviderPolicyBlocker(option: KeyProviderAccess, layers: PolicyLayer[], projectId: string) {
  if (!option.enabled) return "Unavailable";
  const applicable = layers.filter(layer => layer.kind === "global"
    || (layer.kind === "project" && projectId && layer.scope_id === projectId)
    || (layer.kind === "route" && layer.scope_id === option.policyRoute));
  // A policy layer for an exact model or team is request-specific.
  // The store applies its built-in defaults only when no layer matches.
  if (!applicable.length) return "Blocked by the default Gateway policy";
  const blockingLayer = applicable.find(({ policy }) => policy.deny
    || (policy.allowed_routes?.length && !policy.allowed_routes.includes(option.policyRoute))
    || (policy.allowed_providers?.length && !policy.allowed_providers.includes(option.provider))
    || (option.service && policy.allowed_services?.length && !policy.allowed_services.includes(option.service)));
  return blockingLayer ? `Blocked by ${blockingLayer.kind} policy` : "";
}
