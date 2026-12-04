use sea_orm::prelude::DateTime;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, Value};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::tenant_scope::tenant_of;
use crate::config::VisibilityPolicy;

use super::sql_named::{bind_named, named_list};

#[derive(Debug, Clone)]
pub struct SubchartFlatNode {
    pub person_id: Uuid,
    pub parent_person_id: Option<Uuid>,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub job_title: Option<String>,
    pub status: Option<String>,
}

fn row_to_flat(r: &sea_orm::QueryResult) -> anyhow::Result<SubchartFlatNode> {
    let person: Vec<u8> = r.try_get("", "person_id")?;
    let parent: Option<Vec<u8>> = r.try_get("", "parent_person_id")?;
    Ok(SubchartFlatNode {
        person_id: Uuid::from_slice(&person)?,
        parent_person_id: parent.map(|b| Uuid::from_slice(&b)).transpose()?,
        email: r.try_get("", "email")?,
        display_name: r.try_get("", "display_name")?,
        job_title: r.try_get("", "job_title")?,
        status: r.try_get("", "status")?,
    })
}

/// A `LIMIT 1` probe, not `SELECT EXISTS`, for the decode reason `roles_repo::has_active_role` gives.
pub async fn is_target_in_visible_set(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    viewer_person_id: Uuid,
    target_person_id: Uuid,
    org_source_type: &str,
    valid_at: Option<DateTime>,
    policy: VisibilityPolicy,
) -> anyhow::Result<bool> {
    const SQL: &str = r"
        WITH RECURSIVE visible_set (person_id) AS (
            SELECT @viewer_person_id
            UNION
            SELECT viewed_person_id
            FROM visibility
            WHERE insight_tenant_id = @tenant_id
              AND viewer_person_id  = @viewer_person_id
              AND viewed_person_id  IS NOT NULL
              AND valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
              AND (valid_to IS NULL OR valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
            UNION
            -- SAFETY: scoped to the tenant's persons, not to the id asked
            -- about — an unscoped arm confirms any UUID a caller can type.
            SELECT person_id
            FROM persons
            WHERE insight_tenant_id = @tenant_id
              AND person_id         = @target_person_id
              AND (@flat_tenant OR EXISTS (
                  SELECT 1 FROM visibility
                  WHERE insight_tenant_id = @tenant_id
                    AND viewer_person_id  = @viewer_person_id
                    AND viewed_person_id  IS NULL
                    AND valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
                    AND (valid_to IS NULL OR valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
              ))
            UNION
            SELECT oc.child_person_id
            FROM visible_set vs
            JOIN org_chart oc
              ON  oc.parent_person_id    = vs.person_id
              AND oc.insight_tenant_id   = @tenant_id
              AND oc.insight_source_type = @org_source_type
              AND oc.valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
              AND (oc.valid_to IS NULL OR oc.valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
        )
        SELECT 1 FROM visible_set WHERE person_id = @target_person_id LIMIT 1
    ";

    let tenant_id = tenant_of(ctx)?;
    let (sql, values) = bind_named(
        SQL,
        &[
            ("viewer_person_id", bytes(viewer_person_id)),
            ("tenant_id", tenant_id.into()),
            ("valid_at", valid_at.into()),
            ("target_person_id", bytes(target_person_id)),
            ("org_source_type", org_source_type.into()),
            ("flat_tenant", policy.is_flat().into()),
        ],
    )?;

    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            &sql,
            values,
        ))
        .await?;
    Ok(row.is_some())
}

pub async fn has_wildcard_grant(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    viewer_person_id: Uuid,
) -> anyhow::Result<bool> {
    const SQL: &str = r"
        SELECT 1
        FROM visibility
        WHERE insight_tenant_id = ?
          AND viewer_person_id  = ?
          AND viewed_person_id  IS NULL
          AND valid_from <= UTC_TIMESTAMP(6)
          AND (valid_to IS NULL OR valid_to > UTC_TIMESTAMP(6))
        LIMIT 1
    ";

    let tenant_id = tenant_of(ctx)?;
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [tenant_id.into(), bytes(viewer_person_id)],
    );

    Ok(db.query_one_raw(stmt).await?.is_some())
}

