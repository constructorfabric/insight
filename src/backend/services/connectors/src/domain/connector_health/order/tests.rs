use chrono::TimeDelta;
use serde::Deserialize;

use super::{ConnectorHealth, DateTime, RESPONSE_ROW_LIMIT, Rank, Run, Utc, order, shown};
use crate::domain::connector_catalog::load;
use crate::domain::connector_health::model::SyncFact;
use crate::domain::connector_status::{Condition, Connection};

type R = Result<(), Box<dyn std::error::Error>>;

#[derive(Debug, Deserialize)]
struct ShownCase {
    name: String,
    shown: ShownState,
    checked_at: Option<DateTime<Utc>>,
    row: ShownRow,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ShownState {
    Failed,
    Synced,
    NeverSynced,
    NotConfigured,
}

#[derive(Debug, Deserialize)]
struct ShownRow {
    configured: bool,
    latest_run: Option<Run>,
    last_sync: Option<SyncFact>,
}

fn row(connector: &str) -> ConnectorHealth {
    ConnectorHealth {
        configured: true,
        ..ConnectorHealth::unrecorded(
            connector.to_owned(),
            "example-tenant".to_owned(),
            Some("main".to_owned()),
        )
    }
}

fn synced(connector: &str, status: &str, minute: i64) -> ConnectorHealth {
    ConnectorHealth {
        last_sync: Some(SyncFact {
            job_id: "1".to_owned(),
            status: status.to_owned(),
            started_at: None,
            duration_ms: None,
            records_reported: None,
        }),
        last_activity: Some(DateTime::UNIX_EPOCH + TimeDelta::minutes(minute)),
        ..row(connector)
    }
}

fn connected(row: ConnectorHealth, connection: Connection) -> ConnectorHealth {
    ConnectorHealth {
        condition: Some(Condition {
            connection,
            pause: None,
        }),
        ..row
    }
}

fn refused() -> Connection {
    Connection::Failed {
        reason: "The token is not valid.".to_owned(),
        part: None,
    }
}

fn names(rows: Vec<ConnectorHealth>) -> Result<Vec<String>, serde_json::Error> {
    Ok(order(rows, None, &load(false)?)
        .into_iter()
        .map(|row| row.connector)
        .collect())
}

#[test]
fn the_sort_reads_the_state_that_the_page_shows() -> R {
    let cases: Vec<ShownCase> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../../tests/fixtures/connector-shown-states.json"
    )))?;

    for case in cases {
        let row = ConnectorHealth {
            configured: case.row.configured,
            latest_run: case.row.latest_run,
            last_sync: case.row.last_sync,
            ..row("example")
        };
        let expected = match case.shown {
            ShownState::Failed => Rank::SyncFailed,
            ShownState::Synced => Rank::Synced,
            ShownState::NeverSynced => Rank::NeverSynced,
            ShownState::NotConfigured => Rank::NotConfigured,
        };

        assert_eq!(shown(&row, case.checked_at), expected, "{}", case.name);
    }
    Ok(())
}

#[test]
fn the_rows_that_need_an_admin_come_first() -> R {
    let gone = ConnectorHealth {
        configured: false,
        ..synced("gone", "failed", 9)
    };
    let rows = vec![
        gone,
        connected(row("new"), Connection::Checking),
        synced("older", "succeeded", 1),
        synced("newer", "cancelled", 2),
        synced("failed", "failed", 0),
        connected(row("refused"), refused()),
    ];

    assert_eq!(
        names(rows)?,
        ["refused", "failed", "newer", "older", "new", "gone"]
    );
    Ok(())
}

#[test]
fn a_bundled_connector_follows_its_main_and_gives_the_group_its_rank_and_its_activity() -> R {
    let rows = vec![
        synced("jira", "succeeded", 5),
        synced("github", "succeeded", 1),
        synced("github-directory", "succeeded", 8),
        synced("zoom-joined", "failed", 0),
        synced("zoom", "succeeded", 0),
    ];

    assert_eq!(
        names(rows)?,
        ["zoom", "zoom-joined", "github", "github-directory", "jira"]
    );
    Ok(())
}

#[test]
fn a_bundled_connector_follows_only_the_main_with_its_source_id() -> R {
    let other = ConnectorHealth {
        source_id: Some("other".to_owned()),
        ..synced("github", "succeeded", 9)
    };
    let rows = vec![
        synced("github-directory", "failed", 0),
        other,
        synced("github", "succeeded", 1),
    ];

    let ordered: Vec<(String, Option<String>)> = order(rows, None, &load(false)?)
        .into_iter()
        .map(|row| (row.connector, row.source_id))
        .collect();

    let expected = [
        ("github", "main"),
        ("github-directory", "main"),
        ("github", "other"),
    ]
    .map(|(connector, source_id)| (connector.to_owned(), Some(source_id.to_owned())));
    assert_eq!(ordered, expected);
    Ok(())
}

#[test]
fn rows_without_activity_come_last_in_their_rank_and_ties_sort_by_name() -> R {
    let unstarted = ConnectorHealth {
        last_activity: None,
        ..synced("a-pending", "pending", 0)
    };
    let rows = vec![
        unstarted,
        synced("zulu", "succeeded", 1),
        synced("alpha", "succeeded", 1),
    ];

    assert_eq!(names(rows)?, ["alpha", "zulu", "a-pending"]);
    Ok(())
}

#[test]
fn the_answer_never_has_more_rows_than_its_limit_and_keeps_the_first() -> R {
    let mut rows: Vec<ConnectorHealth> = (0..RESPONSE_ROW_LIMIT + 10)
        .map(|number| row(&format!("connector-{number}")))
        .collect();
    rows.push(synced("zulu", "failed", 0));

    let kept = names(rows)?;

    assert_eq!(kept.len(), RESPONSE_ROW_LIMIT);
    assert_eq!(kept.first().map(String::as_str), Some("zulu"));
    Ok(())
}
