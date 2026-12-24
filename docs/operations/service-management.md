# Service management API

**Integrating an application?** Start with the
[managed identity client guide](management-client.md), the
[OpenAPI 3.1 contract](../assets/api/management-v1.yaml) and the
[Python client](../assets/examples/gateway_management.py).

This page is for the Gateway and Entra administrators who authorize the
application. Gateway v1.13.0 adds `/management/v1` on the private control
listener (default port 8081). Expose that prefix over HTTPS only to approved
workloads. The application supplies an Entra access token. Keep operator
tokens, portal sessions and the administrator routes out of the client.

## Set up the workload

1. Upgrade **all** Gateway instances before issuing a key. Startup applies
   [migrations `20261221000100`, `20261221000200` and `20261222000100`](../database.md#service_management_grants-and-management_grant_services).
   Older proxies may inherit other services linked to the project and ignore
   workload disables.
2. Route `/management/v1` to the private control Service. Enable the
   [owner Entra verifier](entra-portal-and-owner-monitoring.md#workload-monitoring-configuration)
   with `OWNER_ENTRA_AUTH_ENABLED=true`. The API shares that verifier and
   audience. Existing monitoring bindings grant no management access.
3. [Assign the Entra roles](#assign-application-roles) to the calling service
   principal. Confirm the [claim contract](management-client.md#token-request-and-accepted-claims)
   with the application team.
4. For existing projects, ensure the effective policy
   permits the registered route (typically `/services/*`), provider
   `internal-service` and intended service. Fresh installations default to
   LiteLLM. See [service policy setup](../relayna-task-services.md).
   Issued keys start with streaming and tools disabled.
5. As a Gateway administrator, create a grant as described below. Check
   access with the workload token and confirm an unassigned service is denied
   before handing out credentials.

### Configure the private listener

These server settings use the shared Gateway API registration and v2
access tokens. Replace each placeholder. The issuer and discovery URL must
match the tenant that issues the tokens. Configure the same values on all
replicas. Preserve the Authorization and X-Request-ID headers at ingress.

```text
OWNER_ENTRA_AUTH_ENABLED=true
ENTRA_APPLICATION_ID=<gateway-application-client-guid>
OWNER_ENTRA_TENANT_ID=<tenant-guid>
OWNER_ENTRA_ISSUER=https://login.microsoftonline.com/<tenant-guid>/v2.0
OWNER_ENTRA_OIDC_DISCOVERY_URL=https://login.microsoftonline.com/<tenant-guid>/v2.0/.well-known/openid-configuration
OWNER_ENTRA_ACCEPTED_ALGORITHMS=RS256
```

Allow discovery and signing-key retrieval. With the verifier disabled the
workload API returns 401. `ENTRA_AUTH_ENABLED`, `ENTRA_REQUIRED_ROLE` and
`ENTRA_REQUIRED_SCOPE` configure the proxy separately. No proxy setting,
portal login or monitoring binding enables management access.

### Assign application roles

On the **Gateway** app registration, expose the identifier URI
`api://<gateway-application-client-guid>`. In the Microsoft Graph manifest
set [`api.requestedAccessTokenVersion`](https://learn.microsoft.com/en-us/graph/api/resources/apiapplication?view=graph-rest-1.0#properties)
to `2`. This setting on the API determines the access token format.
Under **App roles**, [define enabled roles](https://learn.microsoft.com/en-us/entra/identity-platform/howto-add-app-roles-in-apps)
with **Allowed member types → Applications**. Each value has a separate
role ID. Use the exact values below.

| Role value | Operations | What to configure in Gateway |
| --- | --- | --- |
| `gateway.services.read` | Service list, service details and synced endpoints | Approve services through either grant type. No key limits needed. |
| `gateway.projects.manage` | List and create projects, replace project links | Set the approved services, delegated projects and maximum project count. |
| `gateway.keys.manage` | All key inventory, creation, assignment and lifecycle calls | Enable virtual key management and supply all four limits on the intended grant. |

Use [direct managed identity assignments](https://learn.microsoft.com/en-us/entra/identity/managed-identities-azure-resources/assign-app-role-managed-identity-azure-cli).
Do not rely on group membership to populate the `roles` claim. Use a
separate provisioning identity when invocation or monitoring must remain
independent. No delegated API permission is required.

For a user-assigned identity, the Entra administrator can identify the
objects with Azure CLI in the intended tenant. For a system-assigned
identity, read `identity.principalId` from its Azure host resource and use
`az ad sp show --id <principal-id>` to find its `appId`.

```sh
az identity show --resource-group "$RESOURCE_GROUP" --name "$MI_NAME" \
  --query '{tenant:tenantId,client:clientId,principal:principalId}'
az ad sp show --id "$GATEWAY_APP_ID" \
  --query '{resourceId:id,roles:appRoles[?isEnabled].{value:value,appRoleId:id,allowed:allowedMemberTypes}}'
```

An authorized **Entra administrator** can use this
[Microsoft Graph assignment](https://learn.microsoft.com/en-us/graph/api/serviceprincipal-post-approleassignedto?view=graph-rest-1.0)
once per approved role. Select a missing role by its value and confirm it
allows applications. Use Graph authorization only for this administration
step. Never give directory role-assignment permissions to the provisioning
workload.

```http
POST https://graph.microsoft.com/v1.0/servicePrincipals/<gateway-resource-object-id>/appRoleAssignedTo
Content-Type: application/json

{
  "principalId": "<calling-managed-identity-principal-id>",
  "resourceId": "<gateway-resource-object-id>",
  "appRoleId": "<selected-gateway-app-role-id>"
}
```

The resource ID here is the **object ID of the Gateway enterprise
application**. The application requests `api://<GATEWAY_APP_ID>/.default`
using the Gateway **client ID**. In the Gateway grant, enter the **calling
identity's** tenant, client and principal IDs. The role ID belongs only in
the Entra assignment. Allow for managed identity token caching after changes.
Removing an app role cannot immediately invalidate cached tokens or keys.

## Configure grants

Use an administrator session with CSRF protection or an operator token with
`operators:manage`. Keep these credentials out of the provisioning app.
Choose a [project grant](#provision-projects-and-assign-routes) for project
administration or a single-service grant to pin every issued key to one service.

### Manage grants in the Admin UI

Open **Govern → People & identities → Management grants**. This gateway-wide
inventory is separate from the monitoring bindings under **Workload identities**.
Search by client, tenant, object or grant ID, service name or project name.
Expand **Identity details** to inspect the tenant, object and grant IDs.

On a project grant, choose **Created projects** to search by project name,
ID or linked service. The count includes existing projects that record this
grant as their creator, even after detachment or reassignment. Each row shows
the creation date and current delegation. The separate delegated count on
the grant shows how many projects it manages now, including any that an
administrator assigned later. Single-service grants cannot create projects.

The drawer uses the gateway-wide project inventory loaded with the page.
Refresh the page to pick up projects created by a workload since then.

Choose **View keys** on a grant to search its issued virtual keys across
projects. The list includes disabled, expired and revoked keys, even after
you turn off key management. Rotation updates the prefix on the same key.
Expand **Key details** for the key ID, project ID, last use and any revocation
time. **Project detached** means the key remains associated with the issuing
grant but cannot access services through that project.

The drawer reads `GET /admin-ui/admin/management-grants/{id}/keys` with an
admin session or an operator token with `operators:manage`. It returns key
metadata and prefixes only. Workload tokens cannot read this inventory.

To look up a key's issuer, open **Govern → Virtual keys** and select the
grant below the key prefix. **View grant** opens the matching grant. You
can search for the full grant and client IDs without opening the drawer.
**No grant** identifies keys created outside the management API.

The admin key list and detail responses include an optional `issuing_grant`
object with `id`, `client_id`, `service_name` (null for project grants) and
`deleted`. The issuer follows the key through rotation and project changes.
For a **Deleted grant**, Gateway looks up its IDs in the original key creation
audit event. If that event is no longer retained, the IDs are unavailable.

In **Discover → Projects**, compare **Managing grant** with **Creator grant**.
Select a short ID to see or copy the full grant and client IDs in **Grant
details**. Choose **View grant** to open the grant in Management grants.
Searching the project inventory matches the full IDs for either role.

- **Same grant** means the current manager created the project. Reassigning
  or detaching a project preserves the original creator.
- **Not delegated** means no project grant currently manages the project.
  A single-service grant can issue keys in a project without managing it.
- **Deleted** keeps the original IDs available for inspection without a link.
- **None recorded** covers projects created outside the management API and
  older projects whose creation audit event was unavailable during migration.

The admin project list and detail responses include `managed_by_grant` with
`id` and `client_id`, or null for an undelegated project. The separate
`created_by_grant` field also includes `deleted` and is null when no creator
was recorded. The list requires `usage:read` and shows these fields only with
`operators:manage` or an admin session. Owner and workload responses omit both.

1. Choose **Create grant**. Enter the tenant ID, client ID and service
   principal object ID of the provisioning application. All three are required.
2. Choose **Single service in one project** for one service and one billing
   project. Choose **Project provisioning** to select approved services, any
   existing projects to delegate and a maximum project count. An existing
   project can belong to only one project grant.
3. Keep **Allow virtual key management** off for discovery alone or project
   management without key issuance. Turn it on to set the active key ceiling,
   maximum lifetime in seconds, requests per minute and monthly USD budget.
   The corresponding Entra application roles must also be assigned separately.
4. Select **Create grant**. Check the new entry and test access using the
   workload identity.

Choose **Edit** to [update the existing grant](#edit-a-grant-without-revoking-keys).
Review the current scope and limits, then choose **Save changes**. Removing
a service or project requires confirmation. If another administrator changes
the grant or a workload provisions a project while the editor is open, refresh
the inventory and review the updated grant before retrying.

**Revoke** permanently revokes every key issued under that grant. Check the
client ID and scope before confirming. To replace a grant, plan for new keys
and a possible interruption. Record delegated project IDs before revoking so
you can select them again. Revocation leaves projects and service links in
place. The Audit log identifies workload changes by grant ID.

### Edit a grant without revoking keys

Send `PATCH /admin-ui/admin/management-grants/{id}` using the same administrator
credentials as creation. The response is the updated grant (200). Its ID,
issued keys, usage counters, expiry dates and pause states stay intact.
The gateway records the previous and updated settings in one
`management_grants:update` audit event.

For example, increase the active key ceiling and set limits for new keys.

```json
{
  "limits": {
    "max_active_keys": 25,
    "max_ttl_seconds": 86400,
    "max_rpm": 60,
    "max_monthly_budget_usd": 100
  }
}
```

- Omit a field to keep its current value. Supply the complete `limits` object
  to change issuance ceilings. Reducing the active key ceiling prevents new
  issuance until capacity is available. Existing keys keep their own limits.
- Send `{"limits":null}` to stop the workload managing or issuing keys.
  Existing keys continue to authenticate. Operators can still disable or revoke
  them. This setting leaves service discovery and project management unchanged.
- For a project grant, `max_projects`, `service_names` and `project_ids` are
  also editable. Each supplied list replaces the entire previous list.
  Keep at least one approved service. The project limit must cover every
  delegated project, including projects the workload created.
- Removing a service blocks it for all keys issued by that project grant.
  Removing a project blocks its grant-issued keys and releases the project.
  Stored assignments remain. Restoring the same scope can restore access for
  keys that are still valid. Detached keys count against the active key limit
  until expiry or revocation. Other grants cannot take over those keys.
- The principal, grant type and single-service target (service and project)
  are fixed. Create a separate grant to authorize a different identity or
  target. Only revoke the old grant when its keys can be retired.

For concurrent updates, include `expected` with the complete original grant
from the list response excluding `id`. Keep the original array order. The UI
uses this check. A stale snapshot or a project already delegated elsewhere
returns 409. A missing grant returns 404. Failed changes roll back together.

### Single-service grant

Send `POST /admin-ui/admin/management-grants` with a JSON body like this one,
replacing the placeholders with UUIDs from your environment.

```json
{
  "principal": {
    "tenant_id": "<tenant-uuid>",
    "client_id": "<managed-identity-client-uuid>",
    "object_id": "<service-principal-object-uuid>"
  },
  "service_name": "orders",
  "project_id": "<project-uuid>",
  "limits": {
    "max_ttl_seconds": 86400,
    "max_rpm": 60,
    "max_monthly_budget_usd": 100,
    "max_active_keys": 10
  }
}
```

Omit `limits` for discovery only. All four limits must be positive when
present. TTL, RPM and budget ceilings apply per key. The active-key count
includes disabled keys until expiry or revocation. **There is no aggregate
monthly spending cap across issued keys.** Revoking and reissuing creates a
new usage identity. Grant issuance rights only to trusted applications.

Creation returns 201 with the grant and its `id`. There is one grant per
principal and service. `GET /admin-ui/admin/management-grants` lists them.
`DELETE /admin-ui/admin/management-grants/{id}` returns 204 and **permanently
revokes every key issued under that grant**. Deleting the service does the
same. To change limits, [edit the grant](#edit-a-grant-without-revoking-keys).
Removing an Entra role alone does not revoke issued
keys or invalidate unexpired access tokens.

## Provision projects and assign routes

Use a **project grant** when one application needs to create projects, manage
their registered services or issue keys in a specific project. A single-service
grant never confers these permissions. Send the following alternative body to
`POST /admin-ui/admin/management-grants` using administrator credentials.

```json
{
  "principal": {
    "tenant_id": "<tenant-uuid>",
    "client_id": "<managed-identity-client-uuid>",
    "object_id": "<service-principal-object-uuid>"
  },
  "service_names": ["orders", "ocr"],
  "project_ids": [],
  "max_projects": 10,
  "limits": {
    "max_ttl_seconds": 86400,
    "max_rpm": 60,
    "max_monthly_budget_usd": 100,
    "max_active_keys": 20
  }
}
```

- Use registered service names. Gateway derives their route patterns. Raw paths,
  upstream URLs and caller-defined policies are not accepted.
- `project_ids` optionally delegates existing projects. Each project can belong
  to one project grant. Each principal can have one project grant alongside
  its single-service grants. The positive `max_projects` counts existing and
  newly created projects together.
- Grant `gateway.projects.manage` for project creation, listing and project
  service assignments. Grant `gateway.keys.manage` for issuing and managing
  project keys. A workload performing both tasks needs both roles. Add
  `gateway.services.read` to discover the approved services.
- Omit `limits` to withhold all key operations. The active key limit applies
  across the grant's projects. Project management rights still let the
  workload change access for keys inheriting the project's links. Review
  existing project keys before delegation. If all project links are removed,
  ordinary operator-issued keys fall back to their configured policy. Only
  project-grant keys automatically deny access on an empty service selection.

### Project workflow

The following calls use the workload bearer token. All paths are relative to
`/management/v1`. JSON requests use `Content-Type: application/json`.

1. Send `POST /projects` with `{"name":"customer-123"}`. Optionally include
   `"service_names":["orders"]` to assign services in the same transaction.
   The 201 response contains the project `id`, name, service names and
   timestamps. `GET /projects` lists the projects managed by this identity.
   Gateway creates an internal-service policy layer for each new project.
   Existing delegated projects keep their configured policy and guardrails.
2. Send `PUT /projects/{project_id}/services` with
   `{"service_names":["orders","ocr"]}`. This replaces the project's links
   within the grant. Links outside the grant remain untouched and are omitted
   from management responses. Unknown, disabled, duplicate or unapproved
   selections reject the entire update.
3. Send `POST /projects/{project_id}/keys` with
   `{"name":"worker","expires_in_seconds":3600}`. Store the one-time
   `raw_key` securely and keep `key.id` for lifecycle calls. The new key
   follows changes to the project's service links within the grant. Supply
   `"service_names":["ocr"]` at creation to use a direct assignment instead.
4. Send `PUT /projects/{project_id}/keys/{id}/services` with
   `{"service_names":["orders"]}` to replace a key's direct service list.
   A direct assignment overrides inheritance and can select any enabled
   service approved in the grant. Project policy, limits and guardrails
   continue to apply. An explicit empty array denies service access.
5. Send `DELETE /projects/{project_id}/keys/{id}/services` to remove the
   override and resume inheritance. A project key with no inherited or
   assigned services cannot invoke any service.

`GET /projects/{project_id}/keys` returns only keys issued under this project
grant. Inspect `project_id`, `service_names` and `inherit_project_services`
to see the assignment. Use `POST /projects/{project_id}/keys/{id}/disable`,
`/enable`, `/rotate` or `/revoke` on the same key path. The project routes
cannot edit operator-issued or single-service keys. Changes are audited with
the managing principal, project and affected resource.

Deleting the project grant revokes its issued keys and releases the managed
projects. Projects, usage, policy and project service links remain. Deleting
a service removes that service from the grant and linked keys. Registering
a new service under the old name does not restore the grant.

## Single-service workflow

All paths in this table are relative to `/management/v1`.

| Method and path | Role | Result |
| --- | --- | --- |
| `GET /services` | `gateway.services.read` | Enabled granted services, or an empty array |
| `GET /services/{name}` | `gateway.services.read` | Name, route pattern and allowed methods |
| `GET /services/{name}/endpoints` | `gateway.services.read` | Synced OpenAPI operations filtered by allowed method, empty when none are synced |
| `GET /services/{name}/keys` | `gateway.keys.manage` | Keys issued under this exact grant, including expired and revoked keys |
| `POST /services/{name}/keys` | `gateway.keys.manage` | Create a key and return its secret once (201) |
| `POST /services/{name}/keys/{id}/disable` | `gateway.keys.manage` | Pause access |
| `POST /services/{name}/keys/{id}/enable` | `gateway.keys.manage` | Clear a workload pause |
| `POST /services/{name}/keys/{id}/rotate` | `gateway.keys.manage` | Replace the secret immediately and return it once (200) |
| `POST /services/{name}/keys/{id}/revoke` | `gateway.keys.manage` | Permanently revoke access |

For example, send `POST /management/v1/services/orders/keys` with
`Content-Type: application/json` and the following body.

```json
{
  "name": "customer-123",
  "expires_in_seconds": 3600,
  "rpm_limit": 30,
  "monthly_budget_usd": 40
}
```

Only `expires_in_seconds` is required. Omitted RPM and budget default to the
grant ceilings. Other policy, project and service overrides are rejected.
Key metadata includes `id`, `name`, `key_prefix`, `disabled`, `expires_at` and
`revoked_at`. Use the UUID in lifecycle paths. These actions need no body.

Create and rotate return `key` metadata alongside `raw_key` with
`Cache-Control: no-store`. Transfer the secret directly to a secret manager.
Disable response logging. If the response is lost, check inventory and rotate
instead of blindly retrying creation. Rotation preserves expiry, pause state,
project, key ID and usage counters. Invoking the service uses the regular proxy
credentials and endpoint policy, including `gateway.invoke` when required.

An operator can disable, enable or revoke a managed key through the dedicated
admin actions. The operator and workload disable flags are independent. Admin
PATCH cannot reassign or edit managed credentials. Disabling the service hides
it from discovery and blocks creation, enable and rotation. Inventory, disable
and revoke remain available. Key mutations commit with an audit event named
`management.keys:<action>` containing the grant, principal, project, service
and target key ID.

Expect 401 for missing or invalid authentication, 403 for missing permission,
404 for keys outside the grant, 400 for invalid limits, 422 for malformed
request fields, and 409 for duplicate grants, exhausted key capacity or
conflicting lifecycle state.

## Rollback

Stop provisioning and delete the management grants before returning any
instance to an older release. Verify that previously issued credentials fail.
Preserve the upgraded database and audit history. v1.12.1 cannot start on
the new SQLx migration history. Follow the [database recovery and
reconciliation steps](../deployment.md#roll-back-1130).
