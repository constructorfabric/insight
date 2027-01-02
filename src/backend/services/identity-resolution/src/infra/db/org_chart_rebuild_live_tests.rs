use std::collections::BTreeSet;

use sea_orm::{ConnectionTrait, DbBackend, Statement};
use uuid::Uuid;

use super::seed_repo;
use super::test_fixture::{FIXTURE_REASON, Fixture, SOURCE_TYPE, bytes, fixture_or_skip};
use crate::domain::seed_service::{ApplyCounts, OrgChartRefresh};

type TestResult = anyhow::Result<()>;

type Edge = (Uuid, Option<Uuid>, Uuid);

async fn rebuild(f: &Fixture, seed_author: Uuid) -> anyhow::Result<ApplyCounts> {
    let lock = f.seed_lock().await?;
    let counts =
        seed_repo::apply(&f.db, &lock, &f.service_ctx()?, seed_author, &[], &[], None).await;
    lock.release().await;
    counts
}

async fn current_edges(f: &Fixture) -> anyhow::Result<BTreeSet<Edge>> {
    let rows =
        f.db.query_all_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            "SELECT child_person_id, parent_person_id, author_person_id
             FROM org_chart
             WHERE insight_tenant_id = ? AND valid_to IS NULL",
            [bytes(f.tenant)],
        ))
        .await?;

    rows.iter()
        .map(|row| {
            let child: Vec<u8> = row.try_get("", "child_person_id")?;
            let parent: Option<Vec<u8>> = row.try_get("", "parent_person_id")?;
            let author: Vec<u8> = row.try_get("", "author_person_id")?;
            Ok((
                Uuid::from_slice(&child)?,
                parent.map(|raw| Uuid::from_slice(&raw)).transpose()?,
                Uuid::from_slice(&author)?,
            ))
        })
        .collect()
}

#[tokio::test]
async fn a_rebuild_links_reports_to_managers_and_roots_the_rest_as_the_seed_author() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let manager = f.person("manager@org-chart.test").await?;
    let report = f.person("report@org-chart.test").await?;
    f.observed(report, "parent_email", "manager@org-chart.test")
        .await?;
    let seed_author = Uuid::now_v7();

    let counts = rebuild(&f, seed_author).await?;

    assert_eq!(counts.org_chart, OrgChartRefresh::Rebuilt { rows: 2 });
    assert_eq!(
        current_edges(&f).await?,
        BTreeSet::from([
            (report, Some(manager), report),
            (manager, None, seed_author)
        ]),
        "the report sits under the manager its observation names, the manager is a root the seed wrote"
    );
    Ok(())
}

async fn parent_of(f: &Fixture, child: Uuid) -> anyhow::Result<Option<Uuid>> {
    let edges = current_edges(f).await?;
    let mut parents = edges
        .iter()
        .filter(|(c, _, _)| *c == child)
        .map(|(_, p, _)| *p);
    let parent = parents
        .next()
        .ok_or_else(|| anyhow::anyhow!("no org_chart row for {child}"))?;
    anyhow::ensure!(parents.next().is_none(), "two org_chart rows for {child}");
    Ok(parent)
}

#[tokio::test]
async fn a_parent_email_links_to_the_latest_holder_of_that_email() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let former = Uuid::now_v7();
    let current = Uuid::now_v7();
    f.observed_at(former, "email", "lead@org-chart.test", 100)
        .await?;
    f.observed_at(current, "email", "lead@org-chart.test", 10)
        .await?;
    let report = f.person("member@org-chart.test").await?;
    f.observed(report, "parent_email", "lead@org-chart.test")
        .await?;

    rebuild(&f, Uuid::now_v7()).await?;

    assert_eq!(
        parent_of(&f, report).await?,
        Some(current),
        "the newer email observation must win over the older one"
    );
    Ok(())
}

#[tokio::test]
async fn a_tie_on_the_email_timestamp_goes_to_the_later_observation() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let first = Uuid::now_v7();
    let second = Uuid::now_v7();
    f.db.execute_raw(Statement::from_sql_and_values(
        DbBackend::MySql,
        "INSERT INTO persons (value_type, insight_source_type, insight_source_id,
             insight_tenant_id, value_id, person_id, author_person_id, reason, created_at)
         VALUES ('email', ?, ?, ?, 'tie@org-chart.test', ?, ?, ?, '2026-01-01 00:00:00'),
                ('email', ?, ?, ?, 'tie@org-chart.test', ?, ?, ?, '2026-01-01 00:00:00')",
        [first, second].into_iter().flat_map(|person| {
            [
                SOURCE_TYPE.into(),
                bytes(f.source_id),
                bytes(f.tenant),
                bytes(person),
                bytes(person),
                FIXTURE_REASON.into(),
            ]
        }),
    ))
    .await?;
    let report = f.person("tied-report@org-chart.test").await?;
    f.observed(report, "parent_email", "tie@org-chart.test")
        .await?;

    rebuild(&f, Uuid::now_v7()).await?;

    assert_eq!(
        parent_of(&f, report).await?,
        Some(second),
        "with equal created_at, the observation with the higher id must win"
    );
    Ok(())
}

#[tokio::test]
async fn a_parent_email_never_links_to_a_holder_in_another_tenant() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let other = f.in_another_tenant();
    let own_manager = Uuid::now_v7();
    f.observed_at(own_manager, "email", "boss@org-chart.test", 100)
        .await?;
    let foreign_manager = Uuid::now_v7();
    other
        .observed_at(foreign_manager, "email", "boss@org-chart.test", 10)
        .await?;
    other.person("elsewhere@org-chart.test").await?;
    let report = f.person("worker@org-chart.test").await?;
    let orphan = f.person("orphan@org-chart.test").await?;
    f.observed(report, "parent_email", "boss@org-chart.test")
        .await?;
    f.observed(orphan, "parent_email", "elsewhere@org-chart.test")
        .await?;

    rebuild(&f, Uuid::now_v7()).await?;

    assert_eq!(
        parent_of(&f, report).await?,
        Some(own_manager),
        "a newer holder of the email in another tenant must not win"
    );
    assert_eq!(
        parent_of(&f, orphan).await?,
        None,
        "an email held only in another tenant must not resolve"
    );
    assert!(
        current_edges(&other).await?.is_empty(),
        "a rebuild must not write rows for another tenant"
    );
    Ok(())
}
