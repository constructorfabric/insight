use super::super::DatasetTables;
use super::*;

type R = Result<(), Box<dyn std::error::Error>>;

fn tables_on(topology: insight_clickhouse::Topology, url: &str) -> DatasetTables {
    DatasetTables::new(insight_clickhouse::Client::new(
        insight_clickhouse::Config::new(url, "insight_datasets").with_topology(topology),
    ))
}

#[test]
fn only_a_standalone_table_is_created_with_the_deduplication_window() -> R {
    let window = format!("SETTINGS {DEDUPLICATION_WINDOW_SETTING} = {DEDUPLICATION_WINDOW_BLOCKS}");
    let cases = [
        (insight_clickhouse::Topology::Standalone, true),
        (
            insight_clickhouse::Topology::new(true, "insight_cluster"),
            false,
        ),
    ];

    for (topology, windowed) in cases {
        let tables = tables_on(topology, "http://clickhouse.invalid");
        let sql = tables.client.ddl_sql(&tables.ingest_spec("ds_commits_1"))?;

        assert_eq!(sql.contains(&window), windowed, "{topology:?}: {sql}");
    }
    Ok(())
}

#[tokio::test]
async fn a_replicated_warehouse_needs_no_window_and_is_sent_nothing() -> R {
    let capture = insight_clickhouse::test_support::Capture::start().await?;
    let tables = tables_on(
        insight_clickhouse::Topology::new(true, "insight_cluster"),
        capture.url(),
    );

    let windowed = tables.keep_insert_tokens().await?;

    assert!(windowed.is_empty(), "{windowed:?}");
    assert!(capture.received().is_empty());
    Ok(())
}
