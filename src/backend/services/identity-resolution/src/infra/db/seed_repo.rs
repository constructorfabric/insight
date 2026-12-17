use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait, Value,
};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use crate::domain::people::PersonChange;
use crate::domain::roster::RosterSource;
use crate::domain::seed::{KnownBinding, SeedObservationRow, SourceAccountKey};
use crate::domain::seed_service::{ApplyCounts, OrgChartRefresh, SeedStore};
use crate::infra::db::lock_retry::{self, RetryPolicy};
use crate::infra::db::tenant_scope::{Tenant, tenant_of};
use crate::infra::db::{SeedLockGuard, people_repo, resolution_repo, sql_named::bind_named};
use crate::infra::metrics::{self, DbQuery};

const APPLY_RETRY: RetryPolicy = RetryPolicy {
    attempts: 3,
    backoff: Duration::from_millis(200),
};

pub struct MariaDbSeedStore<'a> {
    db: &'a DatabaseConnection,
    lock: &'a SeedLockGuard,
}

impl<'a> MariaDbSeedStore<'a> {
    #[must_use]
    pub fn new(db: &'a DatabaseConnection, lock: &'a SeedLockGuard) -> Self {
        Self { db, lock }
    }
}

#[async_trait]
impl SeedStore for MariaDbSeedStore<'_> {
    async fn known_account_bindings(
        &self,
        ctx: &SecurityContext,
    ) -> anyhow::Result<HashMap<SourceAccountKey, KnownBinding>> {
        let started = std::time::Instant::now();
        let result = known_account_bindings(self.db, ctx).await;
        metrics::record_db_query(DbQuery::KnownAccountBindings, started.elapsed());
        result
    }

    async fn roster_employee_ids(
        &self,
        ctx: &SecurityContext,
        roster: &RosterSource,
    ) -> anyhow::Result<Vec<(String, Uuid)>> {
        let started = std::time::Instant::now();
        let result = roster_employee_ids(self.db, ctx, roster.name()).await;
        metrics::record_db_query(DbQuery::RosterEmployeeIds, started.elapsed());
        result
    }

    async fn journal_emails(&self, ctx: &SecurityContext) -> anyhow::Result<Vec<(String, Uuid)>> {
        let started = std::time::Instant::now();
        let result = journal_emails(self.db, ctx).await;
        metrics::record_db_query(DbQuery::JournalEmails, started.elapsed());
        result
    }

    async fn apply(
        &self,
        ctx: &SecurityContext,
        author_person_id: Uuid,
        rows: &[SeedObservationRow],
        people: &[PersonChange],
        retained_people: Option<&std::collections::HashSet<Uuid>>,
    ) -> anyhow::Result<ApplyCounts> {
        let started = std::time::Instant::now();
        let result = apply(
            self.db,
            self.lock,
            ctx,
            author_person_id,
            rows,
            people,
            retained_people,
        )
        .await;
        metrics::record_db_query(DbQuery::Apply, started.elapsed());
        result
    }
}

pub async fn distinct_tenants(db: &DatabaseConnection, cap: u64) -> anyhow::Result<Vec<Uuid>> {
    const SQL: &str = "SELECT DISTINCT insight_tenant_id FROM persons LIMIT ?";
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            SQL,
            [cap.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            let id: Vec<u8> = r.try_get("", "insight_tenant_id")?;
            Ok(Uuid::from_slice(&id)?)
        })
        .collect()
}

/// A tenant `persons` holds while it holds nothing under `tenant_id`, if any:
/// the seed's wrong-tenant guard. Other tenants beside `tenant_id` are not
/// reported. Two probes on `idx_tenant_person`.
///
/// # Errors
///
/// Returns an error if the query fails.
pub async fn other_tenant_only(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
) -> anyhow::Result<Option<Uuid>> {
    const SQL: &str = "SELECT insight_tenant_id FROM persons WHERE insight_tenant_id <> ? \
                       AND NOT EXISTS (SELECT 1 FROM persons WHERE insight_tenant_id = ?) LIMIT 1";

    let tenant_id = tenant_of(ctx)?;
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            SQL,
            [
                tenant_id.as_bytes().to_vec().into(),
                tenant_id.as_bytes().to_vec().into(),
            ],
        ))
        .await?;
    row.map(|r| {
        let id: Vec<u8> = r.try_get("", "insight_tenant_id")?;
        Ok(Uuid::from_slice(&id)?)
    })
    .transpose()
}

