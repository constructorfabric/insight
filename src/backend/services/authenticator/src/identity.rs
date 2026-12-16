use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use async_trait::async_trait;
use uuid::Uuid;

use crate::jwt::{GatewayClaims, KeyStore, signable_tenant};

const IDENTITY_REQUEST_TIMEOUT_SECS: u64 = 20;
const IDENTITY_CONNECT_TIMEOUT_SECS: u64 = 5;

#[derive(Debug, Clone)]
pub enum ResolveTarget {
    ExternalId {
        source_type: String,
        external_id: String,
    },
    Email(String),
    RosterEmail(String),
}

#[derive(Debug, Clone)]
pub struct IdpIdentity {
    pub sub: String,
    pub email: String,
    pub tenant_id: String,
    pub resolve_by: ResolveTarget,
}

#[derive(Debug, Clone)]
pub struct PersonResolution {
    pub person_id: String,
    pub tenant_id: String,
}

pub(crate) const ADMIN_ROLE: &str = "admin";

pub(crate) fn holds_admin_role(roles: &[String]) -> bool {
    roles.iter().any(|role| role == ADMIN_ROLE)
}

#[async_trait]
pub trait PersonResolver: Send + Sync {
    async fn resolve(&self, id: &IdpIdentity) -> anyhow::Result<Option<PersonResolution>>;

    async fn provision(&self, id: &IdpIdentity) -> anyhow::Result<Option<PersonResolution>> {
        let _ = id;
        Ok(None)
    }

    async fn active_roles(&self, person_id: &str, tenant_id: &str) -> anyhow::Result<Vec<String>> {
        let _ = (person_id, tenant_id);
        Ok(Vec::new())
    }
}

#[derive(Clone)]
pub struct IdentityPersonResolver {
    base_url: String,
    http: reqwest::Client,
    keystore: Arc<KeyStore>,
    issuer: String,
    audience: String,
}

#[derive(serde::Deserialize)]
struct ResolveProfile {
    insight_source_id: Option<Uuid>,
}

fn provisionable_external_id(target: &ResolveTarget) -> Option<(&str, &str)> {
    match target {
        ResolveTarget::ExternalId {
            source_type,
            external_id,
        } => Some((source_type, external_id)),
        ResolveTarget::Email(_) | ResolveTarget::RosterEmail(_) => None,
    }
}

impl IdentityPersonResolver {
    pub fn new(
        base_url: &str,
        keystore: Arc<KeyStore>,
        issuer: String,
        audience: String,
    ) -> anyhow::Result<Self> {
        let http = insight_http_client::client_builder()?
            .timeout(std::time::Duration::from_secs(
                IDENTITY_REQUEST_TIMEOUT_SECS,
            ))
            .connect_timeout(std::time::Duration::from_secs(
                IDENTITY_CONNECT_TIMEOUT_SECS,
            ))
            .build()
            .context("building the Identity HTTP client")?;

        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            http,
            keystore,
            issuer,
            audience,
        })
    }

    fn mint_service_token(&self, tenant_id: &str) -> anyhow::Result<String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("system clock before epoch")?
            .as_secs();
        let claims = GatewayClaims {
            sub: Uuid::new_v5(&Uuid::NAMESPACE_URL, b"service:authenticator").to_string(),
            tenant_id: signable_tenant(tenant_id)?,
            roles: vec!["service".to_owned()],
            sub_type: "service".to_owned(),
            sid: "service:authenticator".to_owned(),
            iss: self.issuer.clone(),
            aud: self.audience.clone(),
            scope: None,
            iat: now,
            exp: now + 60,
            jti: Uuid::now_v7().to_string(),
            act: None,
        };
        self.keystore.sign(&claims)
    }

    async fn resolve_query(
        &self,
        path: &str,
        tenant_id: &str,
        query: &[(&str, &str)],
    ) -> anyhow::Result<Option<Uuid>> {
        if self.base_url.is_empty() {
            return Ok(None);
        }
        let url = format!("{}{path}", self.base_url);
        let token = self.mint_service_token(tenant_id)?;
        let resp = self
            .http
            .get(&url)
            .query(query)
            .bearer_auth(token)
            .send()
            .await
            .context("Identity request")?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        anyhow::ensure!(
            resp.status().is_success(),
            "Identity returned {} for {path}?{query:?}",
            resp.status()
        );
        let profile: ResolveProfile = resp.json().await.context("decode ResolveProfile")?;
        Ok(profile.insight_source_id.filter(|id| !id.is_nil()))
    }
}

fn resolve_request(target: &ResolveTarget) -> (&'static str, Vec<(&'static str, &str)>) {
    match target {
        ResolveTarget::ExternalId {
            source_type,
            external_id,
        } => (
            "/internal/persons/by-external-id",
            vec![("source_type", source_type), ("external_id", external_id)],
        ),
        ResolveTarget::RosterEmail(email) => {
            ("/internal/persons/by-roster-email", vec![("email", email)])
        }
        ResolveTarget::Email(email) => (
            "/internal/persons/by-email-override",
            vec![("email", email)],
        ),
    }
}

