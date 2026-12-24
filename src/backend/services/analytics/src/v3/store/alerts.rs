#[cfg(test)]
pub(crate) mod memory;

use std::fmt;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDateTime, Utc};
use sea_orm::{
    ConnectionTrait as _, DatabaseConnection, DbBackend, FromQueryResult, Statement,
    TransactionTrait as _,
};
use uuid::Uuid;

use crate::v3::domain::access::TenantId;
use crate::v3::domain::alerts::condition::{Condition, Witness};
use crate::v3::domain::alerts::delivery::Attempted;
use crate::v3::domain::alerts::rule::{
    Accepted, AlertName, AlertPage, AlertRule, AlertStore, AlertStoreError, AlertSummary,
    EvaluationState, Notification, NotificationStatus, Recorded, Recording, RuleSpec, Write,
};
use crate::v3::domain::alerts::{Outcome, UnknownReason, last_valid_breached, transition};
use crate::v3::domain::definition::{DefinitionId, Page};
use crate::v3::store::{bound, like_escaped};

const LAST_ERROR_CHARS: usize = 1000;
const PROVIDER_RECEIPT_CHARS: usize = 256;

const CREATE_ATTEMPTS: usize = 3;
/// `SQLSTATE` of a deadlock: two creates both held the gap after the last
/// rule, which an empty table makes certain, and both went to insert.
const DEADLOCK_SQLSTATE: &str = "40001";

const RULE_COLUMNS: &str = "id, name, metric, rule_condition, context_columns, range_code, interval_secs, destination, enabled, revision, last_evaluated_at, last_outcome, last_reason, last_witness, last_valid_breached, breached_since, created_by, created_at, updated_at";

const SELECT_BY_ID: &str =
    "SELECT {columns} FROM alert_rules WHERE insight_tenant_id = {tenant} AND id = ?";
const SELECT_BY_ID_HELD: &str =
    "SELECT {columns} FROM alert_rules WHERE insight_tenant_id = {tenant} AND id = ? FOR UPDATE";
const SELECT_ENABLED: &str = "SELECT {columns} FROM alert_rules WHERE insight_tenant_id = {tenant} AND enabled = 1 ORDER BY name, id";
const PAGE_RULES: &str = "SELECT id, name, metric, enabled FROM alert_rules WHERE insight_tenant_id = {tenant} AND (name LIKE ? OR metric LIKE ?) ORDER BY name, id LIMIT ? OFFSET ?";
const COUNT_MATCHES: &str = "SELECT COUNT(*) AS total FROM alert_rules WHERE insight_tenant_id = {tenant} AND (name LIKE ? OR metric LIKE ?)";
/// The count a create checks, as a locking read: `InnoDB` locks every row of
/// the tenant it scans and the gap after the last one, so a second create of
/// the same tenant waits here until the first has committed or rolled back,
/// and then counts its rule.
const COUNT_ALL_HELD: &str =
    "SELECT COUNT(*) AS total FROM alert_rules WHERE insight_tenant_id = {tenant} FOR UPDATE";
const NOW: &str = "SELECT UTC_TIMESTAMP(6) AS now";

const INSERT_RULE: &str = "INSERT INTO alert_rules (insight_tenant_id, id, name, metric, rule_condition, context_columns, range_code, interval_secs, destination, enabled, revision, created_by, created_at, updated_at) VALUES ({tenant}, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?)";
const REPLACE_RULE: &str = "UPDATE alert_rules SET name = ?, metric = ?, rule_condition = ?, context_columns = ?, range_code = ?, interval_secs = ?, destination = ?, enabled = ?, revision = revision + 1, last_evaluated_at = NULL, last_outcome = NULL, last_reason = NULL, last_witness = NULL, last_valid_breached = NULL, breached_since = NULL, updated_at = ? WHERE insight_tenant_id = {tenant} AND id = ? AND revision = ?";
const SET_ENABLED: &str = "UPDATE alert_rules SET enabled = ?, revision = revision + 1, last_evaluated_at = NULL, last_outcome = NULL, last_reason = NULL, last_witness = NULL, last_valid_breached = NULL, breached_since = NULL, updated_at = ? WHERE insight_tenant_id = {tenant} AND id = ? AND revision = ?";
const DELETE_RULE: &str = "DELETE FROM alert_rules WHERE insight_tenant_id = {tenant} AND id = ?";
const DELETE_NOTIFICATIONS: &str =
    "DELETE FROM alert_notifications WHERE insight_tenant_id = {tenant} AND rule_id = ?";
