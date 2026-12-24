import { html, badge, emptyState } from "./design-system";

type Principal = { tenant_id: string; client_id: string; object_id: string };
type Limits = {
  max_active_keys: number;
  max_ttl_seconds: number;
  max_rpm: number;
  max_monthly_budget_usd: number;
};
type Project = {
  id: string;
  name: string;
  created_at: string;
  service_names: string[];
  created_by_grant?: IssuingGrant | null;
  managed_by_grant?: { id: string; client_id: string } | null;
};
type Service = { name: string; enabled: boolean };
type Scope = { service_name: string; project_id: string }
  | { service_names: string[]; project_ids: string[]; max_projects: number };
type Grant = Scope & { id: string; principal: Principal; limits: Limits | null };

function projectName(projects: Project[], id: string) {
  return projects.find(project => project.id === id)?.name ?? id;
}

export function grantRemovalMessage(grant: Grant, projects: Project[]) {
  const scope = "service_name" in grant
    ? `the ${grant.service_name} service in ${projectName(projects, grant.project_id)}`
    : `project provisioning and ${grant.project_ids.length} delegated project${grant.project_ids.length === 1 ? "" : "s"}`;
  return `Revoke access to ${scope} for client ${grant.principal.client_id}? Every virtual key issued under this grant will be permanently revoked. Projects and their service links will remain.`;
}

export function projectsByCreator(projects: Project[]) {
  const groups = new Map<string, Project[]>();
  for (const project of projects) {
    // An omitted field means the server did not supply attribution. Null is a known absence.
    if (project.created_by_grant === undefined) return null;
    const id = project.created_by_grant?.id;
    if (!id) continue;
    const group = groups.get(id) ?? [];
    group.push(project);
    groups.set(id, group);
  }
  return groups;
}

export function grantInventory(grants: Grant[], projects: Project[], created: Map<string, Project[]> | null, table, money, openGrantId = "") {
  const rows = grants.map(grant => {
    const { principal, limits } = grant;
    const single = "service_name" in grant;
    const names = single ? [grant.service_name] : grant.service_names;
    const projectIds = single ? [grant.project_id] : grant.project_ids;
    const count = created?.get(grant.id)?.length ?? 0;
    const projectButton = created
      ? `<button type="button" data-created-projects="${html(grant.id)}"
          aria-label="Created projects (${count}) for grant ${html(grant.id)}">Created projects (${count})</button>`
      : '<div class="subtle">Creation data unavailable</div>';
    return [
      `<code>${html(principal.client_id)}</code>
        <details${grant.id === openGrantId ? " open" : ""}><summary>Identity details</summary>
          Tenant <code>${html(principal.tenant_id)}</code><br>
          Object <code>${html(principal.object_id)}</code><br>
          Grant <code>${html(grant.id)}</code>
        </details>`,
      `${badge(single ? "Single service" : "Project grant", "neutral")}
        <div>${names.map(html).join(", ") || "No services remaining"}</div>`,
      `${single ? "" : `${projectButton}<div class="subtle">${projectIds.length} of ${grant.max_projects} delegated</div>`}
        ${projectIds.map(id => html(projectName(projects, id))).join(", ")}`,
      `<button type="button" data-grant-keys="${html(grant.id)}"
        aria-label="View keys for ${single ? html(grant.service_name) : "project"} grant for ${html(principal.client_id)}">View keys</button>
        ${limits ? `<div class="subtle">${limits.max_active_keys} active max</div>
        <div class="subtle">${limits.max_ttl_seconds} s TTL · ${limits.max_rpm} RPM<br>
        ${money(limits.max_monthly_budget_usd)}/month per key</div>` : '<div class="subtle">Key management off</div>'}`,
      `<div class="actions">
        <button type="button" data-edit-grant="${html(grant.id)}"
          aria-label="Edit ${single ? html(grant.service_name) : "project"} grant for ${html(principal.client_id)}">Edit</button>
        <button type="button" class="danger" data-revoke-grant="${html(grant.id)}"
        aria-label="Revoke ${single ? html(grant.service_name) : "project"} grant for ${html(principal.client_id)}">Revoke</button></div>`,
    ];
  });
  return `<div class="panel-heading"><div><h3>Workload grants</h3>
    <p>Each workload also needs the corresponding Entra app roles. Edit a grant to keep its issued keys. Revoking a grant permanently revokes its keys.</p></div>
    <span class="badge">${rows.length}</span></div>
    ${rows.length ? table(["Client ID", "Scope & services", "Projects", "Virtual keys", "Actions"], rows)
      : emptyState("No management grants yet. Create a grant to delegate access to a workload.")}`;
}

