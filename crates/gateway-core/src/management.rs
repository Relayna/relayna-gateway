//! Workload authorization and issuance policy for registered services.
use crate::{
    admin::normalize_key_name, AuditEventCreate, EntraIdentityContext, GatewayError, GatewayResult,
    KeyPolicy, Provider, Route, ServiceOpenApiEndpoint, VirtualKeyMaterial,
};
use async_trait::async_trait;
use gateway_time::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const READ_SERVICES: &str = "gateway.services.read";
pub const MANAGE_PROJECTS: &str = "gateway.projects.manage";
pub const MANAGE_KEYS: &str = "gateway.keys.manage";

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Principal {
    pub tenant_id: Uuid,
    pub client_id: Uuid,
    pub object_id: Uuid,
}

impl Principal {
    pub fn authorize(identity: &EntraIdentityContext, role: &str) -> GatewayResult<Self> {
        let denied = GatewayError::InsufficientEntraAuthorization;
        if !identity.scopes.is_empty() || !identity.roles.iter().any(|r| r == role) {
            return Err(denied);
        }
        let parse = |v: Option<&str>| {
            v.and_then(|s| s.parse().ok())
                .ok_or(GatewayError::InvalidEntraToken)
        };
        let client_id = parse(
            identity
                .app_id
                .as_deref()
                .or(identity.authorized_party.as_deref()),
        )?;
        if let Some(azp) = identity.authorized_party.as_deref() {
            if parse(Some(azp))? != client_id {
                return Err(GatewayError::InvalidEntraToken);
            }
        }
        Ok(Self {
            tenant_id: parse(Some(&identity.tenant_id))?,
            client_id,
            object_id: parse(identity.object_id.as_deref())?,
        })
    }
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum GrantRequest {
    Service {
        principal: Principal,
        service_name: String,
        project_id: Uuid,
        limits: Option<Limits>,
    },
    Projects {
        principal: Principal,
        service_names: Vec<String>,
        #[serde(default)]
        project_ids: Vec<Uuid>,
        max_projects: i32,
        limits: Option<Limits>,
    },
}

/// The principal and the single-service target are permanent. Credentials
/// issued under this grant must never transfer to a different workload.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantPatch {
    pub expected: Option<GrantRequest>,
    #[serde(default, deserialize_with = "limits_patch")]
    pub limits: Option<Option<Limits>>,
    pub max_projects: Option<i32>,
    pub service_names: Option<Vec<String>>,
    pub project_ids: Option<Vec<Uuid>>,
}

// Omitted leaves limits alone. Explicit null removes key management rights.
fn limits_patch<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<Limits>>, D::Error> {
    Option::<Limits>::deserialize(deserializer).map(Some)
}

impl GrantRequest {
    pub fn validate(&self) -> GatewayResult<()> {
        let limits = match self {
            Self::Service { limits, .. } => limits,
            Self::Projects {
                service_names,
                project_ids,
                max_projects,
                limits,
                ..
            } => {
                if *max_projects <= 0
                    || project_ids.len() > *max_projects as usize
                    || service_names.is_empty()
                {
                    return Err(GatewayError::InvalidManagementRequest);
                }
                limits
            }
        };
        if let Some(limits) = limits {
            limits.validate()?;
        }
        Ok(())
    }