const CANCEL_PENDING: &str = "UPDATE alert_notifications SET status = ?, updated_at = ? WHERE insight_tenant_id = {tenant} AND rule_id = ? AND status = ?";

const RECORD_CHECK: &str = "UPDATE alert_rules SET last_evaluated_at = ?, last_outcome = ?, last_reason = ?, last_witness = ?, last_valid_breached = ?, breached_since = ? WHERE insight_tenant_id = {tenant} AND id = ? AND revision = ? AND enabled = 1";
const INSERT_NOTIFICATION: &str = "INSERT INTO alert_notifications (insight_tenant_id, id, rule_id, rule_revision, rule_name, metric, metric_name, rule_condition, context_columns, witness, evaluated_at, destination, status, attempts, created_at, updated_at) VALUES ({tenant}, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?)";
const TRIM_NOTIFICATIONS: &str = "DELETE FROM alert_notifications WHERE insight_tenant_id = {tenant} AND rule_id = ? AND status <> ? AND id NOT IN (SELECT id FROM (SELECT newest.id FROM alert_notifications newest WHERE newest.insight_tenant_id = {tenant} AND newest.rule_id = ? ORDER BY newest.created_at DESC, newest.id DESC LIMIT ?) AS kept)";

const NOTIFICATION_COLUMNS: &str = "id, rule_id, rule_revision, rule_name, metric, metric_name, rule_condition, context_columns, witness, evaluated_at, destination, status, attempts, last_error, provider_receipt, created_at";
const SELECT_NOTIFICATION: &str =
    "SELECT {columns} FROM alert_notifications WHERE insight_tenant_id = {tenant} AND id = ?";
const SELECT_NOTIFICATION_HELD: &str = "SELECT {columns} FROM alert_notifications WHERE insight_tenant_id = {tenant} AND id = ? FOR UPDATE";
const SELECT_PENDING: &str = "SELECT {columns} FROM alert_notifications WHERE insight_tenant_id = {tenant} AND status = ? ORDER BY created_at ASC, id ASC";
const RECORD_ATTEMPT: &str = "UPDATE alert_notifications SET status = ?, attempts = attempts + 1, last_error = ?, provider_receipt = ?, updated_at = ? WHERE insight_tenant_id = {tenant} AND id = ? AND status = ?";
const SELECT_NOTIFICATIONS: &str = "SELECT {columns} FROM alert_notifications WHERE insight_tenant_id = {tenant} AND rule_id = ? ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?";

// SAFETY: the only statement without the tenant. It reads tenant ids, never
// a tenant's rows.
const SELECT_TENANTS: &str = "SELECT HEX(insight_tenant_id) AS tenant FROM alert_rules WHERE enabled = 1 UNION SELECT HEX(insight_tenant_id) AS tenant FROM alert_notifications WHERE status = ?";

fn rules_sql(template: &str) -> String {
    template.replace("{columns}", RULE_COLUMNS)
}

fn notifications_sql(template: &str) -> String {
    template.replace("{columns}", NOTIFICATION_COLUMNS)
}

fn statement(sql: String, values: impl IntoIterator<Item = sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::MySql, sql, values)
}

fn id_column(id: Uuid) -> sea_orm::Value {
    id.simple().to_string().into()
}

fn stamp(at: DateTime<Utc>) -> sea_orm::Value {
    at.naive_utc().into()
}

#[derive(Debug, PartialEq, Eq)]
struct AttemptColumns {
    status: NotificationStatus,
    last_error: Option<String>,
    provider_receipt: Option<String>,
}