pub async fn known_account_bindings(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
) -> anyhow::Result<HashMap<SourceAccountKey, KnownBinding>> {
    Ok(
        resolution_repo::current_bindings_in_tenant(db, ctx, resolution_repo::Ceiling::Unbounded)
            .await?
            .by_account,
    )
}

pub async fn journal_emails(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
) -> anyhow::Result<Vec<(String, Uuid)>> {
    const SQL: &str = r"
        WITH ranked AS (
            SELECT
                value_id AS email,
                person_id,
                ROW_NUMBER() OVER (
                    PARTITION BY insight_tenant_id, person_id, insight_source_type, insight_source_id, value_type
                    ORDER BY created_at DESC, id DESC
                ) AS rn
            FROM persons
            WHERE value_type = 'email'
              AND value_id IS NOT NULL
              AND value_id != ''
              AND person_id != ?
              AND insight_tenant_id = ?
        )
        SELECT email, person_id
        FROM ranked
        WHERE rn = 1
    ";

    let tenant_id = tenant_of(ctx)?;
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [
            crate::domain::resolution::EXCLUDED_PERSON
                .as_bytes()
                .to_vec()
                .into(),
            tenant_id.as_bytes().to_vec().into(),
        ],
    );
    let rows = db.query_all_raw(stmt).await?;
    let mut pairs = Vec::with_capacity(rows.len());
    for row in rows {
        let email: String = row.try_get("", "email")?;
        let person_id: Vec<u8> = row.try_get("", "person_id")?;
        pairs.push((email, Uuid::from_slice(&person_id)?));
    }
    Ok(pairs)
}

pub async fn roster_employee_ids(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    roster_source_type: &str,
) -> anyhow::Result<Vec<(String, Uuid)>> {
    const SQL: &str = r"
        WITH ranked AS (
            SELECT
                value_id AS employee_id,
                person_id,
                ROW_NUMBER() OVER (
                    PARTITION BY insight_tenant_id, person_id, insight_source_id
                    ORDER BY created_at DESC, id DESC
                ) AS rn
            FROM persons
            WHERE value_type = 'employee_id'
              AND insight_source_type = ?
              AND value_id IS NOT NULL
              AND value_id != ''
              AND insight_tenant_id = ?
        )
        SELECT employee_id, person_id
        FROM ranked
        WHERE rn = 1
    ";

    let tenant_id = tenant_of(ctx)?;
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [
            roster_source_type.into(),
            tenant_id.as_bytes().to_vec().into(),
        ],
    );

    let rows = db.query_all_raw(stmt).await?;
    let mut pairs = Vec::with_capacity(rows.len());
    for row in rows {
        let employee_id: String = row.try_get("", "employee_id")?;
        let person_id: Vec<u8> = row.try_get("", "person_id")?;
        pairs.push((employee_id, Uuid::from_slice(&person_id)?));
    }
    Ok(pairs)
}