function grantDrawerHeading(grant: Grant, count: string) {
  const heading = "service_name" in grant ? grant.service_name : "Project grant";
  return `<div class="panel-heading"><div><h3>${html(heading)}</h3>
      <div class="subtle">Client ID <code>${html(grant.principal.client_id)}</code></div>
      <div class="subtle">Grant ID <code>${html(grant.id)}</code></div>
    </div><span class="badge" role="status">${html(count)}</span></div>`;
}

export function grantProjectInventory(grant: Grant, projects: Project[], grants: Grant[], table, time) {
  const heading = grantDrawerHeading(grant, `${projects.length} created`);
  if (!projects.length) return heading + emptyState("No existing projects have this grant recorded as their creator.");

  // Delegation can change while the page is open, including through the grant editor.
  const delegation = new Map<string, string>();
  for (const current of grants) {
    if ("project_ids" in current) {
      for (const id of current.project_ids) delegation.set(id, current.id);
    }
  }
  const rows = projects.map(project => {
    const current = delegation.get(project.id);
    const status = current === grant.id ? badge("This grant", "good")
      : current ? `${badge("Another grant")}<div class="subtle"><code>${html(current)}</code></div>`
      : badge("Not delegated");
    return [
      `<strong>${html(project.name)}</strong><div class="subtle"><code>${html(project.id)}</code></div>`,
      status,
      project.service_names.map(html).join(", ") || "No linked services",
      html(time(project.created_at)),
    ];
  });
  return heading + table(["Project", "Current delegation", "Linked services", "Created"], rows);
}

type IssuingGrant = {
  id: string | null;
  client_id: string | null;
  service_name?: string | null;
  deleted?: boolean;
};

export function projectGrantDetails(project: Project) {
  const { managed_by_grant: manager, created_by_grant: creator } = project;
  // Missing fields are withheld or unavailable. Only null confirms an empty role.
  const absent = (label: string) => `<span class="grant-absent">${label}</span>`;
  return [
    manager ? grantTrigger(manager, "manager", "Managing grant")
      : absent(manager === null ? "Not delegated" : "Unavailable"),
    creator && creator.id === manager?.id ? absent("Same grant")
      : creator ? grantTrigger(creator, "creator", "Creator grant")
      : absent(creator === null ? "None recorded" : "Unavailable"),
  ];
}

export function issuingGrantDetails(grant?: IssuingGrant | null) {
  if (!grant) return '<div class="subtle">No grant</div>';
  return grantTrigger(grant, "issuer", grant.service_name ? "Service grant" : "Project grant");
}

function grantTrigger(grant: IssuingGrant, role: string, label: string) {
  const kind = grant.deleted ? "Deleted grant" : label;
  const prefix = role === "issuer" ? html(kind) + " " : "";
  return `<button type="button" class="grant-trigger" data-inspect-grant="${role}" aria-haspopup="dialog"
    aria-label="Inspect ${html(kind)} ${html(grant.id)}">
    ${prefix}${grant.id ? `…${html(grant.id.slice(-8))}` : ""}
    <i class="ti ti-chevron-right" aria-hidden="true"></i>
  </button>${grant.deleted && role !== "issuer" ? '<div class="subtle">Deleted</div>' : ""}
  <span hidden>${html(grant.id)} ${html(grant.client_id)} ${html(grant.service_name)}</span>`;
}

export function grantInspection(grant: IssuingGrant, role: string, resource: string) {
  const identifier = (label: string, value: string | null) => `<dt>${label}</dt><dd>${value
    ? `<code>${html(value)}</code><button type="button" class="icon-button" data-copy-id="${html(value)}" aria-label="Copy ${label}" title="Copy ${label}"><i class="ti ti-copy" aria-hidden="true"></i></button>`
    : "Unavailable"}</dd>`;
  return `<div class="grant-inspection">
    <h4>${html(resource)}</h4>
    <p>${html(role)} ${grant.deleted ? badge("Deleted", "neutral") : ""}</p>
    <dl>
      ${grant.service_name ? `<dt>Service</dt><dd>${html(grant.service_name)}</dd>` : ""}
      ${identifier("Grant ID", grant.id)}
      ${identifier("Client ID", grant.client_id)}
    </dl>
    ${!grant.deleted && grant.id ? `<button class="primary" type="button" data-view-grant="${html(grant.id)}">View grant <i class="ti ti-arrow-right" aria-hidden="true"></i></button>` : ""}
    <div role="status" class="subtle"></div>
  </div>`;
}

type GrantKey = {
  id: string;
  name: string | null;
  key_prefix: string;
  project_id: string;
  project_name: string;
  project_detached: boolean;
  service_names: string[];
  inherit_project_services?: boolean;
  disabled: boolean;
  created_at: string;
  expires_at: string;
  revoked_at: string | null;
  last_used_at: string | null;
};