fn attempt_columns(attempted: &Attempted) -> AttemptColumns {
    match attempted {
        Attempted::Sent(receipt) => AttemptColumns {
            status: NotificationStatus::Sent,
            last_error: None,
            provider_receipt: Some(fitted(&receipt.0, PROVIDER_RECEIPT_CHARS)),
        },
        Attempted::Retry(error) => AttemptColumns {
            status: NotificationStatus::Pending,
            last_error: Some(fitted(error, LAST_ERROR_CHARS)),
            provider_receipt: None,
        },
        Attempted::Failed(error) => AttemptColumns {
            status: NotificationStatus::Failed,
            last_error: Some(fitted(error, LAST_ERROR_CHARS)),
            provider_receipt: None,
        },
    }
}

fn fitted(value: &str, chars: usize) -> String {
    value.chars().take(chars).collect()
}

fn is_deadlock(error: &AlertStoreError) -> bool {
    let AlertStoreError::Database(
        sea_orm::DbErr::Exec(sea_orm::RuntimeErr::SqlxError(sqlx))
        | sea_orm::DbErr::Query(sea_orm::RuntimeErr::SqlxError(sqlx)),
    ) = error
    else {
        return false;
    };
    let sea_orm::sqlx::Error::Database(database) = sqlx.as_ref() else {
        return false;
    };

    database
        .code()
        .is_some_and(|code| code == DEADLOCK_SQLSTATE)
}

pub(crate) struct MariaAlerts {
    db: DatabaseConnection,
    notifications_kept_per_rule: u64,
    tenant: TenantId,
}

impl crate::v3::store::Tenants<dyn AlertStore> for MariaAlerts {
    fn of(&self, tenant: TenantId) -> std::sync::Arc<dyn AlertStore> {
        std::sync::Arc::new(Self::new(
            self.db.clone(),
            self.notifications_kept_per_rule,
            tenant,
        ))
    }
}

impl MariaAlerts {
    pub(crate) fn new(
        db: DatabaseConnection,
        notifications_kept_per_rule: u64,
        tenant: TenantId,
    ) -> Self {
        Self {
            db,
            notifications_kept_per_rule,
            tenant,
        }
    }

    fn bound(&self, statement: Statement) -> Statement {
        bound(self.tenant, statement)
    }

    async fn now<C: sea_orm::ConnectionTrait>(
        connection: &C,
    ) -> Result<DateTime<Utc>, AlertStoreError> {
        let row = NowRow::find_by_statement(Statement::from_string(DbBackend::MySql, NOW))
            .one(connection)
            .await?
            .ok_or_else(|| sea_orm::DbErr::Custom("the store has no clock".to_owned()))?;

        Ok(row.now.and_utc())
    }

    async fn one<C: sea_orm::ConnectionTrait>(
        &self,
        connection: &C,
        template: &str,
        value: sea_orm::Value,
    ) -> Result<Option<AlertRule>, AlertStoreError> {
        RuleRow::find_by_statement(self.bound(statement(rules_sql(template), [value])))
            .one(connection)
            .await?
            .map(RuleRow::into_rule)
            .transpose()
    }

    async fn create_once(
        &self,
        write: &Write,
        max_rules: u64,
    ) -> Result<AlertRule, AlertStoreError> {
        let transaction = self.db.begin().await?;
        let now = Self::now(&transaction).await?;

        let rule = self
            .insert_within(&transaction, write, max_rules, now)
            .await?;
        transaction.commit().await?;

        Ok(rule)
    }

    async fn insert_within(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        write: &Write,
        max_rules: u64,
        now: DateTime<Utc>,
    ) -> Result<AlertRule, AlertStoreError> {
        let counted = TotalRow::find_by_statement(
            self.bound(Statement::from_string(DbBackend::MySql, COUNT_ALL_HELD)),
        )
        .one(transaction)
        .await?;
        let held = counted.map_or(0, |row| u64::try_from(row.total).unwrap_or(0));
        if held >= max_rules {
            return Err(AlertStoreError::TooMany(max_rules));
        }

        self.insert(transaction, write, now).await
    }

