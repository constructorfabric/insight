use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Wire schema name. A breaking change to [`Envelope`] gets a new name.
pub const SCHEMA: &str = "insight.audit.event.v1";

/// The tenant an event belongs to. Never nil and never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "Uuid", into = "Uuid")]
pub struct TenantId(Uuid);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("audit event has no tenant")]
pub struct MissingTenant;

impl TenantId {
    /// # Errors
    /// [`MissingTenant`] when the text is empty, not a UUID, or the nil UUID.
    pub fn parse(raw: &str) -> Result<Self, MissingTenant> {
        Uuid::parse_str(raw.trim())
            .map_err(|_| MissingTenant)
            .and_then(Self::try_from)
    }

    #[must_use]
    pub fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl TryFrom<Uuid> for TenantId {
    type Error = MissingTenant;

    fn try_from(id: Uuid) -> Result<Self, MissingTenant> {
        if id.is_nil() {
            return Err(MissingTenant);
        }
        Ok(Self(id))
    }
}

impl TryFrom<&str> for TenantId {
    type Error = MissingTenant;

    fn try_from(raw: &str) -> Result<Self, MissingTenant> {
        Self::parse(raw)
    }
}

impl TryFrom<&String> for TenantId {
    type Error = MissingTenant;

    fn try_from(raw: &String) -> Result<Self, MissingTenant> {
        Self::parse(raw)
    }
}

impl From<TenantId> for Uuid {
    fn from(tenant: TenantId) -> Self {
        tenant.0
    }
}

impl std::fmt::Display for TenantId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Auth,
    Admin,
    Content,
}

/// The catalogue of audited actions. Wire names are part of the v1 schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Login,
    Logout,
    SessionRefresh,
    SessionRevoke,
    BackChannelLogout,
    IdpRefreshInvalidGrant,
    ServiceTokenIssued,
    McpAuthorization,
    McpTokenIssued,
    McpTokenRefreshed,
    ApiTokenCreated,
    ApiTokenRevoked,
    RoleCreated,
    RoleDeleted,
    PersonRoleCreated,
    PersonRoleDeleted,
    VisibilityCreated,
    VisibilityDeleted,
    IdentityBound,
    IdentityMerged,
    IdentityDetached,
    IdentityExcluded,
    ScheduleSaved,
    ScheduleDeleted,
    ScheduleSuspensionSaved,
    ScheduleResourcesSaved,
    SyncStarted,
    SyncCancelled,
    ConnectorInstanceCreated,
    ConnectorInstanceUpdated,
    ConnectorInstanceDeleted,
    AiSettingsSaved,
    AiSettingsDeleted,
    AiContextCreated,
    AiContextUpdated,
    AiContextDeleted,
    DefinitionCreated,
    DefinitionUpdated,
    DefinitionDeleted,
    FolderCreated,
    FolderUpdated,
    FolderDeleted,
    FolderDashboardAdded,
    FolderDashboardRemoved,
    GrantSaved,
    GrantDeleted,
    OwnerTransferred,
    DashboardTagsSaved,
    PinCreated,
    PinDeleted,
    DatasetSaved,
    DatasetDeleted,
    DatasetRecordsIngested,
    AlertCreated,
    AlertUpdated,
    AlertDeleted,
    AlertEnabled,
    AlertDisabled,
    ScoringConfigSaved,
    ScoringRunPublished,
    ScoringRoleCreated,
    ScoringRoleUpdated,
    ScoringRoleDeleted,
    ScoringRuleSaved,
    ScoringPersonRoleSaved,
    ScoringPersonRoleDeleted,
}

