//! Names and types are written as the caller gave them. This renders DDL, it
//! does not vet it: a name the warehouse will not take fails at the warehouse.

use core::fmt::Write;

use uuid::Uuid;

use crate::Topology;

const MERGE_TREE: &str = "MergeTree";
const REPLICATED: &str = "Replicated";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OnExisting {
    #[default]
    Fail,
    Keep,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableSpec {
    database: String,
    name: String,
    columns: Vec<(String, String)>,
    sort_key: Vec<String>,
    partition_key: Option<String>,
    on_existing: OnExisting,
    comment: Option<String>,
    settings: Vec<(String, String)>,
}

impl TableSpec {
    /// A `MergeTree`-family table of `columns`, sorted by `sort_key`. Whether
    /// the family is `ReplicatedMergeTree` is the rendering client's topology.
    ///
    /// `columns` are `(name, type)` in the order the DDL declares them, which
    /// is the physical column order the table ends up with.
    #[must_use]
    pub fn merge_tree(
        database: &str,
        name: &str,
        columns: &[(&str, &str)],
        sort_key: &[&str],
    ) -> Self {
        Self {
            database: database.to_owned(),
            name: name.to_owned(),
            columns: columns
                .iter()
                .map(|(name, data_type)| ((*name).to_owned(), (*data_type).to_owned()))
                .collect(),
            sort_key: sort_key.iter().map(|column| (*column).to_owned()).collect(),
            partition_key: None,
            on_existing: OnExisting::Fail,
            comment: None,
            settings: Vec::new(),
        }
    }

    #[must_use]
    pub fn partition_by(mut self, column: &str) -> Self {
        self.partition_key = Some(column.to_owned());
        self
    }

    /// `IF NOT EXISTS`: a name already held is this create repeating itself,
    /// not a collision.
    #[must_use]
    pub fn keep_existing(mut self) -> Self {
        self.on_existing = OnExisting::Keep;
        self
    }

    /// A table-level `SETTINGS` entry, such as
    /// `non_replicated_deduplication_window`. `value` is written as given.
    #[must_use]
    pub fn setting(mut self, name: &str, value: &str) -> Self {
        self.settings.push((name.to_owned(), value.to_owned()));
        self
    }

    /// The table's `COMMENT`, read back from `system.tables.comment`. An
    /// `EXCHANGE` moves it with the table.
    #[must_use]
    pub fn comment(mut self, text: &str) -> Self {
        self.comment = Some(text.to_owned());
        self
    }

    fn render(&self, topology: Topology) -> String {
        let mut sql = String::from("CREATE TABLE ");
        if self.on_existing == OnExisting::Keep {
            sql.push_str("IF NOT EXISTS ");
        }
        let _ = write!(sql, "{}", qualified(&self.database, &self.name));

        let block: Vec<String> = self
            .columns
            .iter()
            .map(|(name, data_type)| format!("    {name} {data_type}"))
            .collect();
        let _ = write!(sql, " (\n{}\n)", block.join(",\n"));

        let prefix = if topology.is_replicated() {
            REPLICATED
        } else {
            ""
        };
        let _ = write!(sql, " ENGINE = {prefix}{MERGE_TREE}");
        if let Some(partition_key) = &self.partition_key {
            let _ = write!(sql, " PARTITION BY {partition_key}");
        }
        let _ = write!(sql, " ORDER BY {}", self.sort_key_sql());
        if !self.settings.is_empty() {
            let _ = write!(sql, " SETTINGS {}", settings_sql(&self.settings));
        }
        if let Some(text) = &self.comment {
            let escaped = text.replace('\\', "\\\\").replace('\'', "\\'");
            let _ = write!(sql, " COMMENT '{escaped}'");
        }

        sql
    }

    /// INVARIANT: bare. `system.tables.sorting_key` is how a reader recognises
    /// a table it made, and `ClickHouse` reads that key back unquoted.
    fn sort_key_sql(&self) -> String {
        match self.sort_key.as_slice() {
            [single] => single.clone(),
            several => format!("({})", several.join(", ")),
        }
    }
}

/// Every variant names one database and acts inside it: a rename or an
/// exchange cannot cross databases through this API, and
/// [`Client::ddl_sql`](crate::Client::ddl_sql) refuses the one it is given if
/// that database is not the connection's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ddl {
    CreateTable(TableSpec),
    /// Always `IF EXISTS`: a drop racing a concurrent sweep, or a dataset
    /// already removed, has nothing left to do rather than something to report.
    DropTable {
        database: String,
        table: String,
    },
    /// Atomic on an Atomic database, which is ClickHouse's default — readers
    /// never observe a half-swapped pair.
    ExchangeTables {
        database: String,
        one: String,
        other: String,
    },
    RenameTable {
        database: String,
        from: String,
        to: String,
    },
    /// An empty source partition empties the target partition. On a replicated
    /// table the statement reads the source parts of the replica that runs it.
    ReplacePartition {
        database: String,
        table: String,
        partition: Uuid,
        from: String,
    },
    /// A metadata change: no part is rewritten. Setting a value the table
    /// already holds changes nothing.
    ModifySetting {
        database: String,
        table: String,
        name: String,
        value: String,
    },
}