const DELETE_ORG_CHART: &str = "DELETE FROM org_chart WHERE insight_tenant_id = ?";
const INSERT_ORG_CHART: &str = r"
        INSERT INTO org_chart
            (insight_tenant_id, insight_source_type, insight_source_id,
             child_person_id, parent_person_id,
             author_person_id, reason, valid_from, valid_to)
        WITH
        state_log AS (
            SELECT
                insight_tenant_id, insight_source_type, insight_source_id, person_id,
                created_at, id,
                CASE
                    WHEN value_full_text IN ('Inactive', 'Terminated', 'inactive', 'terminated')
                        THEN 0 ELSE 1
                END AS is_active,
                LAG(CASE
                    WHEN value_full_text IN ('Inactive', 'Terminated', 'inactive', 'terminated')
                        THEN 0 ELSE 1
                END) OVER (
                    PARTITION BY insight_tenant_id, insight_source_type, insight_source_id, person_id
                    ORDER BY created_at, id
                ) AS prev_is_active
            FROM persons
            WHERE value_type = 'status'
              AND value_full_text IS NOT NULL
              AND insight_tenant_id = @tenant_id
        ),
        state_transitions AS (
            SELECT
                insight_tenant_id, insight_source_type, insight_source_id, person_id,
                created_at, id, is_active,
                LEAD(created_at) OVER (
                    PARTITION BY insight_tenant_id, insight_source_type, insight_source_id, person_id
                    ORDER BY created_at, id
                ) AS next_transition_at
            FROM state_log
            WHERE prev_is_active IS NULL OR prev_is_active <> is_active
        ),
        active_intervals AS (
            SELECT
                insight_tenant_id, insight_source_type, insight_source_id, person_id,
                created_at         AS interval_start,
                next_transition_at AS interval_end
            FROM state_transitions
            WHERE is_active = 1
        ),
        default_active AS (
            SELECT DISTINCT
                pe.insight_tenant_id, pe.insight_source_type, pe.insight_source_id, pe.person_id,
                CAST('1970-01-01 00:00:00.000000' AS DATETIME(6)) AS interval_start,
                CAST(NULL AS DATETIME(6)) AS interval_end
            FROM persons pe
            WHERE pe.value_type = 'parent_email'
              AND pe.value_id IS NOT NULL
              AND pe.insight_tenant_id = @tenant_id
              AND NOT EXISTS (
                  SELECT 1 FROM persons s
                  WHERE s.insight_tenant_id   = pe.insight_tenant_id
                    AND s.insight_source_type = pe.insight_source_type
                    AND s.insight_source_id   = pe.insight_source_id
                    AND s.person_id           = pe.person_id
                    AND s.value_type          = 'status'
              )
        ),
        all_active AS (
            SELECT * FROM active_intervals
            UNION ALL
            SELECT * FROM default_active
        ),
        pe_periods AS (
            SELECT
                pe.insight_tenant_id, pe.insight_source_type, pe.insight_source_id,
                pe.person_id AS child_person_id,
                (SELECT p.person_id FROM persons p
                  WHERE p.insight_tenant_id = pe.insight_tenant_id
                    AND p.value_type = 'email'
                    AND p.value_id = pe.value_id
                  ORDER BY p.created_at DESC, p.id DESC
                  LIMIT 1) AS parent_person_id,
                pe.author_person_id, CAST(pe.reason AS CHAR(50)) AS reason,
                pe.created_at AS pe_from,
                LEAD(pe.created_at) OVER (
                    PARTITION BY pe.insight_tenant_id, pe.insight_source_type,
                                 pe.insight_source_id, pe.person_id
                    ORDER BY pe.created_at, pe.id
                ) AS pe_to
            FROM persons pe
            WHERE pe.value_type = 'parent_email'
              AND pe.value_id IS NOT NULL
              AND pe.insight_tenant_id = @tenant_id
        ),
        existing_edges AS (
            SELECT
                insight_tenant_id, insight_source_type, insight_source_id,
                person_id                                       AS child_person_id,
                UNHEX(REPLACE(value_id, '-', ''))               AS parent_person_id,
                author_person_id, CAST(reason AS CHAR(50))      AS reason,
                created_at                                      AS valid_from,
                LEAD(created_at) OVER (
                    PARTITION BY insight_tenant_id, insight_source_type,
                                 insight_source_id, person_id
                    ORDER BY created_at
                )                                               AS valid_to
            FROM persons
            WHERE value_type = 'parent_person_id'
              AND value_id IS NOT NULL
              AND insight_tenant_id = @tenant_id
              AND value_id REGEXP '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$'
              AND HEX(person_id) <> REPLACE(value_id, '-', '')

            UNION ALL

            SELECT
                pe.insight_tenant_id, pe.insight_source_type, pe.insight_source_id,
                pe.child_person_id,
                pe.parent_person_id                             AS parent_person_id,
                pe.author_person_id, pe.reason,
                GREATEST(pe.pe_from, ai.interval_start)         AS valid_from,
                CASE
                    WHEN pe.pe_to IS NULL AND ai.interval_end IS NULL THEN NULL
                    WHEN pe.pe_to        IS NULL                      THEN ai.interval_end
                    WHEN ai.interval_end IS NULL                      THEN pe.pe_to
                    ELSE LEAST(pe.pe_to, ai.interval_end)
                END                                             AS valid_to
            FROM pe_periods pe
            INNER JOIN all_active ai
                ON ai.insight_tenant_id   = pe.insight_tenant_id
               AND ai.insight_source_type = pe.insight_source_type
               AND ai.insight_source_id   = pe.insight_source_id
               AND ai.person_id           = pe.child_person_id
               AND ai.interval_start < COALESCE(pe.pe_to, '9999-12-31 23:59:59.999999')
               AND COALESCE(ai.interval_end, '9999-12-31 23:59:59.999999') > pe.pe_from
            WHERE pe.parent_person_id <> pe.child_person_id
              AND NOT EXISTS (
                  SELECT 1 FROM persons ppi
                  WHERE ppi.insight_tenant_id   = pe.insight_tenant_id
                    AND ppi.person_id           = pe.child_person_id
                    AND ppi.insight_source_type = pe.insight_source_type
                    AND ppi.insight_source_id   = pe.insight_source_id
                    AND ppi.value_type          = 'parent_person_id'
                    AND ppi.value_id IS NOT NULL
              )
        ),
        source_member_latest_active AS (
            SELECT
                m.insight_tenant_id, m.insight_source_type, m.insight_source_id, m.person_id,
                m.first_obs,
                latest.interval_end
            FROM (
                SELECT
                    insight_tenant_id, insight_source_type, insight_source_id, person_id,
                    MIN(created_at) AS first_obs,
                    MAX(CASE WHEN value_type = 'status' THEN 1 ELSE 0 END) AS has_status
                FROM persons
                WHERE insight_tenant_id = @tenant_id
                GROUP BY insight_tenant_id, insight_source_type, insight_source_id, person_id
            ) m
            LEFT JOIN (
                SELECT
                    insight_tenant_id, insight_source_type, insight_source_id, person_id,
                    interval_end,
                    ROW_NUMBER() OVER (
                        PARTITION BY insight_tenant_id, insight_source_type,
                                     insight_source_id, person_id
                        ORDER BY interval_start DESC,
                                 COALESCE(interval_end, '9999-12-31 23:59:59.999999') DESC
                    ) AS rn
                FROM active_intervals
            ) latest
                ON latest.insight_tenant_id   = m.insight_tenant_id
               AND latest.insight_source_type = m.insight_source_type
               AND latest.insight_source_id   = m.insight_source_id
               AND latest.person_id           = m.person_id
               AND latest.rn                  = 1
            WHERE m.has_status = 0
               OR latest.person_id IS NOT NULL
        )

        SELECT * FROM existing_edges

        UNION ALL

        SELECT
            sm.insight_tenant_id, sm.insight_source_type, sm.insight_source_id,
            sm.person_id                                    AS child_person_id,
            CAST(NULL AS BINARY(16))                        AS parent_person_id,
            @author_person_id                               AS author_person_id,
            ''                                              AS reason,
            sm.first_obs                                    AS valid_from,
            sm.interval_end                                 AS valid_to
        FROM source_member_latest_active sm
        WHERE NOT EXISTS (
              SELECT 1 FROM existing_edges e
              WHERE e.insight_tenant_id   = sm.insight_tenant_id
                AND e.insight_source_type = sm.insight_source_type
                AND e.insight_source_id   = sm.insight_source_id
                AND e.child_person_id     = sm.person_id
          )
    ";