impl Action {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Logout => "logout",
            Self::SessionRefresh => "session_refresh",
            Self::SessionRevoke => "session_revoke",
            Self::BackChannelLogout => "back_channel_logout",
            Self::IdpRefreshInvalidGrant => "idp_refresh_invalid_grant",
            Self::ServiceTokenIssued => "service_token_issued",
            Self::McpAuthorization => "mcp_authorization",
            Self::McpTokenIssued => "mcp_token_issued",
            Self::McpTokenRefreshed => "mcp_token_refreshed",
            Self::ApiTokenCreated => "api_token_created",
            Self::ApiTokenRevoked => "api_token_revoked",
            Self::RoleCreated => "role_created",
            Self::RoleDeleted => "role_deleted",
            Self::PersonRoleCreated => "person_role_created",
            Self::PersonRoleDeleted => "person_role_deleted",
            Self::VisibilityCreated => "visibility_created",
            Self::VisibilityDeleted => "visibility_deleted",
            Self::IdentityBound => "identity_bound",
            Self::IdentityMerged => "identity_merged",
            Self::IdentityDetached => "identity_detached",
            Self::IdentityExcluded => "identity_excluded",
            Self::ScheduleSaved => "schedule_saved",
            Self::ScheduleDeleted => "schedule_deleted",
            Self::ScheduleSuspensionSaved => "schedule_suspension_saved",
            Self::ScheduleResourcesSaved => "schedule_resources_saved",
            Self::SyncStarted => "sync_started",
            Self::SyncCancelled => "sync_cancelled",
            Self::ConnectorInstanceCreated => "connector_instance_created",
            Self::ConnectorInstanceUpdated => "connector_instance_updated",
            Self::ConnectorInstanceDeleted => "connector_instance_deleted",
            Self::AiSettingsSaved => "ai_settings_saved",
            Self::AiSettingsDeleted => "ai_settings_deleted",
            Self::AiContextCreated => "ai_context_created",
            Self::AiContextUpdated => "ai_context_updated",
            Self::AiContextDeleted => "ai_context_deleted",
            Self::DefinitionCreated => "definition_created",
            Self::DefinitionUpdated => "definition_updated",
            Self::DefinitionDeleted => "definition_deleted",
            Self::FolderCreated => "folder_created",
            Self::FolderUpdated => "folder_updated",
            Self::FolderDeleted => "folder_deleted",
            Self::FolderDashboardAdded => "folder_dashboard_added",
            Self::FolderDashboardRemoved => "folder_dashboard_removed",
            Self::GrantSaved => "grant_saved",
            Self::GrantDeleted => "grant_deleted",
            Self::OwnerTransferred => "owner_transferred",
            Self::DashboardTagsSaved => "dashboard_tags_saved",
            Self::PinCreated => "pin_created",
            Self::PinDeleted => "pin_deleted",
            Self::DatasetSaved => "dataset_saved",
            Self::DatasetDeleted => "dataset_deleted",
            Self::DatasetRecordsIngested => "dataset_records_ingested",
            Self::AlertCreated => "alert_created",
            Self::AlertUpdated => "alert_updated",
            Self::AlertDeleted => "alert_deleted",
            Self::AlertEnabled => "alert_enabled",
            Self::AlertDisabled => "alert_disabled",
            Self::ScoringConfigSaved => "scoring_config_saved",
            Self::ScoringRunPublished => "scoring_run_published",
            Self::ScoringRoleCreated => "scoring_role_created",
            Self::ScoringRoleUpdated => "scoring_role_updated",
            Self::ScoringRoleDeleted => "scoring_role_deleted",
            Self::ScoringRuleSaved => "scoring_rule_saved",
            Self::ScoringPersonRoleSaved => "scoring_person_role_saved",
            Self::ScoringPersonRoleDeleted => "scoring_person_role_deleted",
        }
    }

    #[must_use]
    pub fn category(self) -> Category {
        match self {
            Self::Login
            | Self::Logout
            | Self::SessionRefresh
            | Self::SessionRevoke
            | Self::BackChannelLogout
            | Self::IdpRefreshInvalidGrant
            | Self::ServiceTokenIssued
            | Self::McpAuthorization
            | Self::McpTokenIssued
            | Self::McpTokenRefreshed
            | Self::ApiTokenCreated
            | Self::ApiTokenRevoked => Category::Auth,
            Self::RoleCreated
            | Self::RoleDeleted
            | Self::PersonRoleCreated
            | Self::PersonRoleDeleted
            | Self::VisibilityCreated
            | Self::VisibilityDeleted
            | Self::IdentityBound
            | Self::IdentityMerged
            | Self::IdentityDetached
            | Self::IdentityExcluded
            | Self::ScheduleSaved
            | Self::ScheduleDeleted
            | Self::ScheduleSuspensionSaved
            | Self::ScheduleResourcesSaved
            | Self::SyncStarted
            | Self::SyncCancelled
            | Self::ConnectorInstanceCreated
            | Self::ConnectorInstanceUpdated
            | Self::ConnectorInstanceDeleted
            | Self::AiSettingsSaved
            | Self::AiSettingsDeleted
            | Self::AiContextCreated
            | Self::AiContextUpdated
            | Self::AiContextDeleted
            | Self::DatasetSaved
            | Self::DatasetDeleted
            | Self::DatasetRecordsIngested
            | Self::AlertCreated
            | Self::AlertUpdated
            | Self::AlertDeleted
            | Self::AlertEnabled
            | Self::AlertDisabled
            | Self::ScoringConfigSaved
            | Self::ScoringRunPublished
            | Self::ScoringRoleCreated
            | Self::ScoringRoleUpdated
            | Self::ScoringRoleDeleted
            | Self::ScoringRuleSaved
            | Self::ScoringPersonRoleSaved
            | Self::ScoringPersonRoleDeleted => Category::Admin,
            Self::DefinitionCreated
            | Self::DefinitionUpdated
            | Self::DefinitionDeleted
            | Self::FolderCreated
            | Self::FolderUpdated
            | Self::FolderDeleted
            | Self::FolderDashboardAdded
            | Self::FolderDashboardRemoved
            | Self::GrantSaved
            | Self::GrantDeleted
            | Self::OwnerTransferred
            | Self::DashboardTagsSaved
            | Self::PinCreated
            | Self::PinDeleted => Category::Content,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    Failure,
}

impl Outcome {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectType {
    /// A signed-in person. `id` is the person id.
    Person,
    /// A platform service. `id` is the service name.
    Service,
    /// The identity provider of the tenant. `id` is the issuer.
    Idp,
    /// A caller that did not resolve to a person. `id` is empty.
    Anonymous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    #[serde(rename = "type")]
    pub subject_type: SubjectType,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
}

impl Actor {
    #[must_use]
    pub fn person(id: impl Into<String>) -> Self {
        Self::new(SubjectType::Person, id.into())
    }

    #[must_use]
    pub fn service(name: impl Into<String>) -> Self {
        Self::new(SubjectType::Service, name.into())
    }

    #[must_use]
    pub fn idp(issuer: impl Into<String>) -> Self {
        Self::new(SubjectType::Idp, issuer.into())
    }

    #[must_use]
    pub fn anonymous() -> Self {
        Self::new(SubjectType::Anonymous, String::new())
    }

    /// Adds the client address and user agent. Empty values stay out of the event.
    #[must_use]
    pub fn from_client(mut self, ip: &str, user_agent: &str) -> Self {
        self.ip = non_empty(ip);
        self.user_agent = non_empty(user_agent);
        self
    }

    fn new(subject_type: SubjectType, id: String) -> Self {
        Self {
            subject_type,
            id,
            ip: None,
            user_agent: None,
        }
    }
}

/// The real person behind a view-as session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Impersonator {
    pub person_id: String,
}

/// The object the action changed or used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    #[serde(rename = "type")]
    pub target_type: String,
    pub id: String,
}