pub async fn visible_targets(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    viewer_person_id: Uuid,
    candidates: &[Uuid],
    org_source_type: &str,
    policy: VisibilityPolicy,
) -> anyhow::Result<Vec<Uuid>> {
    const SQL: &str = r"
        WITH RECURSIVE visible_set (person_id) AS (
            SELECT @viewer_person_id
            UNION
            SELECT viewed_person_id
            FROM visibility
            WHERE insight_tenant_id = @tenant_id
              AND viewer_person_id  = @viewer_person_id
              AND viewed_person_id  IS NOT NULL
              AND valid_from <= UTC_TIMESTAMP(6)
              AND (valid_to IS NULL OR valid_to > UTC_TIMESTAMP(6))
            UNION
            SELECT DISTINCT person_id
            FROM persons
            WHERE insight_tenant_id = @tenant_id
              AND (@flat_tenant OR EXISTS (
                  SELECT 1 FROM visibility
                  WHERE insight_tenant_id = @tenant_id
                    AND viewer_person_id  = @viewer_person_id
                    AND viewed_person_id  IS NULL
                    AND valid_from <= UTC_TIMESTAMP(6)
                    AND (valid_to IS NULL OR valid_to > UTC_TIMESTAMP(6))
              ))
            UNION
            SELECT oc.child_person_id
            FROM visible_set vs
            JOIN org_chart oc
              ON  oc.parent_person_id    = vs.person_id
              AND oc.insight_tenant_id   = @tenant_id
              AND oc.insight_source_type = @org_source_type
              AND oc.valid_from <= UTC_TIMESTAMP(6)
              AND (oc.valid_to IS NULL OR oc.valid_to > UTC_TIMESTAMP(6))
        )
        SELECT person_id FROM visible_set WHERE person_id IN (@candidates)
    ";

    let tenant_id = tenant_of(ctx)?;
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    let (list, mut params) = named_list("candidate", candidates.iter().copied().map(bytes));
    params.extend([
        ("viewer_person_id".to_owned(), bytes(viewer_person_id)),
        ("tenant_id".to_owned(), tenant_id.into()),
        ("org_source_type".to_owned(), org_source_type.into()),
        ("flat_tenant".to_owned(), policy.is_flat().into()),
    ]);

    let (sql, values) = bind_named(&SQL.replace("@candidates", &list), &params)?;

    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            &sql,
            values,
        ))
        .await?;

    rows.iter()
        .map(|r| {
            let person_id: Vec<u8> = r.try_get("", "person_id")?;
            Ok(Uuid::from_slice(&person_id)?)
        })
        .collect()
}

/// `max_depth = None` is bounded only by MariaDB's `cte_max_recursion_depth`.
pub async fn get_subchart_flat(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    root_person_id: Uuid,
    source_type: &str,
    max_depth: Option<i32>,
    valid_at: Option<DateTime>,
) -> anyhow::Result<Vec<SubchartFlatNode>> {
    const SQL: &str = r"
        WITH RECURSIVE
        subtree (person_id, parent_person_id, depth) AS (
            SELECT @root_person_id, CAST(NULL AS BINARY(16)), 0
            UNION ALL
            SELECT oc.child_person_id, oc.parent_person_id, s.depth + 1
            FROM subtree s
            JOIN org_chart oc
              ON  oc.insight_tenant_id   = @tenant_id
              AND oc.parent_person_id    = s.person_id
              AND oc.insight_source_type = @source_type
              AND oc.valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
              AND (oc.valid_to IS NULL OR oc.valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
            WHERE @max_depth IS NULL OR s.depth < @max_depth
        ),
        latest_obs AS (
            SELECT
                p.person_id,
                p.value_type,
                COALESCE(p.value_id, p.value_full_text) AS value_,
                ROW_NUMBER() OVER (
                    PARTITION BY p.person_id, p.value_type
                    ORDER BY p.created_at DESC
                ) AS rn
            FROM persons p
            WHERE p.insight_tenant_id = @tenant_id
              AND p.person_id IN (SELECT person_id FROM subtree)
              AND p.value_type IN ('email', 'display_name', 'job_title', 'status')
              AND p.created_at <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
        )
        SELECT
            s.person_id,
            s.parent_person_id,
            s.depth,
            MAX(CASE WHEN l.value_type = 'email'        THEN l.value_ END) AS email,
            MAX(CASE WHEN l.value_type = 'display_name' THEN l.value_ END) AS display_name,
            MAX(CASE WHEN l.value_type = 'job_title'    THEN l.value_ END) AS job_title,
            MAX(CASE WHEN l.value_type = 'status'       THEN l.value_ END) AS status
        FROM subtree s
        LEFT JOIN latest_obs l
          ON l.person_id = s.person_id AND l.rn = 1
        GROUP BY s.person_id, s.parent_person_id, s.depth
        ORDER BY s.depth, s.person_id
    ";

    let tenant_id = tenant_of(ctx)?;
    let (sql, values) = bind_named(
        SQL,
        &[
            ("root_person_id", bytes(root_person_id)),
            ("tenant_id", tenant_id.into()),
            ("source_type", source_type.into()),
            ("valid_at", valid_at.into()),
            ("max_depth", max_depth.into()),
        ],
    )?;

    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            &sql,
            values,
        ))
        .await?;
    rows.iter().map(row_to_flat).collect()
}