#[derive(Debug, PartialEq, Eq)]
struct PersonsExtent {
    rows: u64,
    max_id: u64,
}

async fn persons_extent(
    txn: &DatabaseTransaction,
    tenant_bytes: &[u8],
) -> anyhow::Result<PersonsExtent> {
    const SQL: &str = "SELECT CAST(COUNT(*) AS UNSIGNED) AS persons_rows, \
                       CAST(COALESCE(MAX(id), 0) AS UNSIGNED) AS persons_max_id \
                       FROM persons WHERE insight_tenant_id = ?";

    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            SQL,
            [tenant_bytes.to_vec().into()],
        ))
        .await?
        .ok_or_else(|| anyhow::anyhow!("persons extent query returned no row"))?;
    Ok(PersonsExtent {
        rows: row.try_get("", "persons_rows")?,
        max_id: row.try_get("", "persons_max_id")?,
    })
}

fn rebuild_inputs(author_person_id: Uuid) -> String {
    format!("{DELETE_ORG_CHART}\n{INSERT_ORG_CHART}\n{author_person_id}")
}

// INVARIANT: `persons` is append-only, so an equal row count and max id mean the
// rows the last rebuild read. A seed that deletes from `persons` breaks the skip.
async fn org_chart_is_current(
    txn: &DatabaseTransaction,
    tenant_bytes: &[u8],
    extent: &PersonsExtent,
    inputs: &str,
) -> anyhow::Result<bool> {
    const SQL: &str = "SELECT 1 AS hit FROM org_chart_watermark \
                       WHERE insight_tenant_id = ? AND persons_rows = ? \
                         AND persons_max_id = ? AND rebuild_sha256 = SHA2(?, 256)";

    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            SQL,
            [
                tenant_bytes.to_vec().into(),
                extent.rows.into(),
                extent.max_id.into(),
                inputs.into(),
            ],
        ))
        .await?;
    Ok(row.is_some())
}

