use insight_clickhouse::Ddl;

use super::DatasetTables;
use super::heal::HealError;

pub(super) const DEDUPLICATION_WINDOW_SETTING: &str = "non_replicated_deduplication_window";
// INVARIANT: the replicated default on the pinned ClickHouse, so both topologies
// remember the tokens of the last 1,000 inserts into a dataset table.
pub(super) const DEDUPLICATION_WINDOW_BLOCKS: &str = "1000";
const TABLES_WITHOUT_WINDOW: &str = "SELECT name FROM system.tables
WHERE database = currentDatabase() AND startsWith(name, 'ds_') AND NOT endsWith(name, '__heal')
AND engine = 'MergeTree' AND position(engine_full, ?) = 0
ORDER BY name";

impl DatasetTables {
    pub(crate) async fn keep_insert_tokens(&self) -> Result<Vec<String>, HealError> {
        if self.client.config().topology.is_replicated() {
            return Ok(Vec::new());
        }

        let window = format!("{DEDUPLICATION_WINDOW_SETTING} = {DEDUPLICATION_WINDOW_BLOCKS}");
        let tables = self.names(TABLES_WITHOUT_WINDOW, &window).await?;
        for table in &tables {
            let change = Ddl::modify_setting(
                self.database(),
                table,
                DEDUPLICATION_WINDOW_SETTING,
                DEDUPLICATION_WINDOW_BLOCKS,
            );
            self.ddl(&change).await?;
        }

        Ok(tables)
    }
}

#[cfg(test)]
mod tests;