#[expect(clippy::too_many_lines)] // one verbatim multi-CTE SQL const dominates
pub async fn get_forest_flat(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    viewer_person_id: Uuid,
    source_type: &str,
    max_depth: Option<i32>,
    valid_at: Option<DateTime>,
    policy: VisibilityPolicy,
) -> anyhow::Result<Vec<SubchartFlatNode>> {
    const SQL: &str = r"
        WITH RECURSIVE
        visible_set (person_id) AS (
            SELECT @viewer_person_id
            UNION
            SELECT viewed_person_id
            FROM visibility
            WHERE insight_tenant_id = @tenant_id
              AND viewer_person_id  = @viewer_person_id
              AND viewed_person_id  IS NOT NULL
              AND valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
              AND (valid_to IS NULL OR valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
            UNION
            SELECT DISTINCT person_id FROM persons
            WHERE insight_tenant_id = @tenant_id
              AND (@flat_tenant OR EXISTS (
                  SELECT 1 FROM visibility
                  WHERE insight_tenant_id = @tenant_id
                    AND viewer_person_id  = @viewer_person_id
                    AND viewed_person_id  IS NULL
                    AND valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
                    AND (valid_to IS NULL OR valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
              ))
            UNION
            SELECT oc.child_person_id
            FROM visible_set vs
            JOIN org_chart oc
              ON  oc.parent_person_id    = vs.person_id
              AND oc.insight_tenant_id   = @tenant_id
              AND oc.insight_source_type = @source_type
              AND oc.valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
              AND (oc.valid_to IS NULL OR oc.valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
        ),
        in_source AS (
            SELECT DISTINCT vs.person_id
            FROM visible_set vs
            JOIN org_chart oc
              ON  oc.child_person_id     = vs.person_id
              AND oc.insight_tenant_id   = @tenant_id
              AND oc.insight_source_type = @source_type
              AND oc.valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
              AND (oc.valid_to IS NULL OR oc.valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
        ),
        roots AS (
            SELECT DISTINCT i.person_id
            FROM in_source i
            JOIN org_chart oc
              ON  oc.child_person_id     = i.person_id
              AND oc.insight_tenant_id   = @tenant_id
              AND oc.insight_source_type = @source_type
              AND oc.valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
              AND (oc.valid_to IS NULL OR oc.valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
            WHERE (oc.parent_person_id IS NULL
                OR NOT EXISTS (
                    SELECT 1 FROM in_source i2
                    WHERE i2.person_id = oc.parent_person_id
                ))
              AND EXISTS (
                  SELECT 1 FROM org_chart c2
                  WHERE c2.parent_person_id    = i.person_id
                    AND c2.insight_tenant_id   = @tenant_id
                    AND c2.insight_source_type = @source_type
                    AND c2.valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
                    AND (c2.valid_to IS NULL OR c2.valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
              )
        ),
        subtree (person_id, parent_person_id, depth) AS (
            SELECT person_id, CAST(NULL AS BINARY(16)), 0 FROM roots
            UNION ALL
            SELECT oc.child_person_id, oc.parent_person_id, s.depth + 1
            FROM subtree s
            JOIN org_chart oc
              ON  oc.parent_person_id    = s.person_id
              AND oc.insight_tenant_id   = @tenant_id
              AND oc.insight_source_type = @source_type
              AND oc.valid_from <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
              AND (oc.valid_to IS NULL OR oc.valid_to > COALESCE(@valid_at, UTC_TIMESTAMP(6)))
            WHERE @max_depth IS NULL OR s.depth < @max_depth
        ),
        latest_obs AS (
            SELECT
                p.person_id,
                p.value_type,
                COALESCE(p.value_id, p.value_full_text) AS value_,
                ROW_NUMBER() OVER (
                    PARTITION BY p.person_id, p.value_type
                    ORDER BY p.created_at DESC
                ) AS rn
            FROM persons p
            WHERE p.insight_tenant_id = @tenant_id
              AND p.person_id IN (SELECT person_id FROM subtree)
              AND p.value_type IN ('email', 'display_name', 'job_title', 'status')
              AND p.created_at <= COALESCE(@valid_at, UTC_TIMESTAMP(6))
        )
        SELECT
            s.person_id,
            s.parent_person_id,
            s.depth,
            MAX(CASE WHEN l.value_type = 'email'        THEN l.value_ END) AS email,
            MAX(CASE WHEN l.value_type = 'display_name' THEN l.value_ END) AS display_name,
            MAX(CASE WHEN l.value_type = 'job_title'    THEN l.value_ END) AS job_title,
            MAX(CASE WHEN l.value_type = 'status'       THEN l.value_ END) AS status
        FROM subtree s
        LEFT JOIN latest_obs l
          ON l.person_id = s.person_id AND l.rn = 1
        GROUP BY s.person_id, s.parent_person_id, s.depth
        ORDER BY s.depth, s.person_id
    ";

    let tenant_id = tenant_of(ctx)?;
    let (sql, values) = bind_named(
        SQL,
        &[
            ("viewer_person_id", bytes(viewer_person_id)),
            ("tenant_id", tenant_id.into()),
            ("valid_at", valid_at.into()),
            ("source_type", source_type.into()),
            ("max_depth", max_depth.into()),
            ("flat_tenant", policy.is_flat().into()),
        ],
    )?;

    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            &sql,
            values,
        ))
        .await?;
    rows.iter().map(row_to_flat).collect()
}

fn bytes(id: Uuid) -> Value {
    id.as_bytes().to_vec().into()
}