export function grantKeyInventory(grant: Grant, keys: GrantKey[], table, keyStatus, time) {
  const rows = keys.map(key => {
    const mode = key.inherit_project_services === undefined ? "Single service"
      : key.inherit_project_services ? "Inherited" : "Direct";
    const services = key.project_detached ? badge("Project detached", "warn")
      : key.service_names.length ? key.service_names.map(html).join(", ") : badge("No services", "warn");
    return [
      `<strong>${html(key.name || "Unnamed key")}</strong>
        <div><code>${html(key.key_prefix)}</code></div>
        <details><summary>Key details</summary>
          Key ID <code>${html(key.id)}</code><br>
          Project ID <code>${html(key.project_id)}</code><br>
          Last used ${key.last_used_at ? html(time(key.last_used_at)) : "Never"}
          ${key.revoked_at ? `<br>Revoked ${html(time(key.revoked_at))}` : ""}
        </details>`,
      keyStatus(key),
      `<strong>${html(key.project_name)}</strong><div>${services}</div><div class="subtle">${mode}</div>`,
      `<div>${html(time(key.created_at))}</div><div class="subtle">Expires ${html(time(key.expires_at))}</div>`,
    ];
  });
  return `${grantDrawerHeading(grant, `${keys.length} issued`)}
    ${keys.length
      ? table(["Virtual key", "Status", "Project & services", "Created / expiry"], rows)
      : emptyState("No virtual keys have been issued by this grant.")}`;
}

function choices(name: string, items: { value: string; label: string }[]) {
  return `<div class="grant-choices">${items.map(({ value, label }) =>
    `<label class="check"><input type="checkbox" name="${name}" value="${html(value)}"><span>${html(label)}</span></label>`
  ).join("")}</div>`;
}

export function grantForm(services: Service[], projects: Project[], option, grant?: Grant) {
  const prefix = grant ? `edit-${html(grant.id)}` : "grant";
  const single = grant && "service_name" in grant;
  const uuid = 'required pattern="[a-fA-F0-9]{8}(-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}" title="Enter a UUID including hyphens"';
  const integer = 'type="number" min="1" max="2147483647" required';
  const serviceLabel = (s: Service) => s.enabled ? s.name : `${s.name} (disabled)`;
  return `<section class="panel">
    ${grant ? `<p><strong>${single ? html(grant.service_name) + " · " + html(projectName(projects, grant.project_id)) : "Project provisioning"}</strong></p>
      <p>Client ID <code>${html(grant.principal.client_id)}</code></p>
      <p class="field-hint">Existing keys keep their secrets, expiry and issued limits. Changes to key limits apply to future issuance.</p>
      ${single ? "" : '<p class="field-hint">Changes to approved services and projects take effect on existing keys. Removing access can block requests. Restoring access can reactivate existing assignments.</p>'}`
    : `<h3 hidden>Create grant</h3>
      <p>Use the managed identity’s Entra IDs. Assign <code>gateway.services.read</code> for discovery.</p>`}
    <form id="${grant ? prefix : "management-grant-form"}" class="form-grid management-grant-form">
      ${grant ? `<input type="hidden" name="scope" value="${single ? "service" : "projects"}">` : `
      <label>Tenant ID<input name="tenant_id" ${uuid}></label>
      <label>Client ID<input name="client_id" ${uuid}></label>
      <label class="wide-field">Service principal object ID<input name="object_id" ${uuid}></label>
      <label class="wide-field">Grant scope<select name="scope">
        <option value="service">Single service in one project</option>
        <option value="projects">Project provisioning</option>
      </select></label>
      ${services.length ? "" : '<p class="wide-field">Register a service before creating a grant.</p>'}
      <fieldset class="wide-field form-grid" data-grant-service>
        <legend class="sr-only">Single service</legend>
        <label>Service<select name="service_name" required><option value="">Select service</option>
          ${services.map(s => option(s.name, "", serviceLabel(s))).join("")}</select></label>
        <label>Project<select name="project_id" required><option value="">Select project</option>
          ${projects.map(p => option(p.id, "", p.name)).join("")}</select></label>
      </fieldset>`}
      ${single ? "" : `<fieldset class="wide-field form-grid" data-grant-projects hidden disabled>
        <legend class="sr-only">Project provisioning</legend>
        <p class="wide-field field-hint">With <code>gateway.projects.manage</code> this workload can create projects and change inherited access for existing keys.</p>
        <fieldset class="wide-field"><legend>Approved services · select at least one</legend>
          ${choices("service_names", services.map(s => ({ value: s.name, label: serviceLabel(s) })))}
        </fieldset>
        <fieldset class="wide-field"><legend>Delegate existing projects · optional</legend>
          ${projects.length ? choices("project_ids", projects.map(p => ({ value: p.id, label: p.name }))) : "No existing projects."}
        </fieldset>
        <label class="wide-field">Maximum projects<input name="max_projects" ${integer} aria-describedby="${prefix}-project-count"></label>
        <span id="${prefix}-project-count" class="field-hint wide-field">Includes existing and new projects. Projects already delegated to another grant are unavailable.</span>
      </fieldset>`}
      <label class="wide-field check"><input type="checkbox" name="issue" aria-describedby="${prefix}-issue-note">Allow virtual key management</label>
      <span class="field-hint wide-field" id="${prefix}-issue-note">Requires <code>gateway.keys.manage</code>. Leave off to prevent key issuance and lifecycle changes.</span>
      <fieldset class="wide-field form-grid" data-grant-limits hidden disabled>
        <legend>Key limits</legend>
        <label>Maximum active keys<input name="max_active_keys" ${integer} aria-describedby="${prefix}-key-count"></label>
        <label>Maximum lifetime (seconds)<input name="max_ttl_seconds" ${integer}></label>
        <label>Requests per minute per key<input name="max_rpm" ${integer}></label>
        <label>Monthly budget per key (USD)<input name="max_monthly_budget_usd" type="number" step="any" min="0" required></label>
        <span class="field-hint wide-field" id="${prefix}-key-count">All limits must be positive. The key count covers the entire grant, including disabled keys until expiry or revocation.</span>
      </fieldset>
      <div class="wide-field" role="alert" tabindex="-1" data-grant-error hidden></div>
      <div class="form-actions wide-field"><button type="submit" class="primary" ${services.length || grant ? "" : "disabled"}>${grant ? "Save changes" : "Create grant"}</button></div>
    </form>
  </section>`;
}

