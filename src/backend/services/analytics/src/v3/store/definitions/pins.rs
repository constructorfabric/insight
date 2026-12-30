use async_trait::async_trait;
use sea_orm::{ConnectionTrait as _, DatabaseTransaction, FromQueryResult, Statement};

use super::folders::statement;
use super::visibility::dashboard_visible;
use super::{ListedRow, MariaDefinitions, TotalRow};
use crate::v3::domain::access::{Caller, TenantId};
use crate::v3::domain::definition::{DefinitionId, Listed};
use crate::v3::domain::pins::{MAX_PINS, PinError, Pins};
use crate::v3::store::{bound, seed_lock_row};

const LOCK_TABLE: &str = "pins_lock";

const LOCK_PINS: &str =
    "SELECT id FROM pins_lock WHERE insight_tenant_id = {tenant} AND id = 1 FOR UPDATE";

const PINS_OF: &str = "SELECT dashboard_pins.dashboard AS id, dashboards.name
FROM dashboard_pins JOIN dashboards ON dashboards.insight_tenant_id = {tenant}
AND dashboards.id = dashboard_pins.dashboard
WHERE dashboard_pins.insight_tenant_id = {tenant} AND dashboard_pins.person = ? AND {visible}
ORDER BY dashboard_pins.pinned_at, dashboard_pins.dashboard";

const IS_PINNED: &str = "SELECT COUNT(*) AS total FROM dashboard_pins
WHERE insight_tenant_id = {tenant} AND person = ? AND dashboard = ?";

const COUNT_PINS: &str = "SELECT COUNT(*) AS total
FROM dashboard_pins JOIN dashboards ON dashboards.insight_tenant_id = {tenant}
AND dashboards.id = dashboard_pins.dashboard
WHERE dashboard_pins.insight_tenant_id = {tenant} AND dashboard_pins.person = ? AND {visible}";

const INSERT_PIN: &str =
    "INSERT INTO dashboard_pins (insight_tenant_id, person, dashboard, pinned_at)
SELECT {tenant}, ?, dashboards.id, UTC_TIMESTAMP(6) FROM dashboards
WHERE dashboards.insight_tenant_id = {tenant} AND dashboards.id = ? AND {visible}";

const DELETE_PIN: &str = "DELETE FROM dashboard_pins
WHERE insight_tenant_id = {tenant} AND person = ? AND dashboard = ?";

async fn counted(
    transaction: &DatabaseTransaction,
    tenant: TenantId,
    sql: &str,
    values: Vec<sea_orm::Value>,
) -> Result<i64, PinError> {
    Ok(
        TotalRow::find_by_statement(bound(tenant, statement(sql, values)))
            .one(transaction)
            .await?
            .map_or(0, |row| row.total),
    )
}

fn not_found(dashboard: &DefinitionId) -> PinError {
    PinError::DashboardNotFound(dashboard.as_str().to_owned())
}

pub(super) fn visible_pins(template: &str, caller: Caller) -> Statement {
    let (visible, visible_values) = dashboard_visible(caller);
    let mut values: Vec<sea_orm::Value> = vec![caller.person.to_string().into()];
    values.extend(visible_values);

    statement(&template.replace("{visible}", &visible), values)
}

pub(super) fn insert_pin(caller: Caller, dashboard: &DefinitionId) -> Statement {
    let (visible, visible_values) = dashboard_visible(caller);
    let mut values: Vec<sea_orm::Value> =
        vec![caller.person.to_string().into(), dashboard.as_str().into()];
    values.extend(visible_values);

    statement(&INSERT_PIN.replace("{visible}", &visible), values)
}

#[async_trait]
impl Pins for MariaDefinitions {
    async fn pins_of(&self, caller: Caller) -> Result<Vec<Listed>, PinError> {
        let rows = ListedRow::find_by_statement(self.bound(visible_pins(PINS_OF, caller)))
            .all(&self.db)
            .await?;

        Ok(rows.into_iter().map(ListedRow::into_listed).collect())
    }

    async fn pin(&self, caller: Caller, dashboard: &DefinitionId) -> Result<(), PinError> {
        let person = caller.person;
        seed_lock_row(&self.db, self.tenant, LOCK_TABLE).await?;
        let transaction = crate::v3::store::begin_read_committed(&self.db).await?;
        transaction
            .query_all_raw(self.bound(statement(LOCK_PINS, Vec::new())))
            .await?;
        let pinning = vec![person.to_string().into(), dashboard.as_str().into()];
        if counted(&transaction, self.tenant, IS_PINNED, pinning).await? > 0 {
            return Ok(());
        }

        let pins = TotalRow::find_by_statement(self.bound(visible_pins(COUNT_PINS, caller)))
            .one(&transaction)
            .await?
            .map_or(0, |row| row.total);
        if usize::try_from(pins).unwrap_or(usize::MAX) >= MAX_PINS {
            return Err(PinError::TooMany);
        }

        let inserted = transaction
            .execute_raw(self.bound(insert_pin(caller, dashboard)))
            .await
            .map_err(|error| match error.sql_err() {
                Some(sea_orm::SqlErr::ForeignKeyConstraintViolation(_)) => not_found(dashboard),
                _ => error.into(),
            })?;
        if inserted.rows_affected() == 0 {
            return Err(not_found(dashboard));
        }
        transaction.commit().await?;

        Ok(())
    }

    async fn unpin(&self, caller: Caller, dashboard: &DefinitionId) -> Result<bool, PinError> {
        let removed = self
            .db
            .execute_raw(self.bound(statement(
                DELETE_PIN,
                vec![caller.person.to_string().into(), dashboard.as_str().into()],
            )))
            .await?;

        Ok(removed.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests;