    async fn insert(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        write: &Write,
        now: DateTime<Utc>,
    ) -> Result<AlertRule, AlertStoreError> {
        let id = Uuid::now_v7();
        let spec = &write.spec;
        transaction
            .execute_raw(self.bound(statement(
                INSERT_RULE.to_owned(),
                [
                    id_column(id),
                    spec.name.as_str().into(),
                    spec.metric.as_str().into(),
                    spec.condition.to_stored().into(),
                    context_columns_stored(&spec.context_columns).into(),
                    spec.range.clone().into(),
                    spec.interval_secs.into(),
                    spec.destination.as_str().into(),
                    write.enabled.into(),
                    write.actor.map(|actor| actor.simple().to_string()).into(),
                    stamp(now),
                    stamp(now),
                ],
            )))
            .await?;

        self.one(transaction, SELECT_BY_ID, id_column(id))
            .await?
            .ok_or(AlertStoreError::NotFound(id))
    }

    async fn rewrite(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        current: &AlertRule,
        write: &Write,
        expected: u32,
        now: DateTime<Utc>,
    ) -> Result<AlertRule, AlertStoreError> {
        if current.revision != expected {
            return Err(AlertStoreError::Conflict {
                id: current.id,
                current: current.revision,
                expected,
            });
        }

        let spec = &write.spec;
        transaction
            .execute_raw(self.bound(statement(
                REPLACE_RULE.to_owned(),
                [
                    spec.name.as_str().into(),
                    spec.metric.as_str().into(),
                    spec.condition.to_stored().into(),
                    context_columns_stored(&spec.context_columns).into(),
                    spec.range.clone().into(),
                    spec.interval_secs.into(),
                    spec.destination.as_str().into(),
                    write.enabled.into(),
                    stamp(now),
                    id_column(current.id),
                    expected.into(),
                ],
            )))
            .await?;
        if !write.enabled {
            self.cancel_pending(transaction, current.id, now).await?;
        }

        self.one(transaction, SELECT_BY_ID, id_column(current.id))
            .await?
            .ok_or(AlertStoreError::NotFound(current.id))
    }

    async fn owe_notification(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        current: &AlertRule,
        recording: &Recording,
        witness: &Witness,
        now: DateTime<Utc>,
    ) -> Result<Notification, AlertStoreError> {
        let notification = Notification {
            id: Uuid::now_v7(),
            rule_id: current.id,
            rule_revision: current.revision,
            rule_name: current.spec.name.clone(),
            metric: current.spec.metric.clone(),
            metric_name: recording.metric_name.clone(),
            condition: current.spec.condition.clone(),
            context_columns: current.spec.context_columns.clone(),
            witness: witness.clone(),
            evaluated_at: recording.evaluated_at,
            destination: current.spec.destination.clone(),
            status: NotificationStatus::Pending,
            attempts: 0,
            last_error: None,
            provider_receipt: None,
            created_at: now,
        };
        transaction
            .execute_raw(self.bound(statement(
                INSERT_NOTIFICATION.to_owned(),
                [
                    id_column(notification.id),
                    id_column(notification.rule_id),
                    notification.rule_revision.into(),
                    notification.rule_name.as_str().into(),
                    notification.metric.as_str().into(),
                    notification.metric_name.as_deref().into(),
                    notification.condition.to_stored().into(),
                    context_columns_stored(&notification.context_columns).into(),
                    notification.witness.to_json().to_string().into(),
                    stamp(notification.evaluated_at),
                    notification.destination.as_str().into(),
                    notification.status.as_str().into(),
                    stamp(now),
                    stamp(now),
                ],
            )))
            .await?;
        transaction
            .execute_raw(self.bound(statement(
                TRIM_NOTIFICATIONS.to_owned(),
                [
                    id_column(current.id),
                    NotificationStatus::Pending.as_str().into(),
                    id_column(current.id),
                    self.notifications_kept_per_rule.into(),
                ],
            )))
            .await?;

        Ok(notification)
    }