impl IdentityPersonResolver {
    async fn provision_person_by_external_id(
        &self,
        source_type: &str,
        external_id: &str,
        tenant_id: &str,
    ) -> anyhow::Result<Option<Uuid>> {
        if self.base_url.is_empty() {
            return Ok(None);
        }
        let url = format!("{}/internal/persons/provision", self.base_url);
        let token = self.mint_service_token(tenant_id)?;
        let resp = self
            .http
            .post(&url)
            .bearer_auth(token)
            .json(&serde_json::json!({
                "source_type": source_type,
                "external_id": external_id,
                "tenant_id": tenant_id,
            }))
            .send()
            .await
            .context("Identity provision request")?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        anyhow::ensure!(
            status.is_success(),
            "Identity returned {status} for /internal/persons/provision"
        );
        let profile: ResolveProfile = resp.json().await.context("decode ResolveProfile")?;
        Ok(profile.insight_source_id.filter(|id| !id.is_nil()))
    }
}

#[derive(serde::Deserialize)]
struct ActiveRolesProfile {
    roles: Vec<String>,
}

#[async_trait]
impl PersonResolver for IdentityPersonResolver {
    async fn resolve(&self, id: &IdpIdentity) -> anyhow::Result<Option<PersonResolution>> {
        let (path, query) = resolve_request(&id.resolve_by);
        let person_id = self.resolve_query(path, &id.tenant_id, &query).await?;
        let Some(person_id) = person_id else {
            return Ok(None);
        };
        Ok(Some(PersonResolution {
            person_id: person_id.to_string(),
            tenant_id: id.tenant_id.clone(),
        }))
    }

    async fn provision(&self, id: &IdpIdentity) -> anyhow::Result<Option<PersonResolution>> {
        let Some((source_type, external_id)) = provisionable_external_id(&id.resolve_by) else {
            return Ok(None);
        };
        let person_id = self
            .provision_person_by_external_id(source_type, external_id, &id.tenant_id)
            .await?;
        Ok(person_id.map(|person_id| PersonResolution {
            person_id: person_id.to_string(),
            tenant_id: id.tenant_id.clone(),
        }))
    }

    async fn active_roles(&self, person_id: &str, tenant_id: &str) -> anyhow::Result<Vec<String>> {
        if self.base_url.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!("{}/internal/persons/active-roles", self.base_url);
        let token = self.mint_service_token(tenant_id)?;
        let resp = self
            .http
            .get(&url)
            .query(&[("person_id", person_id)])
            .bearer_auth(token)
            .send()
            .await
            .context("Identity active-roles request")?;
        anyhow::ensure!(
            resp.status().is_success(),
            "Identity returned {} for /internal/persons/active-roles",
            resp.status()
        );
        let profile: ActiveRolesProfile = resp.json().await.context("decode ActiveRolesProfile")?;
        Ok(profile.roles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct LookupOnly;

    #[async_trait]
    impl PersonResolver for LookupOnly {
        async fn resolve(&self, _id: &IdpIdentity) -> anyhow::Result<Option<PersonResolution>> {
            Ok(None)
        }
    }

    fn external_id(source_type: &str, external_id: &str) -> ResolveTarget {
        ResolveTarget::ExternalId {
            source_type: source_type.to_owned(),
            external_id: external_id.to_owned(),
        }
    }

    fn identity(resolve_by: ResolveTarget) -> IdpIdentity {
        IdpIdentity {
            sub: "subject".to_owned(),
            email: "someone@example.com".to_owned(),
            tenant_id: Uuid::from_u128(7).to_string(),
            resolve_by,
        }
    }

    #[test]
    fn only_a_login_is_provisionable_never_the_view_as_override() {
        assert_eq!(
            provisionable_external_id(&external_id("github", "octocat")),
            Some(("github", "octocat")),
        );
        assert_eq!(
            provisionable_external_id(&ResolveTarget::Email("typo@example.com".to_owned())),
            None,
            "an operator's typed email must never mint the person it names",
        );
        assert_eq!(
            provisionable_external_id(&ResolveTarget::RosterEmail("user@example.com".to_owned())),
            None,
            "a login resolved by address cannot mint either — minting needs the \
             source-native id the roster observed, and an address is not it",
        );
    }

    #[test]
    fn each_target_resolves_through_its_own_route() {
        let login = external_id("ms-entra", "00000000-oid");
        let (path, query) = resolve_request(&login);
        assert_eq!(path, "/internal/persons/by-external-id");
        assert_eq!(
            query,
            vec![("source_type", "ms-entra"), ("external_id", "00000000-oid")]
        );

        let roster_login = ResolveTarget::RosterEmail("user@example.com".to_owned());
        let (path, query) = resolve_request(&roster_login);
        assert_eq!(path, "/internal/persons/by-roster-email");
        assert_eq!(query, vec![("email", "user@example.com")]);

        let override_target = ResolveTarget::Email("ops@example.com".to_owned());
        let (path, query) = resolve_request(&override_target);
        assert_eq!(path, "/internal/persons/by-email-override");
        assert_eq!(query, vec![("email", "ops@example.com")]);
    }

    #[test]
    fn no_address_target_carries_the_source_type() {
        for target in [
            ResolveTarget::RosterEmail("user@example.com".to_owned()),
            ResolveTarget::Email("ops@example.com".to_owned()),
        ] {
            let (_, query) = resolve_request(&target);
            assert!(
                query.iter().all(|(k, _)| *k != "source_type"),
                "{target:?} must not send source_type",
            );
        }
    }

    #[tokio::test]
    async fn a_resolver_without_a_roles_source_grants_nothing() -> anyhow::Result<()> {
        let roles = LookupOnly.active_roles("person", "tenant").await?;

        assert!(roles.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn a_resolver_without_minting_power_fails_closed() -> anyhow::Result<()> {
        let provisioned = LookupOnly
            .provision(&identity(external_id("github", "octocat")))
            .await?;

        assert!(provisioned.is_none());
        Ok(())
    }
}
