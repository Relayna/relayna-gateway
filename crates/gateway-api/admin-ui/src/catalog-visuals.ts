// Inventory summaries describe saved configuration, never live availability.
export function catalogCredentialState(row) {
  if (row.provider === "azure-foundry" && ["workload_identity", "managed_identity"].includes(row.foundry?.method)) {
    return { label: "Azure identity", tone: "neutral", configured: true };
  }
  if (row.credential_configured === true) return { label: "configured", tone: "good", configured: true };
  if (row.credential_configured === false) {
    return row.service_name
      ? { label: "none", tone: "neutral", configured: false }
      : { label: "missing", tone: "bad", configured: false };
  }
  return { label: "unknown", tone: "neutral", configured: null };
}

// Match the registered-service transport contract, including Accessa's exact
// run path. Disabled registrations can still have WebSocket configured.
export function catalogServiceTransport(service) {
  if (!Array.isArray(service.allowed_methods)) return "unknown";
  if (service.foundry || !service.allowed_methods.includes("GET")) return "http";
  const accessa = service.access?.accessa;
  if (accessa) {
    return accessaRunPath(service) ? "accessa-websocket" : "http";
  }
  return service.access?.websocket || service.access?.relayna_bridge?.websocket ? "websocket" : "http";
}

export function accessaRunPath(service) {
  const binding = service.access?.accessa;
  if (!binding?.app || binding.http_only || !service.allowed_methods?.includes("GET")) return null;
  const channel = `/app/${binding.app}/channel/${binding.channel}`;
  const pattern = service.route_pattern;
  if (pattern === `${channel}/agent/*`) return `${channel}/agent/{agent}/v1/run`;
  if (pattern.startsWith(`${channel}/`) && pattern.endsWith("/v1/*")) {
    return `${pattern.slice(0, -1)}run`;
  }
  return null;
}

export function projectCatalogInsights(projects, services) {
  const unknownLinks = projects.some(project => !Array.isArray(project.service_names));
  const links = new Set(projects.flatMap(project => Array.isArray(project.service_names) ? project.service_names : []));
  const registered = new Map(services.map(service => [service.name, service]));
  const linkedServices = [...links].map(name => registered.get(name));
  const unknownEnablement = linkedServices.some(service => !service || typeof service.enabled !== "boolean");
  const unresolved = linkedServices.filter(service => !service).length;
  return {
    items: [
      { label: "Distinct linked services", value: unknownLinks ? null : links.size, icon: "apps", detail: unknownLinks ? "Some project service selections are unavailable" : "Saved project service selections" },
      { label: "Enabled linked services", value: unknownLinks || unknownEnablement ? null : linkedServices.filter(service => service.enabled).length, icon: "circle-check", detail: unknownLinks || unknownEnablement ? "Some links or registrations are unavailable" : "Configuration state; no live probe" },
      { label: "Links outside inventory", value: unknownLinks ? null : unresolved, icon: "link", tone: unresolved ? "warn" : "neutral", detail: "Distinct names absent from the loaded service list" },
    ],
    distribution: projects.length ? [
      { label: "With service links", value: projects.filter(project => Array.isArray(project.service_names) && project.service_names.length > 0).length, tone: "good" },
      { label: "Without service links", value: projects.filter(project => Array.isArray(project.service_names) && project.service_names.length === 0).length, tone: "neutral" },
      { label: "Links unknown", value: projects.filter(project => !Array.isArray(project.service_names)).length, tone: "neutral" },
    ] : [],
    caption: "Projects in the current scope. Service links govern project-owned keys; they do not measure traffic.",
  };
}