    async fn cancel_pending(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        rule_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), AlertStoreError> {
        transaction
            .execute_raw(self.bound(statement(
                CANCEL_PENDING.to_owned(),
                [
                    NotificationStatus::Cancelled.as_str().into(),
                    stamp(now),
                    id_column(rule_id),
                    NotificationStatus::Pending.as_str().into(),
                ],
            )))
            .await?;

        Ok(())
    }
}

#[async_trait]
impl AlertStore for MariaAlerts {
    async fn create(&self, write: Write, max_rules: u64) -> Result<AlertRule, AlertStoreError> {
        let mut attempt = 1;
        loop {
            match self.create_once(&write, max_rules).await {
                Err(error) if attempt < CREATE_ATTEMPTS && is_deadlock(&error) => attempt += 1,
                outcome => return outcome,
            }
        }
    }

    async fn replace(
        &self,
        id: Uuid,
        expected_revision: u32,
        write: Write,
    ) -> Result<AlertRule, AlertStoreError> {
        let transaction = self.db.begin().await?;
        let now = Self::now(&transaction).await?;

        let current = self
            .one(&transaction, SELECT_BY_ID_HELD, id_column(id))
            .await?
            .ok_or(AlertStoreError::NotFound(id))?;
        let rule = self
            .rewrite(&transaction, &current, &write, expected_revision, now)
            .await?;
        transaction.commit().await?;

        Ok(rule)
    }

    async fn get(&self, id: Uuid) -> Result<Option<AlertRule>, AlertStoreError> {
        self.one(&self.db, SELECT_BY_ID, id_column(id)).await
    }

    async fn page(&self, needle: &str, page: Page) -> Result<AlertPage, AlertStoreError> {
        let pattern = format!("%{}%", like_escaped(needle));
        let rows = SummaryRow::find_by_statement(self.bound(statement(
            PAGE_RULES.to_owned(),
            [
                pattern.clone().into(),
                pattern.clone().into(),
                page.limit().into(),
                page.offset().into(),
            ],
        )))
        .all(&self.db)
        .await?;

        let counted = TotalRow::find_by_statement(self.bound(statement(
            COUNT_MATCHES.to_owned(),
            [pattern.clone().into(), pattern.into()],
        )))
        .one(&self.db)
        .await?;

        Ok(AlertPage {
            alerts: rows
                .into_iter()
                .map(SummaryRow::into_summary)
                .collect::<Result<_, _>>()?,
            total: counted.map_or(0, |row| u64::try_from(row.total).unwrap_or(0)),
        })
    }

    async fn enabled(&self) -> Result<Vec<AlertRule>, AlertStoreError> {
        RuleRow::find_by_statement(self.bound(Statement::from_string(
            DbBackend::MySql,
            rules_sql(SELECT_ENABLED),
        )))
        .all(&self.db)
        .await?
        .into_iter()
        .map(RuleRow::into_rule)
        .collect()
    }

    async fn set_enabled(
        &self,
        id: Uuid,
        expected_revision: u32,
        enabled: bool,
    ) -> Result<AlertRule, AlertStoreError> {
        let transaction = self.db.begin().await?;
        let now = Self::now(&transaction).await?;

        let current = self
            .one(&transaction, SELECT_BY_ID_HELD, id_column(id))
            .await?
            .ok_or(AlertStoreError::NotFound(id))?;
        if current.revision != expected_revision {
            return Err(AlertStoreError::Conflict {
                id,
                current: current.revision,
                expected: expected_revision,
            });
        }

        transaction
            .execute_raw(self.bound(statement(
                SET_ENABLED.to_owned(),
                [
                    enabled.into(),
                    stamp(now),
                    id_column(current.id),
                    expected_revision.into(),
                ],
            )))
            .await?;
        if !enabled {
            self.cancel_pending(&transaction, current.id, now).await?;
        }

        let rule = self
            .one(&transaction, SELECT_BY_ID, id_column(current.id))
            .await?
            .ok_or(AlertStoreError::NotFound(id))?;
        transaction.commit().await?;

        Ok(rule)
    }

