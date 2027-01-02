#[cfg(test)]
pub(crate) mod memory;

use async_trait::async_trait;
use sea_orm::{
    ConnectionTrait as _, DatabaseConnection, DbBackend, FromQueryResult, Statement,
    TransactionTrait as _,
};
use serde_json::Value;

use crate::v3::domain::access::TenantId;
use crate::v3::domain::datasets::{
    Attempt, Dataset, DatasetPage, DatasetStoreError, Datasets, Finish, Held, Lease,
    OperationToken, Owning, Refused, Replaced, Taken, Taking, finishing, taking,
};
use crate::v3::domain::definition::{DefinitionId, Page};
use crate::v3::domain::kinds::dataset::state::{DatasetState, Operation};
use crate::v3::store::{bound, like_escaped};

const SELECT_ROW: &str = "SELECT name, body, state, physical_table, operation, operation_token, lease_until, updated_at FROM datasets WHERE insight_tenant_id = {tenant} AND name = ?";
const SELECT_ROW_HELD: &str = "SELECT name, body, state, physical_table, operation, operation_token, lease_until, updated_at FROM datasets WHERE insight_tenant_id = {tenant} AND name = ? FOR UPDATE";
const SELECT_NAMES: &str =
    "SELECT name FROM datasets WHERE insight_tenant_id = {tenant} ORDER BY name";
const PAGE_ROWS: &str = "SELECT name, body, state, physical_table, operation, operation_token, lease_until, updated_at FROM datasets WHERE insight_tenant_id = {tenant} AND state = ? AND (name LIKE ? ESCAPE '\\\\' OR body LIKE ? ESCAPE '\\\\') ORDER BY name LIMIT ? OFFSET ?";
const COUNT_MATCHES: &str = "SELECT COUNT(*) AS total FROM datasets WHERE insight_tenant_id = {tenant} AND state = ? AND (name LIKE ? ESCAPE '\\\\' OR body LIKE ? ESCAPE '\\\\')";
const NOW: &str = "SELECT UTC_TIMESTAMP(6) AS now";
const CLAIM_NAME: &str = "INSERT INTO datasets (insight_tenant_id, name, body, state, operation, operation_token, lease_until, updated_at) VALUES ({tenant}, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(6))";
const TAKE_OPERATION: &str = "UPDATE datasets SET body = ?, state = ?, operation = ?, operation_token = ?, lease_until = ?, updated_at = UTC_TIMESTAMP(6) WHERE insight_tenant_id = {tenant} AND name = ?";
const TAKE_REMOVAL: &str = "UPDATE datasets SET state = ?, operation = ?, operation_token = ?, lease_until = ?, updated_at = UTC_TIMESTAMP(6) WHERE insight_tenant_id = {tenant} AND name = ?";
const RECORD_TABLE: &str = "UPDATE datasets SET physical_table = ?, updated_at = UTC_TIMESTAMP(6) WHERE insight_tenant_id = {tenant} AND name = ?";
const MARK_READY: &str = "UPDATE datasets SET state = ?, operation = NULL, operation_token = NULL, lease_until = NULL, updated_at = UTC_TIMESTAMP(6) WHERE insight_tenant_id = {tenant} AND name = ?";
const DELETE_ROW: &str = "DELETE FROM datasets WHERE insight_tenant_id = {tenant} AND name = ?";
const REPLACE_BODY: &str = "UPDATE datasets SET body = ?, updated_at = UTC_TIMESTAMP(6) WHERE insight_tenant_id = {tenant} AND name = ? AND state = ?";

pub(crate) struct MariaDatasets {
    db: DatabaseConnection,
    lease: Lease,
    tenant: TenantId,
}

impl crate::v3::store::Tenants<dyn Datasets> for MariaDatasets {
    fn of(&self, tenant: TenantId) -> std::sync::Arc<dyn Datasets> {
        std::sync::Arc::new(Self::new(self.db.clone(), self.lease, tenant))
    }
}

impl MariaDatasets {
    pub(crate) fn new(db: DatabaseConnection, lease: Lease, tenant: TenantId) -> Self {
        Self { db, lease, tenant }
    }

    fn bound(&self, statement: Statement) -> Statement {
        bound(self.tenant, statement)
    }
}

#[async_trait]
impl Datasets for MariaDatasets {
    async fn get(&self, name: &DefinitionId) -> Result<Option<Dataset>, DatasetStoreError> {
        let found = DatasetRow::find_by_statement(self.bound(Statement::from_sql_and_values(
            DbBackend::MySql,
            SELECT_ROW,
            [name.as_str().into()],
        )))
        .one(&self.db)
        .await?;

        found.map(DatasetRow::into_dataset).transpose()
    }

