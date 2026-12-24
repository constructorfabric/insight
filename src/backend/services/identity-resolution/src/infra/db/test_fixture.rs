use std::collections::BTreeMap;

use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, Value};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use crate::domain::seed::SourceAccountKey;

use super::{connect_single, subchart_repo};
use crate::config::VisibilityPolicy;
use crate::domain::built_in_role::BuiltInRole;

const AUTOMATION: Uuid = Uuid::nil();

const ENV_VAR: &str = "INTEGRATION_TESTS_MARIADB_URL";
pub(crate) const FIXTURE_REASON: &str = "visible-set-live-test";
pub(crate) const SOURCE_TYPE: &str = "bamboohr";

pub(crate) struct Fixture {
    url: String,
    pub(crate) db: DatabaseConnection,
    pub(crate) tenant: Uuid,
    pub(crate) source_id: Uuid,
}

pub(crate) struct ProjectedPerson<'a> {
    pub email: Option<&'a str>,
    pub username: Option<&'a str>,
    pub display_name: Option<&'a str>,
    pub first_name: Option<&'a str>,
    pub last_name: Option<&'a str>,
    pub attributes: &'a BTreeMap<String, String>,
}

pub(crate) async fn fixture_or_skip() -> anyhow::Result<Option<Fixture>> {
    let Ok(url) = std::env::var(ENV_VAR) else {
        eprintln!("skip: set {ENV_VAR} to run");
        return Ok(None);
    };
    Ok(Some(Fixture {
        db: connect_single(&url).await?,
        url,
        tenant: Uuid::now_v7(),
        source_id: Uuid::now_v7(),
    }))
}

impl Fixture {
    pub(crate) fn in_another_tenant(&self) -> Self {
        Self {
            url: self.url.clone(),
            db: self.db.clone(),
            tenant: Uuid::now_v7(),
            source_id: self.source_id,
        }
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    pub(crate) async fn seed_lock(&self) -> anyhow::Result<super::SeedLockGuard> {
        super::SeedLockGuard::acquire(&self.url, &self.service_ctx()?, 5)
            .await?
            .ok_or_else(|| anyhow::anyhow!("seed lock of tenant {} is busy", self.tenant))
    }

    pub(crate) fn service_ctx(&self) -> anyhow::Result<SecurityContext> {
        SecurityContext::builder()
            .subject_id(Uuid::now_v7())
            .subject_type("service")
            .subject_tenant_id(self.tenant)
            .build()
            .map_err(|e| anyhow::anyhow!("build security context: {e:?}"))
    }

    pub(crate) fn in_another_source_instance(&self) -> Self {
        Self {
            url: self.url.clone(),
            db: self.db.clone(),
            tenant: self.tenant,
            source_id: Uuid::now_v7(),
        }
    }

    pub(crate) async fn person(&self, email: &str) -> anyhow::Result<Uuid> {
        let person_id = Uuid::now_v7();
        self.person_as(person_id, email).await?;
        self.project_person(person_id, Some(email), None, None, None, None)
            .await?;
        Ok(person_id)
    }

    pub(crate) async fn identity_only_person(&self, email: &str) -> anyhow::Result<Uuid> {
        let person_id = Uuid::now_v7();
        self.person_as(person_id, email).await?;
        Ok(person_id)
    }

    pub(crate) async fn person_as(&self, person_id: Uuid, email: &str) -> anyhow::Result<()> {
        self.exec(
            "INSERT INTO persons (value_type, insight_source_type, insight_source_id,
                 insight_tenant_id, value_id, person_id, author_person_id, reason)
             VALUES ('email', ?, ?, ?, ?, ?, ?, ?)",
            [
                SOURCE_TYPE.into(),
                bytes(self.source_id),
                bytes(self.tenant),
                email.into(),
                bytes(person_id),
                bytes(person_id),
                FIXTURE_REASON.into(),
            ],
        )
        .await
    }

    pub(crate) async fn account_holder(&self, email: &str) -> anyhow::Result<Uuid> {
        let person_id = self.person(email).await?;
        self.observed(person_id, "id", &format!("acct-{}", person_id.simple()))
            .await?;
        Ok(person_id)
    }

    pub(crate) async fn project_person(
        &self,
        person_id: Uuid,
        email: Option<&str>,
        username: Option<&str>,
        display_name: Option<&str>,
        first_name: Option<&str>,
        last_name: Option<&str>,
    ) -> anyhow::Result<()> {
        self.project_person_with_attributes(
            person_id,
            ProjectedPerson {
                email,
                username,
                display_name,
                first_name,
                last_name,
                attributes: &BTreeMap::new(),
            },
        )
        .await
    }