    pub fn apply_patch(&mut self, patch: GrantPatch) -> GatewayResult<()> {
        if patch
            .expected
            .as_ref()
            .is_some_and(|expected| expected != self)
        {
            return Err(GatewayError::ManagementConflict);
        }
        let changes_projects = patch.max_projects.is_some()
            || patch.service_names.is_some()
            || patch.project_ids.is_some();
        if !changes_projects && patch.limits.is_none() {
            return Err(GatewayError::InvalidManagementRequest);
        }
        let limits = match self {
            Self::Service { limits, .. } => {
                if changes_projects {
                    return Err(GatewayError::InvalidManagementRequest);
                }
                limits
            }
            Self::Projects {
                service_names,
                project_ids,
                max_projects,
                limits,
                ..
            } => {
                if let Some(names) = patch.service_names {
                    *service_names = names;
                }
                if let Some(ids) = patch.project_ids {
                    *project_ids = ids;
                }
                if let Some(max) = patch.max_projects {
                    *max_projects = max;
                }
                limits
            }
        };
        if let Some(value) = patch.limits {
            *limits = value;
        }
        self.validate()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewProject {
    pub name: String,
    #[serde(default)]
    pub service_names: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceAssignment {
    pub service_names: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectIssueRequest {
    pub name: Option<String>,
    pub expires_in_seconds: i32,
    pub rpm_limit: Option<i32>,
    pub monthly_budget_usd: Option<f64>,
    pub service_names: Option<Vec<String>>,
}

impl ProjectIssueRequest {
    pub fn into_change(self) -> Change {
        Change::Create(
            IssueRequest {
                name: self.name,
                expires_in_seconds: self.expires_in_seconds,
                rpm_limit: self.rpm_limit,
                monthly_budget_usd: self.monthly_budget_usd,
            },
            self.service_names,
        )
    }
}

pub enum KeyScope {
    Service(String),
    Project(Uuid),
}

#[derive(Serialize, Deserialize)]
pub struct Grant {
    pub id: Uuid,
    #[serde(flatten)]
    pub request: GrantRequest,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub max_ttl_seconds: i32,
    pub max_rpm: i32,
    pub max_monthly_budget_usd: f64,
    pub max_active_keys: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueRequest {
    pub name: Option<String>,
    pub expires_in_seconds: i32,
    pub rpm_limit: Option<i32>,
    pub monthly_budget_usd: Option<f64>,
}

pub struct Issuance {
    pub name: Option<String>,
    pub ttl_seconds: i32,
    pub policy: KeyPolicy,
}

impl Limits {
    pub fn validate(&self) -> GatewayResult<()> {
        if self.max_ttl_seconds <= 0
            || self.max_rpm <= 0
            || self.max_active_keys <= 0
            || !self.max_monthly_budget_usd.is_finite()
            || self.max_monthly_budget_usd <= 0.0
        {
            return Err(GatewayError::InvalidManagementRequest);
        }
        Ok(())
    }

    pub fn issue(
        &self,
        request: IssueRequest,
        services: Vec<String>,
        routes: Vec<Route>,
    ) -> GatewayResult<Issuance> {
        self.validate()?;
        let rpm = request.rpm_limit.unwrap_or(self.max_rpm);
        let budget = request
            .monthly_budget_usd
            .unwrap_or(self.max_monthly_budget_usd);
        if !(1..=self.max_ttl_seconds).contains(&request.expires_in_seconds)
            || !(1..=self.max_rpm).contains(&rpm)
            || !budget.is_finite()
            || budget <= 0.0
            || budget > self.max_monthly_budget_usd
        {
            return Err(GatewayError::InvalidManagementRequest);
        }
        Ok(Issuance {
            name: normalize_key_name(request.name)?,
            ttl_seconds: request.expires_in_seconds,
            policy: KeyPolicy {
                allowed_routes: routes,
                allowed_providers: vec![Provider::InternalService],
                allowed_services: services,
                rpm_limit: Some(rpm),
                monthly_budget_usd: Some(budget),
                ..KeyPolicy::default()
            },
        })
    }
}

#[derive(Serialize)]
pub struct Service {
    pub name: String,
    pub route_pattern: String,
    pub allowed_methods: Vec<String>,
    #[serde(skip)]
    pub endpoints: Vec<ServiceOpenApiEndpoint>,
}

#[derive(Serialize)]
pub struct ManagedKey {
    pub project_id: Uuid,
    pub service_names: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherit_project_services: Option<bool>,
    pub id: Uuid,
    pub name: Option<String>,
    pub key_prefix: String,
    pub disabled: bool,
    pub expires_at: Timestamp,
    pub revoked_at: Option<Timestamp>,
}

/// Read-only administrator inventory. Keep issuance secrets and hashes out of this DTO.
#[derive(Serialize)]
pub struct GrantKey {
    #[serde(flatten)]
    pub key: ManagedKey,
    pub project_name: String,
    pub project_detached: bool,
    pub created_at: Timestamp,
    pub last_used_at: Option<Timestamp>,
}

pub enum Change {
    Create(IssueRequest, Option<Vec<String>>),
    Assign(Uuid, Option<Vec<String>>),
    Disable(Uuid),
    Enable(Uuid),
    Revoke(Uuid),
    Rotate(Uuid),
}

#[async_trait]
pub trait ManagementStore: Send + Sync {
    async fn grants(&self) -> GatewayResult<Vec<Grant>>;
    async fn grant_keys(&self, id: Uuid) -> GatewayResult<Option<Vec<GrantKey>>>;
    async fn add_grant(
        &self,
        request: GrantRequest,
        audit: AuditEventCreate,
    ) -> GatewayResult<Grant>;
    async fn edit_grant(
        &self,
        id: Uuid,
        patch: GrantPatch,
        audit: AuditEventCreate,
    ) -> GatewayResult<Option<Grant>>;
    async fn remove_grant(&self, id: Uuid, audit: AuditEventCreate) -> GatewayResult<bool>;
    async fn services(
        &self,
        principal: Principal,
        name: Option<&str>,
    ) -> GatewayResult<Vec<Service>>;
    async fn management_projects(
        &self,
        principal: Principal,
    ) -> GatewayResult<Vec<crate::ProjectResponse>>;
    async fn new_management_project(
        &self,
        principal: Principal,
        request: NewProject,
        request_id: &str,
    ) -> GatewayResult<crate::ProjectResponse>;
    async fn assign_project_services(
        &self,
        principal: Principal,
        project_id: Uuid,
        services: Vec<String>,
        request_id: &str,
    ) -> GatewayResult<crate::ProjectResponse>;
    async fn managed_keys(
        &self,
        principal: Principal,
        scope: KeyScope,
    ) -> GatewayResult<Vec<ManagedKey>>;
    async fn change_key(
        &self,
        principal: Principal,
        scope: KeyScope,
        change: Change,
        request_id: &str,
    ) -> GatewayResult<Option<(ManagedKey, Option<VirtualKeyMaterial>)>>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn issuance_defaults_to_the_grant_and_rejects_overrides() {
        let limits = Limits {
            max_ttl_seconds: 900,
            max_rpm: 30,
            max_monthly_budget_usd: 25.0,
            max_active_keys: 2,
        };
        let minimal = json!({"expires_in_seconds":900});
        let issue = |body| {
            limits.issue(
                serde_json::from_value(body).unwrap(),
                vec!["orders".into()],
                vec![Route::ServiceWildcard],
            )
        };
        let policy = issue(minimal.clone()).unwrap().policy;
        assert_eq!(policy.allowed_services, ["orders"]);
        assert_eq!(policy.allowed_routes, [Route::ServiceWildcard]);
        assert_eq!(policy.allowed_providers, [Provider::InternalService]);
        assert_eq!(policy.rpm_limit, Some(30));
        assert_eq!(policy.monthly_budget_usd, Some(25.0));
        for field in [
            "project_id",
            "policy",
            "service_names",
            "owner_type",
            "guardrail_policy",
        ] {
            let mut body = minimal.clone();
            body[field] = json!("other");
            assert!(serde_json::from_value::<IssueRequest>(body).is_err());
        }
        for (field, value) in [
            ("expires_in_seconds", 0),
            ("expires_in_seconds", 901),
            ("rpm_limit", -1),
            ("rpm_limit", 31),
            ("monthly_budget_usd", 0),
            ("monthly_budget_usd", 26),
        ] {
            let mut body = minimal.clone();
            body[field] = json!(value);
            assert!(matches!(
                issue(body),
                Err(GatewayError::InvalidManagementRequest)
            ));
        }
    }
}