    async fn list(&self) -> Result<Vec<String>, DatasetStoreError> {
        let rows = NameRow::find_by_statement(self.bound(Statement::from_sql_and_values(
            DbBackend::MySql,
            SELECT_NAMES,
            [],
        )))
        .all(&self.db)
        .await?;

        Ok(rows.into_iter().map(|row| row.name).collect())
    }

    async fn page(&self, needle: &str, page: Page) -> Result<DatasetPage, DatasetStoreError> {
        let pattern = format!("%{}%", like_escaped(needle));
        let rows = DatasetRow::find_by_statement(self.bound(Statement::from_sql_and_values(
            DbBackend::MySql,
            PAGE_ROWS,
            [
                DatasetState::Ready.as_str().into(),
                pattern.clone().into(),
                pattern.clone().into(),
                page.limit().into(),
                page.offset().into(),
            ],
        )))
        .all(&self.db)
        .await?;

        let counted = TotalRow::find_by_statement(self.bound(Statement::from_sql_and_values(
            DbBackend::MySql,
            COUNT_MATCHES,
            [
                DatasetState::Ready.as_str().into(),
                pattern.clone().into(),
                pattern.into(),
            ],
        )))
        .one(&self.db)
        .await?;

        let datasets = rows
            .into_iter()
            .map(DatasetRow::into_dataset)
            .collect::<Result<_, _>>()?;

        Ok(DatasetPage {
            datasets,
            total: counted.map_or(0, |row| u64::try_from(row.total).unwrap_or(0)),
        })
    }

    async fn take_create(
        &self,
        name: &DefinitionId,
        declaration: &Value,
    ) -> Result<Taken, DatasetStoreError> {
        self.take(name, Operation::Create, Some(declaration)).await
    }

    async fn take_remove(&self, name: &DefinitionId) -> Result<Attempt, DatasetStoreError> {
        match self.take(name, Operation::Remove, None).await? {
            Taken::Attempt(attempt) => Ok(attempt),
            Taken::Stands => Err(Refused::Gone.into()),
        }
    }

    async fn replace(
        &self,
        name: &DefinitionId,
        declaration: &Value,
    ) -> Result<Replaced, DatasetStoreError> {
        let replaced = self
            .db
            .execute_raw(self.bound(Statement::from_sql_and_values(
                DbBackend::MySql,
                REPLACE_BODY,
                [
                    serde_json::to_string(declaration)?.into(),
                    name.as_str().into(),
                    DatasetState::Ready.as_str().into(),
                ],
            )))
            .await?;

        if replaced.rows_affected() == 0 {
            return Ok(Replaced::Gone);
        }

        Ok(Replaced::Done)
    }

    async fn finish(
        &self,
        name: &DefinitionId,
        token: &OperationToken,
        finish: Finish,
    ) -> Result<Owning, DatasetStoreError> {
        let transaction = self.db.begin().await?;

        let held = held_row(&transaction, self.tenant, name).await?;
        if finishing(held.as_ref(), token) == Owning::Lost {
            return Ok(Owning::Lost);
        }

        let statement = match finish {
            Finish::Provisioned(table) => Statement::from_sql_and_values(
                DbBackend::MySql,
                RECORD_TABLE,
                [table.into(), name.as_str().into()],
            ),
            Finish::Ready => Statement::from_sql_and_values(
                DbBackend::MySql,
                MARK_READY,
                [DatasetState::Ready.as_str().into(), name.as_str().into()],
            ),
            Finish::Removed => {
                Statement::from_sql_and_values(DbBackend::MySql, DELETE_ROW, [name.as_str().into()])
            }
        };

        transaction.execute_raw(self.bound(statement)).await?;
        transaction.commit().await?;

        Ok(Owning::Held)
    }
}