    async fn delete(&self, id: Uuid) -> Result<Option<AlertRule>, AlertStoreError> {
        let transaction = self.db.begin().await?;

        let Some(current) = self
            .one(&transaction, SELECT_BY_ID_HELD, id_column(id))
            .await?
        else {
            transaction.rollback().await?;
            return Ok(None);
        };

        transaction
            .execute_raw(self.bound(statement(
                DELETE_NOTIFICATIONS.to_owned(),
                [id_column(current.id)],
            )))
            .await?;
        transaction
            .execute_raw(self.bound(statement(DELETE_RULE.to_owned(), [id_column(current.id)])))
            .await?;
        transaction.commit().await?;

        Ok(Some(current))
    }

    async fn record(&self, recording: Recording) -> Result<Recorded, AlertStoreError> {
        let transaction = self.db.begin().await?;
        let now = Self::now(&transaction).await?;

        let Some(current) = self
            .one(
                &transaction,
                SELECT_BY_ID_HELD,
                id_column(recording.rule_id),
            )
            .await?
        else {
            transaction.rollback().await?;
            return Ok(Recorded::Stale);
        };
        if current.revision != recording.revision || !current.enabled {
            transaction.rollback().await?;
            return Ok(Recorded::Stale);
        }

        let previous = current.state.last_valid_breached;
        let next = last_valid_breached(previous, &recording.outcome);
        let owed = transition(previous, &recording.outcome)
            == crate::v3::domain::alerts::Transition::Notify;
        let breached_since = match (next, current.state.breached_since) {
            (Some(true), Some(since)) if previous == Some(true) => Some(since),
            (Some(true), _) => Some(recording.evaluated_at),
            (Some(false), _) => None,
            (None, since) => since,
        };

        let outcome = &recording.outcome;
        transaction
            .execute_raw(
                self.bound(statement(
                    RECORD_CHECK.to_owned(),
                    [
                        stamp(recording.evaluated_at),
                        outcome.as_str().into(),
                        outcome.reason().map(UnknownReason::as_str).into(),
                        outcome
                            .witness()
                            .map(|witness| witness.to_json().to_string())
                            .into(),
                        next.into(),
                        breached_since.map(|since| since.naive_utc()).into(),
                        id_column(current.id),
                        recording.revision.into(),
                    ],
                )),
            )
            .await?;

        let notification = match (owed, outcome.witness()) {
            (true, Some(witness)) => Some(
                self.owe_notification(&transaction, &current, &recording, witness, now)
                    .await?,
            ),
            _ => None,
        };

        let rule = self
            .one(&transaction, SELECT_BY_ID, id_column(current.id))
            .await?
            .ok_or(AlertStoreError::NotFound(current.id))?;
        transaction.commit().await?;

        Ok(Recorded::Accepted(Box::new(Accepted {
            rule,
            notification,
        })))
    }

    async fn notifications(
        &self,
        rule_id: Uuid,
        page: Page,
    ) -> Result<Vec<Notification>, AlertStoreError> {
        NotificationRow::find_by_statement(self.bound(statement(
            notifications_sql(SELECT_NOTIFICATIONS),
            [
                id_column(rule_id),
                page.limit().into(),
                page.offset().into(),
            ],
        )))
        .all(&self.db)
        .await?
        .into_iter()
        .map(NotificationRow::into_notification)
        .collect()
    }

    async fn notification(&self, id: Uuid) -> Result<Option<Notification>, AlertStoreError> {
        NotificationRow::find_by_statement(self.bound(statement(
            notifications_sql(SELECT_NOTIFICATION),
            [id_column(id)],
        )))
        .one(&self.db)
        .await?
        .map(NotificationRow::into_notification)
        .transpose()
    }

    async fn pending_notifications(&self) -> Result<Vec<Notification>, AlertStoreError> {
        NotificationRow::find_by_statement(self.bound(statement(
            notifications_sql(SELECT_PENDING),
            [NotificationStatus::Pending.as_str().into()],
        )))
        .all(&self.db)
        .await?
        .into_iter()
        .map(NotificationRow::into_notification)
        .collect()
    }