async fn record_watermark(
    txn: &DatabaseTransaction,
    tenant_bytes: &[u8],
    extent: &PersonsExtent,
    inputs: &str,
) -> anyhow::Result<()> {
    const SQL: &str = "INSERT INTO org_chart_watermark \
                       (insight_tenant_id, persons_rows, persons_max_id, rebuild_sha256, rebuilt_at) \
                       VALUES (?, ?, ?, SHA2(?, 256), UTC_TIMESTAMP(6)) \
                       ON DUPLICATE KEY UPDATE persons_rows = VALUES(persons_rows), \
                         persons_max_id = VALUES(persons_max_id), \
                         rebuild_sha256 = VALUES(rebuild_sha256), rebuilt_at = VALUES(rebuilt_at)";

    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [
            tenant_bytes.to_vec().into(),
            extent.rows.into(),
            extent.max_id.into(),
            inputs.into(),
        ],
    ))
    .await?;
    Ok(())
}

async fn refresh_org_chart(
    txn: &DatabaseTransaction,
    tenant_id: Tenant,
    author_person_id: Uuid,
) -> anyhow::Result<OrgChartRefresh> {
    let tenant_bytes = tenant_id.as_bytes().to_vec();
    let extent = persons_extent(txn, &tenant_bytes).await?;
    let inputs = rebuild_inputs(author_person_id);

    if org_chart_is_current(txn, &tenant_bytes, &extent, &inputs).await? {
        tracing::info!(
            persons_rows = extent.rows,
            persons_max_id = extent.max_id,
            "persons-seed apply: org_chart rebuild skipped. The persons rows of the tenant \
             did not change after the last rebuild."
        );
        return Ok(OrgChartRefresh::Skipped);
    }

    let rows = rebuild_org_chart(txn, &tenant_bytes, author_person_id).await?;
    record_watermark(txn, &tenant_bytes, &extent, &inputs).await?;
    Ok(OrgChartRefresh::Rebuilt { rows })
}

async fn tenant_has_org_chart(
    txn: &DatabaseTransaction,
    tenant_bytes: &[u8],
) -> anyhow::Result<bool> {
    const SQL: &str = "SELECT 1 AS hit FROM org_chart WHERE insight_tenant_id = ? LIMIT 1";

    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            SQL,
            [tenant_bytes.to_vec().into()],
        ))
        .await?;
    Ok(row.is_some())
}

