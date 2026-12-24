use thiserror::Error;
use uuid::Uuid;

use crate::v3::store::dataset_tables::{DatasetTables, HealError, Healed, Tenant};

pub(crate) async fn migrate(
    client: &insight_clickhouse::Client,
    datasets_database: &str,
    install_tenant: Option<Uuid>,
) -> Result<Healed, MigrationError> {
    client.assert_database_topology(datasets_database).await?;

    let mut datasets = client.config().clone();
    datasets.database = datasets_database.to_owned();
    let tables = DatasetTables::new(insight_clickhouse::Client::new(datasets));

    let mut healed = tables.heal(install_tenant.and_then(Tenant::new)).await?;
    healed.windowed = tables.keep_insert_tokens().await?;

    Ok(healed)
}

#[derive(Debug, Error)]
pub(crate) enum MigrationError {
    #[error("the datasets database is not ready: {0}")]
    Database(#[from] insight_clickhouse::Error),
    #[error("the dataset tables could not be healed: {0}")]
    Heal(#[from] HealError),
}
#[cfg(test)]
mod tests {
    use clickhouse::test::{Mock, handlers};

    use super::*;

    fn client(mock: &Mock, topology: insight_clickhouse::Topology) -> insight_clickhouse::Client {
        insight_clickhouse::Client::new(
            insight_clickhouse::Config::new(mock.url(), "insight").with_topology(topology),
        )
    }

    #[tokio::test]
    async fn a_database_of_the_right_engine_with_no_dataset_tables_needs_no_tenant() {
        let mock = Mock::new();
        mock.add(handlers::provide(vec![String::from("Atomic")]));
        for _scratch_legacy_ingest_and_unwindowed_tables in 0..4 {
            mock.add(handlers::provide(Vec::<String>::new()));
        }

        migrate(
            &client(&mock, insight_clickhouse::Topology::Standalone),
            "insight_datasets",
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("migration must succeed: {error}"));
    }

    #[tokio::test]
    async fn a_missing_datasets_database_is_reported_not_created() {
        let mock = Mock::new();
        mock.add(handlers::provide(Vec::<String>::new()));

        let refused = migrate(
            &client(&mock, insight_clickhouse::Topology::Standalone),
            "insight_datasets",
            None,
        )
        .await;

        let Err(error) = refused else {
            panic!("a missing database is refused");
        };
        assert!(error.to_string().contains("create-databases.sh"), "{error}");
    }

    #[tokio::test]
    async fn a_plain_database_is_refused_under_a_replicated_topology() {
        let mock = Mock::new();
        mock.add(handlers::provide(vec![String::from("Atomic")]));

        let refused = migrate(
            &client(&mock, insight_clickhouse::Topology::Replicated),
            "insight_datasets",
            None,
        )
        .await;

        let Err(error) = refused else {
            panic!("a plain database is refused");
        };
        assert!(
            error.to_string().contains("clickhouse_cluster_mode is on"),
            "{error}"
        );
    }
}