impl MariaDatasets {
    async fn take(
        &self,
        name: &DefinitionId,
        operation: Operation,
        declaration: Option<&Value>,
    ) -> Result<Taken, DatasetStoreError> {
        let transaction = self.db.begin().await?;

        let now =
            NowRow::find_by_statement(Statement::from_sql_and_values(DbBackend::MySql, NOW, []))
                .one(&transaction)
                .await?
                .ok_or_else(|| sea_orm::DbErr::Custom("the store has no clock".to_owned()))?
                .now
                .and_utc();

        let held = held_row(&transaction, self.tenant, name).await?;

        let token = OperationToken::mint();
        let until = self.lease.until(now);
        let table = held.as_ref().and_then(|held| held.physical_table.clone());

        match taking(held.as_ref(), operation, now) {
            Taking::Refuse(refusal) => return Err(refusal.into()),
            Taking::Gone => return Err(Refused::Gone.into()),
            Taking::Stands => {
                transaction.rollback().await?;

                return Ok(Taken::Stands);
            }
            Taking::Claim => {
                let body =
                    declaration.map_or_else(|| Ok(String::from("{}")), serde_json::to_string)?;
                transaction
                    .execute_raw(self.bound(Statement::from_sql_and_values(
                        DbBackend::MySql,
                        CLAIM_NAME,
                        [
                            name.as_str().into(),
                            body.into(),
                            DatasetState::Claimed.as_str().into(),
                            operation.as_str().into(),
                            token.as_str().into(),
                            until.naive_utc().into(),
                        ],
                    )))
                    .await
                    .map_err(taken_or)?;
            }
            Taking::Take(state) => {
                let statement = match declaration {
                    Some(declaration) => Statement::from_sql_and_values(
                        DbBackend::MySql,
                        TAKE_OPERATION,
                        [
                            serde_json::to_string(declaration)?.into(),
                            state.as_str().into(),
                            operation.as_str().into(),
                            token.as_str().into(),
                            until.naive_utc().into(),
                            name.as_str().into(),
                        ],
                    ),
                    None => Statement::from_sql_and_values(
                        DbBackend::MySql,
                        TAKE_REMOVAL,
                        [
                            state.as_str().into(),
                            operation.as_str().into(),
                            token.as_str().into(),
                            until.naive_utc().into(),
                            name.as_str().into(),
                        ],
                    ),
                };
                transaction.execute_raw(self.bound(statement)).await?;
            }
        }

        transaction.commit().await?;

        Ok(Taken::Attempt(Attempt { token, table }))
    }
}

async fn held_row(
    transaction: &sea_orm::DatabaseTransaction,
    tenant: TenantId,
    name: &DefinitionId,
) -> Result<Option<Dataset>, DatasetStoreError> {
    DatasetRow::find_by_statement(bound(
        tenant,
        Statement::from_sql_and_values(DbBackend::MySql, SELECT_ROW_HELD, [name.as_str().into()]),
    ))
    .one(transaction)
    .await?
    .map(DatasetRow::into_dataset)
    .transpose()
}

fn taken_or(error: sea_orm::DbErr) -> DatasetStoreError {
    match error.sql_err() {
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => {
            Refused::Busy(Operation::Create).into()
        }
        _ => DatasetStoreError::Database(error),
    }
}

impl std::fmt::Debug for MariaDatasets {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MariaDatasets")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, FromQueryResult)]
struct DatasetRow {
    name: String,
    body: String,
    state: String,
    physical_table: Option<String>,
    operation: Option<String>,
    operation_token: Option<String>,
    lease_until: Option<chrono::NaiveDateTime>,
    updated_at: chrono::NaiveDateTime,
}

impl DatasetRow {
    fn into_dataset(self) -> Result<Dataset, DatasetStoreError> {
        let state = DatasetState::parse(&self.state)
            .ok_or_else(|| DatasetStoreError::UnreadableRow(self.state.clone()))?;
        let name = DefinitionId::parse(&self.name)
            .map_err(|_| DatasetStoreError::UnreadableRow(self.name.clone()))?;

        let held = match (self.operation, self.operation_token, self.lease_until) {
            (Some(operation), Some(token), Some(until)) => Some(Held {
                operation: Operation::parse(&operation)
                    .ok_or(DatasetStoreError::UnreadableRow(operation))?,
                token: OperationToken::from_row(token),
                until: until.and_utc(),
            }),
            _ => None,
        };

        Ok(Dataset {
            name,
            declaration: serde_json::from_str(&self.body)?,
            state,
            physical_table: self.physical_table,
            held,
            updated_at: self.updated_at.and_utc(),
        })
    }
}

#[derive(Debug, FromQueryResult)]
struct NameRow {
    name: String,
}

#[derive(Debug, FromQueryResult)]
struct TotalRow {
    total: i64,
}

#[derive(Debug, FromQueryResult)]
struct NowRow {
    now: chrono::NaiveDateTime,
}

#[cfg(test)]
mod tests;