impl Ddl {
    #[must_use]
    pub fn create_table(spec: TableSpec) -> Self {
        Self::CreateTable(spec)
    }

    #[must_use]
    pub fn drop_table(database: &str, table: &str) -> Self {
        Self::DropTable {
            database: database.to_owned(),
            table: table.to_owned(),
        }
    }

    #[must_use]
    pub fn exchange_tables(database: &str, one: &str, other: &str) -> Self {
        Self::ExchangeTables {
            database: database.to_owned(),
            one: one.to_owned(),
            other: other.to_owned(),
        }
    }

    #[must_use]
    pub fn rename_table(database: &str, from: &str, to: &str) -> Self {
        Self::RenameTable {
            database: database.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
        }
    }

    #[must_use]
    pub fn replace_partition(database: &str, table: &str, partition: Uuid, from: &str) -> Self {
        Self::ReplacePartition {
            database: database.to_owned(),
            table: table.to_owned(),
            partition,
            from: from.to_owned(),
        }
    }

    #[must_use]
    pub fn modify_setting(database: &str, table: &str, name: &str, value: &str) -> Self {
        Self::ModifySetting {
            database: database.to_owned(),
            table: table.to_owned(),
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    pub(crate) fn database(&self) -> &str {
        match self {
            Self::CreateTable(spec) => &spec.database,
            Self::DropTable { database, .. }
            | Self::ExchangeTables { database, .. }
            | Self::RenameTable { database, .. }
            | Self::ReplacePartition { database, .. }
            | Self::ModifySetting { database, .. } => database,
        }
    }

    pub(crate) fn render(&self, topology: Topology) -> String {
        match self {
            Self::CreateTable(spec) => spec.render(topology),
            Self::DropTable { database, table } => {
                format!("DROP TABLE IF EXISTS {}", qualified(database, table))
            }
            Self::ExchangeTables {
                database,
                one,
                other,
            } => format!(
                "EXCHANGE TABLES {} AND {}",
                qualified(database, one),
                qualified(database, other)
            ),
            Self::RenameTable { database, from, to } => format!(
                "RENAME TABLE {} TO {}",
                qualified(database, from),
                qualified(database, to)
            ),
            Self::ReplacePartition {
                database,
                table,
                partition,
                from,
            } => format!(
                "ALTER TABLE {} REPLACE PARTITION '{partition}' FROM {}",
                qualified(database, table),
                qualified(database, from)
            ),
            Self::ModifySetting {
                database,
                table,
                name,
                value,
            } => format!(
                "ALTER TABLE {} MODIFY SETTING {name} = {value}",
                qualified(database, table)
            ),
        }
    }
}

fn settings_sql(settings: &[(String, String)]) -> String {
    settings
        .iter()
        .map(|(name, value)| format!("{name} = {value}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn qualified(database: &str, table: &str) -> String {
    format!("`{database}`.`{table}`")
}

#[cfg(test)]
mod tests;
