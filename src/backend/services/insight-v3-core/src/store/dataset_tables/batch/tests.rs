use super::*;

type R = Result<(), Box<dyn std::error::Error>>;

const TENANT_A: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00a1);
const TENANT_B: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00b2);

fn tenant(id: Uuid) -> Tenant {
    Tenant::new(id).unwrap_or_else(|| panic!("the fixture tenant is not nil"))
}

fn ids_of(ids: &[u128]) -> Vec<Uuid> {
    ids.iter().map(|id| Uuid::from_u128(*id)).collect()
}

fn keyed(ids: &[u128]) -> Vec<Keyed> {
    ids.iter()
        .map(|id| Keyed {
            id: Uuid::from_u128(*id),
            raw_data: "{}".to_owned(),
        })
        .collect()
}

#[tokio::test]
async fn the_read_and_the_insert_of_a_batch_count_against_the_quota_of_its_tenant() -> R {
    let capture = insight_clickhouse::test_support::Capture::start().await?;
    let tables = DatasetTables::new(insight_clickhouse::Client::new(
        insight_clickhouse::Config::new(capture.url(), "insight_datasets"),
    ));
    let records = keyed(&[1, 2]);
    let ids: Vec<Uuid> = records.iter().map(|record| record.id).collect();

    tables
        .stored_ids("ds_commits_1", tenant(TENANT_A), "commits", &ids)
        .await?;
    tables
        .insert_batch("ds_commits_1", tenant(TENANT_A), "commits", &ids, records)
        .await?;

    let received = capture.received();
    assert_eq!(received.len(), 2, "{received:?}");
    for request in &received {
        assert_eq!(
            request.pair("quota_key"),
            Some(TENANT_A.to_string().as_str()),
            "{request:?}"
        );
    }
    assert!(
        received[1].pair("insert_deduplication_token").is_some(),
        "{:?}",
        received[1]
    );
    Ok(())
}

#[test]
fn a_retry_of_the_same_records_carries_the_same_deduplication_token() {
    let first = deduplication_token(tenant(TENANT_A), "commits", &ids_of(&[1, 2]));

    let cases = [
        (tenant(TENANT_A), "commits", ids_of(&[2, 1]), true),
        (tenant(TENANT_A), "commits", ids_of(&[1, 3]), false),
        (tenant(TENANT_A), "refunds", ids_of(&[1, 2]), false),
        (tenant(TENANT_B), "commits", ids_of(&[1, 2]), false),
    ];

    for (owner, dataset, records, same) in cases {
        let token = deduplication_token(owner, dataset, &records);

        assert_eq!(token == first, same, "{owner:?} {dataset} {records:?}");
    }
}

#[tokio::test]
async fn an_empty_batch_sends_nothing() -> R {
    let capture = insight_clickhouse::test_support::Capture::start().await?;
    let tables = DatasetTables::new(insight_clickhouse::Client::new(
        insight_clickhouse::Config::new(capture.url(), "insight_datasets"),
    ));

    tables
        .insert_batch("ds_commits_1", tenant(TENANT_A), "commits", &[], Vec::new())
        .await?;

    assert!(capture.received().is_empty());
    Ok(())
}