export function serviceCatalogInsights(services, projects) {
  const linkedNames = new Set(projects.flatMap(project => Array.isArray(project.service_names) ? project.service_names : []));
  const transport = services.map(catalogServiceTransport);
  const unknownProjects = projects.some(project => !Array.isArray(project.service_names));
  const reviewStates = ["incomplete", "stale", "failed"];
  return {
    items: [
      { label: "Enabled registrations", value: services.some(service => typeof service.enabled !== "boolean") ? null : `${services.filter(service => service.enabled).length} / ${services.length}`, icon: "circle-check", detail: "Saved enablement; availability is shown in Health" },
      { label: "Linked from projects", value: unknownProjects ? null : services.filter(service => linkedNames.has(service.name)).length, icon: "folders", detail: unknownProjects ? "Some project service selections are unavailable" : "Services selected by at least one project" },
      { label: "WebSocket configured", value: transport.includes("unknown") ? null : transport.filter(protocol => protocol === "websocket" || protocol === "accessa-websocket").length, icon: "plug-connected", detail: "Includes Accessa run sockets; SSE uses HTTP" },
    ],
    distribution: services.length ? [
      { label: "Local", value: services.filter(service => service.sync_status === "local").length, tone: "neutral" },
      { label: "Synced", value: services.filter(service => service.sync_status === "synced").length, tone: "good" },
      { label: "Review sync", value: services.filter(service => reviewStates.includes(service.sync_status)).length, tone: "warn", detail: "Incomplete, stale or failed" },
      { label: "Sync unknown", value: services.filter(service => !["local", "synced", ...reviewStates].includes(service.sync_status)).length, tone: "neutral" },
    ] : [],
    caption: "Saved registration sync state, independent of upstream health and enabled state.",
  };
}

export function groupProviderRoutes({ openai_routes, anthropic_routes, upstreams, owners = {} }, identities) {
  const withOwner = row => {
    const owner = owners[row.route];
    return owner && (owner.enabled || !owner.fallback_when_disabled)
      ? { ...row, takeover: true, mode: "managed_by_gateway", inherits_wildcard: false } : row;
  };
  const canonicalPaths = new Set([...openai_routes, ...anthropic_routes].map(row => row.route));
  const aliases = identities.filter(row => !canonicalPaths.has(row.route));
  const providerAliases = new Set(["/providers/openai/*", "/litellm/*"]);
  const groups = ["openai-compatible", "anthropic", "litellm", "internal-service"].map(provider => ({
    provider,
    openai: openai_routes.filter(row => upstreams[row.route] === provider).map(withOwner),
    anthropic: anthropic_routes.filter(row => upstreams[row.route] === provider).map(withOwner),
    aliases: aliases.filter(row => upstreams[row.route] === provider),
  })).filter(group => group.openai.length || group.anthropic.length || group.aliases.length);
  return { groups, additionalIdentities: aliases.filter(row => !providerAliases.has(row.route)) };
}

export function routeCatalogInsights(groups, services, identities) {
  const canonical = groups.flatMap(group => [...group.openai, ...group.anthropic].map(row =>
    group.provider === "litellm" ? row : { ...row, mode: "managed_by_gateway", inherits_wildcard: false },
  ));
  const transport = services.map(catalogServiceTransport);
  return {
    items: [
      { label: "Registered service routes", value: services.length, icon: "apps", detail: "Matched before canonical provider APIs" },
      { label: "Endpoint identity settings", value: identities.length, icon: "shield-lock", detail: "Canonical and additional route identity records" },
      { label: "WebSocket configured", value: transport.includes("unknown") ? null : transport.filter(protocol => protocol === "websocket" || protocol === "accessa-websocket").length + identities.filter(identity => identity.access?.websocket).length, icon: "plug-connected", detail: "Saved opt-ins; methods, forwarding mode and identity still apply" },
    ],
    distribution: canonical.length ? [
      { label: "Enabled · Gateway managed", value: canonical.filter(route => route.enabled === true && route.mode === "managed_by_gateway").length, tone: "good" },
      { label: "Enabled · direct LiteLLM", value: canonical.filter(route => route.enabled === true && route.mode === "direct_litellm_passthrough").length, tone: "warn" },
      { label: "Disabled", value: canonical.filter(route => route.enabled === false && !route.inherits_wildcard).length, tone: "bad" },
      { label: "Uses wildcard settings", value: canonical.filter(route => route.inherits_wildcard === true).length, tone: "neutral" },
      { label: "Configuration unknown", value: canonical.filter(route => typeof route.enabled !== "boolean" || (route.enabled === true && !["managed_by_gateway", "direct_litellm_passthrough"].includes(route.mode))).length, tone: "neutral" },
    ] : [],
    caption: "Forwarding modes for routes with a configured upstream.",
    steps: [
      { label: "Control plane", icon: "lock" },
      { label: "Registered services", icon: "apps", value: services.length },
      ...(canonical.length ? [{ label: "Canonical APIs", icon: "route", value: canonical.length }] : []),
      ...(groups.some(group => group.provider === "litellm") ? [{ label: "LiteLLM wildcard if allowed", icon: "arrows-split" }] : []),
    ],
  };
}