    async fn record_attempt(
        &self,
        id: Uuid,
        attempted: &Attempted,
    ) -> Result<Option<Notification>, AlertStoreError> {
        let transaction = self.db.begin().await?;
        let now = Self::now(&transaction).await?;

        let held = NotificationRow::find_by_statement(self.bound(statement(
            notifications_sql(SELECT_NOTIFICATION_HELD),
            [id_column(id)],
        )))
        .one(&transaction)
        .await?
        .map(NotificationRow::into_notification)
        .transpose()?;
        let Some(current) = held.filter(|held| held.status == NotificationStatus::Pending) else {
            transaction.rollback().await?;
            return Ok(None);
        };

        let columns = attempt_columns(attempted);
        transaction
            .execute_raw(self.bound(statement(
                RECORD_ATTEMPT.to_owned(),
                [
                    columns.status.as_str().into(),
                    columns.last_error.into(),
                    columns.provider_receipt.into(),
                    stamp(now),
                    id_column(current.id),
                    NotificationStatus::Pending.as_str().into(),
                ],
            )))
            .await?;

        let updated = NotificationRow::find_by_statement(self.bound(statement(
            notifications_sql(SELECT_NOTIFICATION),
            [id_column(id)],
        )))
        .one(&transaction)
        .await?
        .map(NotificationRow::into_notification)
        .transpose()?;
        transaction.commit().await?;

        Ok(updated)
    }
}

impl fmt::Debug for MariaAlerts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MariaAlerts")
            .field(
                "notifications_kept_per_rule",
                &self.notifications_kept_per_rule,
            )
            .field("tenant", &self.tenant)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, FromQueryResult)]