export function syncGrantForm(form: HTMLFormElement) {
  const project = form.elements.namedItem("scope") as HTMLSelectElement;
  const issue = form.elements.namedItem("issue") as HTMLInputElement;
  const toggle = (selector: string, visible: boolean) => {
    const group = form.querySelector<HTMLFieldSetElement>(selector)!;
    if (group) group.hidden = group.disabled = !visible;
  };
  toggle("[data-grant-service]", project.value === "service");
  toggle("[data-grant-projects]", project.value === "projects");
  toggle("[data-grant-limits]", issue.checked);
}

export function populateGrant(form: HTMLFormElement, grant: Grant) {
  const field = (name: string) => form.elements.namedItem(name) as HTMLInputElement;
  if ("project_ids" in grant) {
    field("max_projects").value = String(grant.max_projects);
    for (const name of ["project_ids", "service_names"] as const) {
      const selected = new Set(grant[name]);
      form.querySelectorAll<HTMLInputElement>(`[name="${name}"]`).forEach(input => {
        input.checked = selected.delete(input.value);
      });
      if (selected.size) throw new Error("Grant resources changed. Refresh before editing.");
    }
  }
  field("issue").checked = Boolean(grant.limits);
  for (const [name, value] of Object.entries(grant.limits ?? {})) field(name).value = String(value);
  syncGrantForm(form);
}

export function grantRequest(form: HTMLFormElement, grant?: Grant) {
  const data = new FormData(form);
  const number = (field: string) => Number(data.get(field));
  const principal = { tenant_id: data.get("tenant_id"), client_id: data.get("client_id"), object_id: data.get("object_id") };
  const limits = data.has("issue") ? {
    max_active_keys: number("max_active_keys"),
    max_ttl_seconds: number("max_ttl_seconds"),
    max_rpm: number("max_rpm"),
    max_monthly_budget_usd: number("max_monthly_budget_usd"),
  } : undefined;
  if (limits && limits.max_monthly_budget_usd <= 0) throw new Error("Enter a monthly budget greater than zero.");
  // Compare with the snapshot that populated the drawer. A concurrent edit
  // or newly provisioned project must not be overwritten by a stale form.
  const { id: _id, ...expected } = grant ?? { id: "" };
  const patch = { expected, limits: limits ?? null };
  if (data.get("scope") === "service") {
    if (grant) return patch;
    return { principal, service_name: data.get("service_name"), project_id: data.get("project_id"), limits };
  }
  const service_names = data.getAll("service_names");
  const project_ids = data.getAll("project_ids");
  const max_projects = number("max_projects");
  if (!service_names.length) throw new Error("Select at least one approved service.");
  if (project_ids.length > max_projects) throw new Error("Maximum projects must include every selected project.");
  if (grant) return { ...patch, service_names, project_ids, max_projects };
  return { principal, service_names, project_ids, max_projects, limits };
}