impl Target {
    #[must_use]
    pub fn new(target_type: &'static str, id: impl Into<String>) -> Self {
        Self {
            target_type: target_type.to_owned(),
            id: id.into(),
        }
    }
}

/// One audited action, before the producer stamps it. A tenant is required to build one.
#[derive(Debug, Clone)]
pub struct Event {
    tenant_id: TenantId,
    action: Action,
    outcome: Outcome,
    actor: Actor,
    target: Target,
    impersonator: Option<Impersonator>,
    request_id: Option<String>,
    details: serde_json::Value,
}

impl Event {
    #[must_use]
    pub fn new(
        tenant_id: TenantId,
        action: Action,
        outcome: Outcome,
        actor: Actor,
        target: Target,
    ) -> Self {
        Self {
            tenant_id,
            action,
            outcome,
            actor,
            target,
            impersonator: None,
            request_id: None,
            details: serde_json::Value::Object(serde_json::Map::new()),
        }
    }

    /// The incoming request or correlation id. Empty means none: the envelope then uses the event id.
    #[must_use]
    pub fn request_id(mut self, request_id: &str) -> Self {
        self.request_id = non_empty(request_id);
        self
    }

    #[must_use]
    pub fn impersonator(mut self, impersonator: Option<Impersonator>) -> Self {
        self.impersonator = impersonator;
        self
    }

    #[must_use]
    pub fn details(mut self, details: serde_json::Value) -> Self {
        self.details = details;
        self
    }

    #[must_use]
    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    #[must_use]
    pub fn action(&self) -> Action {
        self.action
    }

    /// Stamps the event with its id, time and source service.
    #[must_use]
    pub fn into_envelope(
        self,
        service: &str,
        event_id: Uuid,
        timestamp: chrono::DateTime<chrono::Utc>,
    ) -> Envelope {
        let request_id = self.request_id.unwrap_or_else(|| event_id.to_string());
        Envelope {
            schema: SCHEMA.to_owned(),
            event_id,
            timestamp,
            tenant_id: self.tenant_id,
            service: service.to_owned(),
            category: self.action.category(),
            action: self.action,
            outcome: self.outcome,
            actor: self.actor,
            impersonator: self.impersonator,
            target: self.target,
            request_id,
            details: self.details,
        }
    }
}

/// The v1 message on the audit topic. The message key is `tenant_id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub schema: String,
    pub event_id: Uuid,
    #[serde(with = "millis")]
    pub timestamp: chrono::DateTime<chrono::Utc>,
    pub tenant_id: TenantId,
    pub service: String,
    pub category: Category,
    pub action: Action,
    pub outcome: Outcome,
    pub actor: Actor,
    #[serde(default)]
    pub impersonator: Option<Impersonator>,
    pub target: Target,
    pub request_id: String,
    pub details: serde_json::Value,
}

impl Envelope {
    #[must_use]
    pub fn key(&self) -> String {
        self.tenant_id.to_string()
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

mod millis {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        at: &chrono::DateTime<chrono::Utc>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.serialize_str(&at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<chrono::DateTime<chrono::Utc>, D::Error> {
        let raw = String::deserialize(d)?;
        chrono::DateTime::parse_from_rfc3339(&raw)
            .map(|at| at.with_timezone(&chrono::Utc))
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
#[path = "envelope_tests.rs"]
mod tests;
