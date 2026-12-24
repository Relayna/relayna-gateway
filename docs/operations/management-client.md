# Connect a provisioning application

Use a **managed identity (MI)** to discover services, provision projects
and issue scoped virtual keys from a backend application. Gateway v1.13.0
adds the service management API on the private control listener. Your
application never needs a Gateway operator token or an upstream credential.

[Download the OpenAPI 3.1 contract](../assets/api/management-v1.yaml) ·
[Download the Python client](../assets/examples/gateway_management.py) ·
[Administrator setup](service-management.md#set-up-the-workload)

For a read-only connection test, ask the administrator to assign
`gateway.services.read` and create a grant for one service. Request
`api://<gateway-application-id>/.default` and send the access token to
[`GET /management/v1/services`](#make-the-first-request). Confirm that
the approved service appears. If the application only issues keys for a
known project, [start with key management](#provision-a-project-and-key)
and omit the discovery role.

## Choose the permissions

Gateway checks an **Entra application role** for each operation. A separate
**Gateway management grant** determines which services, projects and keys
the identity can manage. Assign only the capabilities the client uses.

| What the application does | Required Entra app role | Required Gateway grant |
| --- | --- | --- |
| Discover enabled services, routes, methods and synced operations | `gateway.services.read` | Either grant type, even with key management off |
| List or create projects and replace their service links | `gateway.projects.manage` | Project provisioning grant with an approved service set and project ceiling |
| List, issue, rotate, pause, enable or revoke keys for one fixed service | `gateway.keys.manage` | Single-service grant for that service and its billing project, with key limits |
| Manage keys inside a delegated project, including direct service assignments | `gateway.keys.manage` | Project grant managing that project, with key limits |

A client that does all four needs all three roles and both grant types.
For project provisioning alone, a project grant can cover discovery, project
management and key issuance. If the caller already knows a delegated project
UUID and only issues keys there, `gateway.keys.manage` is sufficient with that
grant. It does not grant permission to list projects or discover services.

- `gateway.monitor.read` plus a monitoring binding is for
  [read-only owner monitoring](entra-portal-and-owner-monitoring.md). Neither
  that role nor a claim named `gateway.monitor` grants management access.
- `gateway.invoke` is the default role for Entra-protected **proxy** calls.
  [Invoking a service](#invoke-a-service) also requires a virtual key.
- None of these management roles gives access to the administrator console,
  request bodies, provider credentials, grant editing or service registration.

## Exchange configuration with the operator

Ask for the control origin, Gateway application ID, tenant, assigned roles,
grant type, approved service names, existing project UUIDs and applicable
ceilings. Agree on the proxy origin separately. The following settings are
for the [example client](../assets/examples/gateway_management.py).

| Client setting | Example or source |
| --- | --- |
| `GATEWAY_CONTROL_ORIGIN` | `https://gateway-control.example.invalid` with private DNS, routing and a trusted TLS certificate. The sample adds `/management/v1`. |
| `GATEWAY_APP_ID` | Application (client) ID GUID of the **Gateway API**. Matches the server's `ENTRA_APPLICATION_ID`. |
| `MI_CLIENT_ID` | Client ID of the **calling user-assigned managed identity**. Leave unset for the host's system-assigned identity. |

Give the operator the calling identity's tenant ID, client ID and **principal
ID** (the service principal object ID). The last two are different GUIDs.
An Azure resource ID such as `/subscriptions/…` cannot substitute for either.
If an identity is recreated, have the administrator check the new identifiers
and plan the replacement of any credentials issued through the previous grant.

### Token request and accepted claims

On an Azure host with a managed identity, request **one scope** with
the Azure Identity SDK, `api://<GATEWAY_APP_ID>/.default`. This requests
the application permissions assigned for Gateway. Do not append the individual
role names to the scope. For an Azure interface that asks for a **resource**
instead, supply `api://<GATEWAY_APP_ID>` without `/.default`.

The shared registration uses v2 access tokens. Send the access token in
`Authorization: Bearer <access-token>` on each call. Use HTTPS and keep the
token out of query strings, logs, browser storage and diagnostic captures.
Client libraries should treat access tokens as opaque. These checks help an
operator diagnose the issuer configuration using safe claim metadata.

| Claim | Gateway check |
| --- | --- |
| `aud` | Gateway application ID GUID for the configured v2 registration |
| `iss`, `tid` | Exact configured issuer and tenant. The tenant must match the grant. |
| `azp` or `appid` | Caller client ID. Gateway reads `appid` first, falls back to `azp`, and rejects conflicting values. |
| `oid` | Required caller service principal object ID matching the grant |
| `roles` | Contains the exact, case-sensitive role for the operation |
| `scp` | No delegated scopes. A user token bearing any scope is rejected even if it also carries a role. |
| `ver`, `exp`, `nbf`, `iat` | Gateway checks token version and expiry, plus validity and issuance times when present. It verifies the signature using the configured issuer's keys. |

For AKS with workload federation, use a configured
[WorkloadIdentityCredential](https://learn.microsoft.com/en-us/python/api/azure-identity/azure.identity.workloadidentitycredential)
instead of the host identity selector. A confidential backend outside Azure
can use [app-only client credentials](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-client-creds-grant-flow)
with an approved certificate or federated credential. Assign the roles and
grant to that application's service principal in the configured tenant.
The same [`.default` scope](https://learn.microsoft.com/en-us/entra/identity-platform/scopes-oidc#the-default-scope)
and [access-token claims](https://learn.microsoft.com/en-us/entra/identity-platform/access-token-claims-reference)
apply. A browser sign-in, ID token, virtual key or portal cookie cannot
substitute for the workload access token.

## Make the first request

Download `gateway_management.py` and run it on the identity-enabled host.
Use a Python virtual environment. Replace the example values before running.

```sh
python -m pip install azure-identity
export GATEWAY_CONTROL_ORIGIN='https://gateway-control.example.invalid'
export GATEWAY_APP_ID='<gateway-application-guid>'
export MI_CLIENT_ID='<user-assigned-identity-client-guid>'
python gateway_management.py
```

For a system-assigned identity, omit the last export and run `unset MI_CLIENT_ID`
if the variable is already present. The script uses
[ManagedIdentityCredential](https://learn.microsoft.com/en-us/python/api/azure-identity/azure.identity.managedidentitycredential)
and prints only the number of visible services. It requires `gateway.services.read`.
It makes no changes. Reuse the credential across calls so the SDK can cache
and refresh tokens.

All paths below are relative to **`/management/v1`**. Use the exact paths
without trailing slashes. Send `Content-Type: application/json` on JSON
writes and `Accept: application/json`. Supply a non-sensitive `X-Request-ID`
for correlation or let Gateway generate one. This ID does not deduplicate
requests. Lists are JSON arrays with no pagination envelope.

```http
GET /management/v1/services HTTP/1.1
Host: gateway-control.example.invalid
Authorization: Bearer <access-token>
Accept: application/json
X-Request-ID: integration-check-01
```

An example `200 OK` response for one visible service follows.

```json
[
  {
    "name": "orders",
    "route_pattern": "/services/orders/*",
    "allowed_methods": ["POST"]
  }
]
```

`GET /services/{name}` returns the same object. `GET /services/{name}/endpoints`
returns synced operations filtered to allowed methods. An empty list here
can mean the operator has not synced OpenAPI. A registration is still
subject to proxy policy and upstream readiness.

Pass the registered `name` in URLs and service assignments. Names contain
1–64 lowercase ASCII letters, digits or hyphens, starting and ending with
a letter or digit. A `route_pattern` describes the proxy path. It cannot
replace the service name in a grant or assignment.

```json
[
  {
    "method": "POST",
    "path_template": "/submit",
    "operation_id": "submitOrder",
    "summary": "Submit an order",
    "relayna_default": false
  }
]
```

## Provision a project and key

Use this sequence for a **project grant**. The example assumes the grant
allows `orders` and `ocr`, has room for a project and key, and permits a
one-hour lifetime, 30 requests per minute and USD 40 per month per key.
Use a distinct project name for each customer. For an existing project,
use the delegated UUID and skip creation.

| Step | Method and path | JSON body | Success |
| --- | --- | --- | --- |
| Find current projects | `GET /projects` | None | 200 array of managed projects |
| Create with initial links | `POST /projects` | `{"name":"customer-123","service_names":["orders"]}` | 201 project |
| Replace the project's in-scope links | `PUT /projects/{project_id}/services` | `{"service_names":["orders","ocr"]}` | 200 updated project |
| List keys from this grant | `GET /projects/{project_id}/keys` | None | 200 array of key metadata |
| Issue an inheriting key | `POST /projects/{project_id}/keys` | `{"name":"worker","expires_in_seconds":3600}` | 201 key and secret |
| Restrict that key directly | `PUT /projects/{project_id}/keys/{id}/services` | `{"service_names":["orders"]}` | 200 key metadata |
| Resume inheritance | `DELETE /projects/{project_id}/keys/{id}/services` | None | 200 key metadata |

A project response contains `id`, `name`, `service_names`, `created_at` and
`updated_at`. Save the UUID. The name must be nonempty and at most 120 UTF-8
bytes after trimming. The service list on create defaults to empty. The
project limit includes existing delegated projects. Project updates preserve
links outside the grant and omit them from the response.

**Using an existing project?** Check its `service_names` in `GET /projects`.
Registering a service under a project and granting access to it are separate
steps. If the list is empty, an inheriting managed key will be denied.
Assign approved services explicitly and verify the effective project policy
allows the route and the `internal-service` provider. A new project created
through this API gets a service policy. Delegating an existing project
preserves its policy and guardrails.

### Choose how a project key gets access

| Value on key creation | Behavior |
| --- | --- |
| Omit `service_names` or send `null` | Follow current project links within the grant, including later changes. |
| `"service_names":["orders"]` | Override inheritance. The direct list can include an approved service outside the project links. |
| `"service_names":[]` | Deny access to every service, even when the project has links. |

The two `PUT` endpoints **replace** the relevant list. They require the
`service_names` field. Use registered names only. A duplicate, disabled,
unknown or unapproved selection rejects the entire change. To re-enable
inheritance, use the key's `DELETE …/services` endpoint. Sending an empty
list keeps the override. Project-level policy, guardrails and the current
grant still apply. Removing a service or detaching a project can withdraw
access from an existing key without changing its secret.

### Save the secret once

Install `azure-keyvault-secrets` if using the following Python example.
Configure a trusted `VAULT_URL` and permit this identity to write only the
intended secrets through your [Key Vault access policy](https://learn.microsoft.com/en-us/azure/key-vault/secrets/quick-create-python).
Vault access is independent of the Gateway roles. This example **creates**
a project, issues a key and writes a secret. Run it once in an approved test
environment. Keep the downloaded client in the same directory.

```python
import os
from azure.identity import ManagedIdentityCredential
from azure.keyvault.secrets import SecretClient
from gateway_management import connect

with ManagedIdentityCredential(client_id=os.getenv("MI_CLIENT_ID") or None) as mi:
    api = connect(mi)
    project = api.request("POST", "/projects", {
        "name": "customer-123",
        "service_names": ["orders"],
    })
    project_id = project["id"]
    keys_path = f"/projects/{project_id}/keys"
    issued = api.request("POST", keys_path, {
        "name": "worker",
        "expires_in_seconds": 3600,
        "rpm_limit": 30,
        "monthly_budget_usd": 40,
    })
    key_id = issued["key"]["id"]
    with SecretClient(vault_url=os.environ["VAULT_URL"], credential=mi) as vault:
        vault.set_secret(f"gateway-{key_id}", issued.pop("raw_key"))
```

Persist `project_id`, `key_id`, the expiry and the vault reference in your
own provisioning record. Keep secret values out of traces, exception
reports, terminal output and client-side applications. On a storage failure,
use the known key ID to revoke the unused key or rotate it into a functioning
secret store. [Reconcile unknown outcomes](#recover-from-a-failed-request)
before issuing another key.

## Issue a key for one fixed service

Use a **single-service grant** when the administrator has already selected
the service and billing project. The client needs only `gateway.keys.manage`
for these calls. A project grant that lists `orders` does not authorize
`/services/orders/keys`. Use that project's key collection instead.

- `GET /services/orders/keys` lists the keys from that single-service grant.
- `POST /services/orders/keys` accepts the same issuance fields as a project
  key **except** `service_names`. The service and project are fixed.
  Do not supply a project ID, policy, custom route or upstream URL.

## Issuance fields and responses

| Field | Contract |
| --- | --- |
| `expires_in_seconds` | Required positive integer up to the grant's maximum TTL. Rotation preserves the original expiry. |
| `name` | Optional. Trimmed to a nonempty label or null, at most 120 characters with no control characters. Names are not unique identifiers. |
| `rpm_limit` | Optional positive integer up to the grant ceiling. |
| `monthly_budget_usd` | Optional positive finite number up to the per-key ceiling. |

Omitted or null RPM and budget use the grant ceilings. There is no shared
monthly budget across issued keys. Disabled but unexpired keys still occupy
the active-key quota. For a project grant that quota spans all its projects.

Create and rotate return a JSON object with `key` and **`raw_key`** and
`Cache-Control: no-store`. There is no later read of that secret. The
following example shows **only the metadata** returned by a list or update.
Times are RFC 3339. Single-service keys omit `inherit_project_services`.

```json
{
  "id": "244aa712-52b0-4972-8bde-391170c286a3",
  "project_id": "0e6ee3f6-b61c-45ec-971c-d9a2fe6496a4",
  "name": "worker",
  "key_prefix": "<display-prefix>",
  "service_names": ["orders"],
  "inherit_project_services": true,
  "disabled": false,
  "expires_at": "2027-01-02T11:30:00Z",
  "revoked_at": null
}
```

## Operate an issued key

Use the key **UUID** in the same collection where it was issued. Both
`/projects/{project_id}/keys` and `/services/{name}/keys` accept the suffixes
below. Each action uses `POST` with no body and requires `gateway.keys.manage`
plus enabled key management on the original grant.

| Suffix | 200 response and effect |
| --- | --- |
| `/{id}/disable` | Key metadata. Pause access without releasing capacity. |
| `/{id}/enable` | Key metadata. Clear the workload pause. An operator disable still blocks access. |
| `/{id}/rotate` | Key and a new one-time secret. The previous secret immediately stops working. The ID, pause state, expiry and usage counters stay unchanged. |
| `/{id}/revoke` | Key metadata with `revoked_at`. Permanent. Repeating the operation returns 409. |

Lists include expired, disabled and revoked keys. They exclude keys from
other grants and operator-issued keys. When a fixed service is disabled,
the client can still list, disable and revoke its keys. An expired or
operator-disabled key cannot be enabled, rotated or reassigned by a workload.
For a handover that requires overlap, issue a second key if capacity permits,
switch consumers and verify traffic before revoking the first.

## Invoke a service

Send traffic to the **proxy origin** (default listener 8080), separately
from provisioning. With the registration and endpoint above, send
`POST /services/orders/submit`. Use the actual `route_pattern`, allowed
method and service-specific request contract. Never send the management
bearer token as the virtual key or expose the upstream credential.

- With key-only authentication, send `Authorization: Bearer <virtual-key>`.
- With Entra plus key, send the caller's proxy access token in
  `Authorization: Bearer <invoke-access-token>` and the virtual key in
  `X-Relayna-Key` or the operator-configured header. The default Entra
  application role is `gateway.invoke`. Follow the configured
  [authentication profile](authentication-profiles.md) for that route.

Verify one allowed operation and one unassigned service using synthetic
inputs. Only the allowed request should reach the upstream. Check the
request ID in [Traffic](traffic-monitor.md). An enabled registration can
still return `409 incomplete_service` on the proxy if it lacks a required
upstream origin or credential. Have the operator complete the registration.

## Recover from a failed request

Gateway application errors use an envelope like this one.

```json
{
  "error": {
    "code": "insufficient_entra_authorization",
    "message": "Entra token lacks the required gateway authorization.",
    "request_id": "integration-check-01"
  }
}
```

Check HTTP status and content type before decoding. Input validation errors
can be plain text. A key outside the authorized collection can return an
empty 404. The sample raises `ManagementError` with `status`, `request_id`
and an optional `code`. A transport failure has no HTTP status.

| Result | Next step |
| --- | --- |
| 200 with `[]` | The list call is authorized. Check the grant's three identity IDs, enabled services, delegated projects or issuing collection. A service may also have no synced operations. |
| 400, 413, 415, 422 | Check path UUIDs, JSON syntax and size, content type, exact fields, names, TTL and per-key ceilings. Unknown fields are rejected. |
| 401 | Check the owner verifier, bearer header, signing keys, token lifetime, tenant, issuer, audience and required app identity claims. Acquire a fresh token if expired. |
| 403 | Check application role, absence of delegated scopes, exact grant, service approvals, current delegation and key management limits. Named service lookups outside scope return 403. |
| 404 | Check the key UUID and original collection. A visible project does not grant control of every key in it. |
| 409 | Reconcile an existing project name, project or key ceiling, revoked or expired key, or operator disable before retrying. |
| 429, 502, 503 or timeout | Honor `Retry-After` when present. Back off with jitter on reads and bound attempts. Verify the state of writes first. |

There is **no idempotency-key protocol**. Serialize writes for one customer.
After an uncertain project creation, list projects and confirm the intended
project and links before proceeding. After an uncertain key creation, compare
the inventory and your saved IDs. A name alone is insufficient. If you can
identify a new key but missed its secret, rotate it and replace the stored
secret. For an uncertain rotation, check the key prefix and coordinate a
fresh rotation if needed. Escalate ambiguous ownership to the operator.
Do not blindly create another key, rotate a live secret or revoke a key
based on its label alone.