    pub(crate) async fn project_person_with_attributes(
        &self,
        person_id: Uuid,
        projected: ProjectedPerson<'_>,
    ) -> anyhow::Result<()> {
        self.exec(
            "INSERT INTO people
                (insight_tenant_id, person_id, email, username, display_name,
                 first_name, last_name, attributes, valid_from)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(6))
             ON DUPLICATE KEY UPDATE
                 email = VALUES(email),
                 username = VALUES(username),
                 display_name = VALUES(display_name),
                 first_name = VALUES(first_name),
                 last_name = VALUES(last_name),
                 attributes = VALUES(attributes)",
            [
                bytes(self.tenant),
                bytes(person_id),
                projected.email.map(str::to_owned).into(),
                projected.username.map(str::to_owned).into(),
                projected.display_name.map(str::to_owned).into(),
                projected.first_name.map(str::to_owned).into(),
                projected.last_name.map(str::to_owned).into(),
                serde_json::to_string(projected.attributes)?.into(),
            ],
        )
        .await
    }

    pub(crate) async fn observed(
        &self,
        person: Uuid,
        value_type: &str,
        value: &str,
    ) -> anyhow::Result<()> {
        self.exec(
            "INSERT INTO persons (value_type, insight_source_type, insight_source_id,
                 insight_tenant_id, value_id, person_id, author_person_id, reason)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            [
                value_type.into(),
                SOURCE_TYPE.into(),
                bytes(self.source_id),
                bytes(self.tenant),
                value.into(),
                bytes(person),
                bytes(person),
                FIXTURE_REASON.into(),
            ],
        )
        .await
    }

    pub(crate) async fn observed_from(
        &self,
        source_type: &str,
        person: Uuid,
        value_type: &str,
        value: &str,
    ) -> anyhow::Result<()> {
        self.exec(
            "INSERT INTO persons (value_type, insight_source_type, insight_source_id,
                 insight_tenant_id, value_id, person_id, author_person_id, reason)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            [
                value_type.into(),
                source_type.into(),
                bytes(self.source_id),
                bytes(self.tenant),
                value.into(),
                bytes(person),
                bytes(person),
                FIXTURE_REASON.into(),
            ],
        )
        .await
    }

    pub(crate) async fn observed_at(
        &self,
        person: Uuid,
        value_type: &str,
        value: &str,
        seconds_ago: u32,
    ) -> anyhow::Result<()> {
        self.exec(
            "INSERT INTO persons (value_type, insight_source_type, insight_source_id,
                 insight_tenant_id, value_id, person_id, author_person_id, reason, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(6) - INTERVAL ? SECOND)",
            [
                value_type.into(),
                SOURCE_TYPE.into(),
                bytes(self.source_id),
                bytes(self.tenant),
                value.into(),
                bytes(person),
                bytes(person),
                FIXTURE_REASON.into(),
                seconds_ago.into(),
            ],
        )
        .await
    }

    pub(crate) async fn bound_at(
        &self,
        account_id: &str,
        person: Uuid,
        reason: &str,
        seconds_ago: u32,
    ) -> anyhow::Result<SourceAccountKey> {
        self.bind(account_id, person, AUTOMATION, reason, seconds_ago)
            .await
    }

    pub(crate) async fn bound_by_operator_at(
        &self,
        account_id: &str,
        person: Uuid,
        operator: Uuid,
        seconds_ago: u32,
    ) -> anyhow::Result<SourceAccountKey> {
        self.bind(account_id, person, operator, FIXTURE_REASON, seconds_ago)
            .await
    }

    async fn bind(
        &self,
        account_id: &str,
        person: Uuid,
        author: Uuid,
        reason: &str,
        seconds_ago: u32,
    ) -> anyhow::Result<SourceAccountKey> {
        self.exec(
            "INSERT INTO persons (value_type, insight_source_type, insight_source_id,
                 insight_tenant_id, value_id, person_id, author_person_id, reason, created_at)
             VALUES ('id', ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(6) - INTERVAL ? SECOND)",
            [
                SOURCE_TYPE.into(),
                bytes(self.source_id),
                bytes(self.tenant),
                account_id.into(),
                bytes(person),
                bytes(author),
                reason.into(),
                seconds_ago.into(),
            ],
        )
        .await?;
        Ok(self.account(account_id))
    }

    pub(crate) fn account(&self, account_id: &str) -> SourceAccountKey {
        SourceAccountKey {
            source_type: SOURCE_TYPE.to_owned(),
            source_id: self.source_id,
            account_id: account_id.to_owned(),
        }
    }

    pub(crate) async fn emailless_person(&self) -> anyhow::Result<Uuid> {
        let person_id = Uuid::now_v7();
        self.exec(
            "INSERT INTO persons (value_type, insight_source_type, insight_source_id,
                 insight_tenant_id, value_id, person_id, author_person_id, reason)
             VALUES ('id', ?, ?, ?, ?, ?, ?, ?)",
            [
                SOURCE_TYPE.into(),
                bytes(self.source_id),
                bytes(self.tenant),
                format!("acct-{}", person_id.simple()).into(),
                bytes(person_id),
                bytes(person_id),
                FIXTURE_REASON.into(),
            ],
        )
        .await?;
        self.project_person(person_id, None, None, None, None, None)
            .await?;
        Ok(person_id)
    }

    pub(crate) async fn login_minted_person(&self, login: &str) -> anyhow::Result<Uuid> {
        let person_id = Uuid::now_v7();
        self.exec(
            "INSERT INTO persons (value_type, insight_source_type, insight_source_id,
                 insight_tenant_id, value_id, person_id, author_person_id, reason)
             VALUES ('id', ?, ?, ?, ?, ?, ?, ?)",
            [
                SOURCE_TYPE.into(),
                bytes(self.source_id),
                bytes(self.tenant),
                login.into(),
                bytes(person_id),
                bytes(Uuid::nil()),
                crate::domain::login_bootstrap::LOGIN_BOOTSTRAP_REASON.into(),
            ],
        )
        .await?;
        Ok(person_id)
    }

    pub(crate) async fn reports_to(&self, child: Uuid, parent: Uuid) -> anyhow::Result<()> {
        self.exec(
            "INSERT INTO org_chart (insight_tenant_id, insight_source_type, insight_source_id,
                 child_person_id, parent_person_id, author_person_id, reason, valid_from)
             VALUES (?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(6))",
            [
                bytes(self.tenant),
                SOURCE_TYPE.into(),
                bytes(self.source_id),
                bytes(child),
                bytes(parent),
                bytes(parent),
                FIXTURE_REASON.into(),
            ],
        )
        .await
    }

    pub(crate) async fn grant(&self, viewer: Uuid, target: Option<Uuid>) -> anyhow::Result<()> {
        self.exec(
            "INSERT INTO visibility (visibility_id, insight_tenant_id, viewer_person_id,
                 viewed_person_id, valid_from, author_person_id, reason)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP(6), ?, ?)",
            [
                bytes(Uuid::now_v7()),
                bytes(self.tenant),
                bytes(viewer),
                target.map_or(Value::Bytes(None), bytes),
                bytes(viewer),
                FIXTURE_REASON.into(),
            ],
        )
        .await
    }

    pub(crate) async fn make_admin(&self, person_id: Uuid) -> anyhow::Result<()> {
        self.assign(person_id, BuiltInRole::Admin).await
    }

    pub(crate) async fn make_owner(&self, person_id: Uuid) -> anyhow::Result<()> {
        self.make_admin(person_id).await?;
        self.assign(person_id, BuiltInRole::Owner).await
    }

    async fn assign(&self, person_id: Uuid, role: BuiltInRole) -> anyhow::Result<()> {
        self.exec(
            "INSERT INTO person_roles (person_role_id, insight_tenant_id, person_id, role_id,
                 valid_from, author_person_id, reason)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP(6), ?, ?)",
            [
                bytes(Uuid::now_v7()),
                bytes(self.tenant),
                bytes(person_id),
                bytes(role.id()),
                bytes(person_id),
                FIXTURE_REASON.into(),
            ],
        )
        .await
    }

    pub(crate) async fn visible(
        &self,
        viewer: Uuid,
        candidates: &[Uuid],
    ) -> anyhow::Result<Vec<Uuid>> {
        self.visible_under(viewer, candidates, VisibilityPolicy::OrgChart)
            .await
    }

    pub(crate) async fn visible_flat(
        &self,
        viewer: Uuid,
        candidates: &[Uuid],
    ) -> anyhow::Result<Vec<Uuid>> {
        self.visible_under(viewer, candidates, VisibilityPolicy::Flat)
            .await
    }

    async fn visible_under(
        &self,
        viewer: Uuid,
        candidates: &[Uuid],
        policy: VisibilityPolicy,
    ) -> anyhow::Result<Vec<Uuid>> {
        subchart_repo::visible_targets(
            &self.db,
            &self.service_ctx()?,
            viewer,
            candidates,
            SOURCE_TYPE,
            policy,
        )
        .await
    }

    pub(crate) async fn can_see(&self, viewer: Uuid, target: Uuid) -> anyhow::Result<bool> {
        self.probe(viewer, target, VisibilityPolicy::OrgChart).await
    }

    pub(crate) async fn can_see_flat(&self, viewer: Uuid, target: Uuid) -> anyhow::Result<bool> {
        self.probe(viewer, target, VisibilityPolicy::Flat).await
    }

    async fn probe(
        &self,
        viewer: Uuid,
        target: Uuid,
        policy: VisibilityPolicy,
    ) -> anyhow::Result<bool> {
        subchart_repo::is_target_in_visible_set(
            &self.db,
            &self.service_ctx()?,
            viewer,
            target,
            SOURCE_TYPE,
            None,
            policy,
        )
        .await
    }

    async fn exec(&self, sql: &str, values: impl IntoIterator<Item = Value>) -> anyhow::Result<()> {
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::MySql,
                sql,
                values,
            ))
            .await?;
        Ok(())
    }
}

pub(crate) fn bytes(id: Uuid) -> Value {
    id.as_bytes().to_vec().into()
}
