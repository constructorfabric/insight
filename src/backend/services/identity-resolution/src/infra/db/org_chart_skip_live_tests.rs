use sea_orm::{ConnectionTrait, DbBackend, Statement};
use uuid::Uuid;

use super::test_fixture::{FIXTURE_REASON, Fixture, SOURCE_TYPE, bytes, fixture_or_skip};
use super::{resolution_repo, seed_repo};
use crate::domain::resolution::BindingRow;
use crate::domain::seed::SourceAccountKey;
use crate::domain::seed_service::OrgChartRefresh;

type TestResult = anyhow::Result<()>;

async fn seed(f: &Fixture, seed_author: Uuid) -> anyhow::Result<OrgChartRefresh> {
    let lock = f.seed_lock().await?;
    let counts =
        seed_repo::apply(&f.db, &lock, &f.service_ctx()?, seed_author, &[], &[], None).await;
    lock.release().await;
    Ok(counts?.org_chart)
}

async fn org_chart_children(f: &Fixture) -> anyhow::Result<Vec<Uuid>> {
    let rows =
        f.db.query_all_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            "SELECT child_person_id FROM org_chart
             WHERE insight_tenant_id = ? ORDER BY child_person_id",
            [bytes(f.tenant)],
        ))
        .await?;
    rows.iter()
        .map(|row| {
            let child: Vec<u8> = row.try_get("", "child_person_id")?;
            Ok(Uuid::from_slice(&child)?)
        })
        .collect()
}

async fn report_under_manager(f: &Fixture) -> anyhow::Result<()> {
    f.person("manager@org-chart-skip.test").await?;
    let report = f.person("report@org-chart-skip.test").await?;
    f.observed(report, "parent_email", "manager@org-chart-skip.test")
        .await
}

#[tokio::test]
async fn a_seed_skips_the_rebuild_when_no_persons_row_changed() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    report_under_manager(&f).await?;
    let seed_author = Uuid::now_v7();

    let first = seed(&f, seed_author).await?;
    let chart_after_first = org_chart_children(&f).await?;
    let second = seed(&f, seed_author).await?;

    assert_eq!(first, OrgChartRefresh::Rebuilt { rows: 2 });
    assert_eq!(second, OrgChartRefresh::Skipped);
    assert_eq!(
        org_chart_children(&f).await?,
        chart_after_first,
        "a skipped rebuild must keep the org_chart rows"
    );
    Ok(())
}

#[tokio::test]
async fn an_operator_binding_written_between_seeds_rebuilds_the_org_chart() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    report_under_manager(&f).await?;
    let seed_author = Uuid::now_v7();
    seed(&f, seed_author).await?;
    let bound = Uuid::now_v7();

    resolution_repo::append_bindings(
        &f.db,
        &f.service_ctx()?,
        &[BindingRow {
            account: SourceAccountKey {
                source_type: SOURCE_TYPE.to_owned(),
                source_id: f.source_id,
                account_id: format!("acct-{}", bound.simple()),
            },
            person_id: bound,
            author_person_id: Uuid::now_v7(),
            reason: FIXTURE_REASON.to_owned(),
            created_at: chrono::Utc::now().naive_utc(),
        }],
    )
    .await?;
    let after_binding = seed(&f, seed_author).await?;

    assert_eq!(after_binding, OrgChartRefresh::Rebuilt { rows: 3 });
    assert!(
        org_chart_children(&f).await?.contains(&bound),
        "the person the operator bound must appear in the org_chart"
    );
    Ok(())
}

#[tokio::test]
async fn a_write_in_another_tenant_does_not_rebuild_this_tenant() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let other = f.in_another_tenant();
    report_under_manager(&f).await?;
    let seed_author = Uuid::now_v7();
    seed(&f, seed_author).await?;

    other.person("elsewhere@org-chart-skip.test").await?;
    let other_first = seed(&other, seed_author).await?;
    let ours_after_foreign_write = seed(&f, seed_author).await?;

    assert_eq!(other_first, OrgChartRefresh::Rebuilt { rows: 1 });
    assert_eq!(
        ours_after_foreign_write,
        OrgChartRefresh::Skipped,
        "rows of another tenant must not count as a change in this tenant"
    );
    assert_eq!(
        org_chart_children(&f).await?.len(),
        2,
        "the rebuild of another tenant must not touch this tenant's org_chart"
    );
    Ok(())
}

#[tokio::test]
async fn a_changed_rebuild_query_or_seed_author_rebuilds_unchanged_persons() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    report_under_manager(&f).await?;
    let seed_author = Uuid::now_v7();
    seed(&f, seed_author).await?;

    f.db.execute_raw(Statement::from_sql_and_values(
        DbBackend::MySql,
        "UPDATE org_chart_watermark SET rebuild_sha256 = SHA2('an older rebuild query', 256)
         WHERE insight_tenant_id = ?",
        [bytes(f.tenant)],
    ))
    .await?;
    let after_release = seed(&f, seed_author).await?;
    let new_author = seed(&f, Uuid::now_v7()).await?;

    assert_eq!(
        after_release,
        OrgChartRefresh::Rebuilt { rows: 2 },
        "a watermark from another rebuild query must not skip"
    );
    assert_eq!(
        new_author,
        OrgChartRefresh::Rebuilt { rows: 2 },
        "a watermark from another seed author must not skip"
    );
    Ok(())
}

#[tokio::test]
async fn a_seed_refuses_to_apply_under_the_lock_of_another_tenant() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let other = f.in_another_tenant();
    report_under_manager(&f).await?;
    let foreign_lock = other.seed_lock().await?;

    let refused = seed_repo::apply(
        &f.db,
        &foreign_lock,
        &f.service_ctx()?,
        Uuid::now_v7(),
        &[],
        &[],
        None,
    )
    .await;
    foreign_lock.release().await;

    assert!(
        refused.is_err(),
        "a lock of another tenant must not guard this seed"
    );
    assert!(
        org_chart_children(&f).await?.is_empty(),
        "a refused seed must not write the org_chart"
    );
    Ok(())
}