struct RuleRow {
    id: String,
    name: String,
    metric: String,
    rule_condition: String,
    context_columns: Option<String>,
    range_code: Option<String>,
    interval_secs: u32,
    destination: String,
    enabled: bool,
    revision: u32,
    last_evaluated_at: Option<NaiveDateTime>,
    last_outcome: Option<String>,
    last_reason: Option<String>,
    last_witness: Option<String>,
    last_valid_breached: Option<bool>,
    breached_since: Option<NaiveDateTime>,
    created_by: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

const UNREADABLE_SHOWN_CHARS: usize = 200;

fn unreadable(value: &str) -> AlertStoreError {
    AlertStoreError::UnreadableRow(value.chars().take(UNREADABLE_SHOWN_CHARS).collect())
}

fn parse_id(value: &str) -> Result<Uuid, AlertStoreError> {
    Uuid::parse_str(value).map_err(|_| unreadable(value))
}

fn parse_condition(stored: &str) -> Result<Condition, AlertStoreError> {
    Condition::from_stored(stored).ok_or_else(|| unreadable(stored))
}

fn context_columns_stored(columns: &[String]) -> String {
    serde_json::Value::from(columns.to_vec()).to_string()
}

fn parse_context_columns(stored: Option<&str>) -> Result<Vec<String>, AlertStoreError> {
    let Some(stored) = stored else {
        return Ok(Vec::new());
    };

    serde_json::from_str(stored).map_err(|_| unreadable(stored))
}

fn parse_witness(stored: &str) -> Result<Witness, AlertStoreError> {
    serde_json::from_str(stored)
        .ok()
        .as_ref()
        .and_then(Witness::from_json)
        .ok_or_else(|| unreadable(stored))
}

impl RuleRow {
    fn into_rule(self) -> Result<AlertRule, AlertStoreError> {
        let condition = parse_condition(&self.rule_condition)?;
        let last_outcome = match (self.last_outcome.as_deref(), self.last_reason.as_deref()) {
            (None, _) => None,
            (Some("unknown"), Some(reason)) => Some(Outcome::Unknown(
                UnknownReason::parse(reason).ok_or_else(|| unreadable(reason))?,
            )),
            (Some(word @ ("breach" | "no_breach")), _) => {
                let stored = self
                    .last_witness
                    .as_deref()
                    .ok_or_else(|| unreadable(word))?;
                Some(Outcome::Valid {
                    breached: word == "breach",
                    witness: parse_witness(stored)?,
                })
            }
            (Some(word), _) => return Err(unreadable(word)),
        };

        Ok(AlertRule {
            id: parse_id(&self.id)?,
            spec: RuleSpec {
                name: AlertName::from_row(self.name),
                metric: DefinitionId::parse(&self.metric).map_err(|_| unreadable(&self.metric))?,
                condition,
                context_columns: parse_context_columns(self.context_columns.as_deref())?,
                range: self.range_code,
                interval_secs: self.interval_secs,
                destination: self.destination,
            },
            enabled: self.enabled,
            revision: self.revision,
            state: EvaluationState {
                last_evaluated_at: self.last_evaluated_at.map(|at| at.and_utc()),
                last_outcome,
                last_valid_breached: self.last_valid_breached,
                breached_since: self.breached_since.map(|at| at.and_utc()),
            },
            created_by: self.created_by.as_deref().map(parse_id).transpose()?,
            created_at: self.created_at.and_utc(),
            updated_at: self.updated_at.and_utc(),
        })
    }
}

#[derive(Debug, FromQueryResult)]
struct NotificationRow {
    id: String,
    rule_id: String,
    rule_revision: u32,
    rule_name: String,
    metric: String,
    metric_name: Option<String>,
    rule_condition: String,
    context_columns: Option<String>,
    witness: String,
    evaluated_at: NaiveDateTime,
    destination: String,
    status: String,
    attempts: u32,
    last_error: Option<String>,
    provider_receipt: Option<String>,
    created_at: NaiveDateTime,
}

impl NotificationRow {
    fn into_notification(self) -> Result<Notification, AlertStoreError> {
        Ok(Notification {
            id: parse_id(&self.id)?,
            rule_id: parse_id(&self.rule_id)?,
            rule_revision: self.rule_revision,
            rule_name: AlertName::from_row(self.rule_name),
            metric: DefinitionId::parse(&self.metric).map_err(|_| unreadable(&self.metric))?,
            metric_name: self.metric_name,
            condition: parse_condition(&self.rule_condition)?,
            context_columns: parse_context_columns(self.context_columns.as_deref())?,
            witness: parse_witness(&self.witness)?,
            evaluated_at: self.evaluated_at.and_utc(),
            destination: self.destination,
            status: NotificationStatus::parse(&self.status)
                .ok_or_else(|| unreadable(&self.status))?,
            attempts: self.attempts,
            last_error: self.last_error,
            provider_receipt: self.provider_receipt,
            created_at: self.created_at.and_utc(),
        })
    }
}

#[derive(Debug, FromQueryResult)]
struct SummaryRow {
    id: String,
    name: String,
    metric: String,
    enabled: bool,
}

impl SummaryRow {
    fn into_summary(self) -> Result<AlertSummary, AlertStoreError> {
        Ok(AlertSummary {
            id: parse_id(&self.id)?,
            name: AlertName::from_row(self.name),
            metric: DefinitionId::parse(&self.metric).map_err(|_| unreadable(&self.metric))?,
            enabled: self.enabled,
        })
    }
}

#[derive(Debug, FromQueryResult)]
struct TotalRow {
    total: i64,
}

#[derive(Debug, FromQueryResult)]
struct TenantRow {
    tenant: String,
}

#[derive(Debug)]
pub(crate) struct MariaAlertTenants {
    db: DatabaseConnection,
}

impl MariaAlertTenants {
    pub(crate) fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl crate::v3::domain::alerts::rule::AlertTenants for MariaAlertTenants {
    async fn tenants(&self) -> Result<Vec<TenantId>, AlertStoreError> {
        let rows = TenantRow::find_by_statement(statement(
            SELECT_TENANTS.to_owned(),
            [NotificationStatus::Pending.as_str().into()],
        ))
        .all(&self.db)
        .await?;

        rows.iter()
            .map(|row| {
                parse_id(&row.tenant)
                    .ok()
                    .and_then(TenantId::new)
                    .ok_or_else(|| unreadable(&row.tenant))
            })
            .collect()
    }
}

#[derive(Debug, FromQueryResult)]
struct NowRow {
    now: NaiveDateTime,
}

#[cfg(test)]
mod tests;