async fn rebuild_org_chart(
    txn: &DatabaseTransaction,
    tenant_bytes: &[u8],
    author_person_id: Uuid,
) -> anyhow::Result<u64> {
    let (insert_sql, insert_values) = bind_named(
        INSERT_ORG_CHART,
        &[
            ("tenant_id", tenant_bytes.to_vec().into()),
            (
                "author_person_id",
                author_person_id.as_bytes().to_vec().into(),
            ),
        ],
    )?;

    // WORKAROUND: InnoDB gap-locks the empty range of a DELETE that matches no row, and
    // concurrent first rebuilds of other tenants then deadlock on their inserts.
    // SAFETY: the snapshot probe is sound because `apply` holds the tenant's `SeedLockGuard`.
    if tenant_has_org_chart(txn, tenant_bytes).await? {
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            DELETE_ORG_CHART,
            [tenant_bytes.to_vec().into()],
        ))
        .await?;
    }
    let org_chart = txn
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            &insert_sql,
            insert_values,
        ))
        .await?;
    let org_chart_rows_rebuilt = org_chart.rows_affected();
    tracing::info!(
        org_chart_rows_rebuilt,
        "persons-seed apply: org_chart rebuilt"
    );

    Ok(org_chart_rows_rebuilt)
}

pub async fn apply(
    db: &DatabaseConnection,
    lock: &SeedLockGuard,
    ctx: &SecurityContext,
    author_person_id: Uuid,
    rows: &[SeedObservationRow],
    people: &[PersonChange],
    retained_people: Option<&std::collections::HashSet<Uuid>>,
) -> anyhow::Result<ApplyCounts> {
    let tenant_id = tenant_of(ctx)?;
    anyhow::ensure!(
        lock.tenant() == tenant_id,
        "persons-seed apply refused: the seed lock belongs to tenant {}, the context to tenant {tenant_id}",
        lock.tenant()
    );

    lock_retry::retry_on_lock_conflict(
        "persons-seed apply",
        &APPLY_RETRY,
        resolution_repo::is_lock_conflict,
        || apply_once(db, ctx, author_person_id, rows, people, retained_people),
    )
    .await
}

async fn apply_once(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    author_person_id: Uuid,
    rows: &[SeedObservationRow],
    people: &[PersonChange],
    retained_people: Option<&std::collections::HashSet<Uuid>>,
) -> anyhow::Result<ApplyCounts> {
    const INSERT_PREFIX: &str = "INSERT IGNORE INTO persons \
        (value_type, insight_source_type, insight_source_id, insight_tenant_id, \
         value_id, value_full_text, value, person_id, author_person_id, reason, \
         created_at) VALUES ";
    const ROW_TUPLE: &str = "(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
    const INSERT_CHUNK: usize = 500; // 500 rows × 11 cols = 5500 binds (< 65535)

    let tenant_id = tenant_of(ctx)?;
    let tenant_bytes = tenant_id.as_bytes().to_vec();
    let txn = db.begin().await?;

    let mut inserted = 0u64;
    for chunk in rows.chunks(INSERT_CHUNK) {
        let values = vec![ROW_TUPLE; chunk.len()].join(", ");
        let sql = format!("{INSERT_PREFIX}{values}");
        let mut params: Vec<Value> = Vec::with_capacity(chunk.len() * 11);
        for r in chunk {
            params.push(r.value_type.clone().into());
            params.push(r.source_type.clone().into());
            params.push(r.source_id.as_bytes().to_vec().into());
            params.push(tenant_bytes.clone().into());
            params.push(r.value_id.clone().into());
            params.push(r.value_full_text.clone().into());
            params.push(r.value.clone().into());
            params.push(r.person_id.as_bytes().to_vec().into());
            params.push(r.author_person_id.as_bytes().to_vec().into());
            params.push(r.reason.clone().into());
            params.push(r.created_at.into());
        }
        let res = txn
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::MySql,
                &sql,
                params,
            ))
            .await?;
        inserted += res.rows_affected();
    }
    tracing::info!(inserted, "persons-seed apply: observations inserted");

    let people_counts = people_repo::reconcile(&txn, ctx, people, retained_people).await?;
    let org_chart = refresh_org_chart(&txn, tenant_id, author_person_id).await?;

    txn.commit().await?;
    Ok(ApplyCounts {
        observations_inserted: inserted,
        org_chart,
        people_opened: people_counts.opened,
        people_closed: people_counts.closed,
        people_unchanged: people_counts.unchanged,
    })
}
