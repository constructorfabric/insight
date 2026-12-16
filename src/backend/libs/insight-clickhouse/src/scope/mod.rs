//! Tenant-scoped reads: every stored relation a statement reads is bound to
//! the caller's tenant by the server, through `additional_table_filters`.

mod parse;
mod reads;

pub use parse::parse_read_statements;

use std::fmt::Write as _;

use toolkit_security::SecurityContext;
use uuid::Uuid;

use crate::{Client, Error};
use reads::Relation;

const DEFAULT_TENANT_COLUMN: &str = "insight_tenant_id";

/// Relations whose tenant column is not [`DEFAULT_TENANT_COLUMN`].
const TENANT_COLUMNS: &[(&str, &str)] = &[
    ("ingestion_history.sync_events", "tenant_id"),
    ("product_usage.usage_events", "tenant_id"),
];

/// Settings a caller may put on a scoped read: tags and resource limits. A
/// setting that decides which rows a read sees, or how the server plans the
/// filter, is not among them.
const CALLER_SETTINGS: &[&str] = &[
    "group_by_overflow_mode",
    "log_comment",
    "max_bytes_to_read",
    "max_execution_time",
    "max_memory_usage",
    "max_result_bytes",
    "max_result_rows",
    "max_rows_to_group_by",
    "max_rows_to_read",
    "max_threads",
    "result_overflow_mode",
    "timeout_overflow_mode",
];

/// The tenants a read may see, taken from the caller's [`SecurityContext`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TenantScope {
    tenant: Uuid,
}

impl TenantScope {
    /// # Errors
    ///
    /// Returns [`Error::InvalidQuery`] if the context carries no tenant.
    pub(crate) fn of(ctx: &SecurityContext) -> Result<Self, Error> {
        Self::named(ctx.subject_tenant_id())
    }

    /// # Errors
    ///
    /// Returns [`Error::InvalidQuery`] for the nil tenant.
    pub(crate) fn named(tenant: Uuid) -> Result<Self, Error> {
        if tenant.is_nil() {
            tracing::warn!("refused a tenant-bound statement for the nil tenant");
            return Err(Error::InvalidQuery(
                "a tenant-scoped read needs a context with a tenant".to_owned(),
            ));
        }
        Ok(Self { tenant })
    }

    fn predicate(self, column: &str) -> String {
        format!("{column} = '{}'", self.tenant)
    }

    pub(crate) fn quota_key(self) -> String {
        self.tenant.to_string()
    }
}

/// Checks, without a connection, that [`Scoped::query`] accepts `sql`.
///
/// # Errors
///
/// Returns [`Error::InvalidQuery`] with the reason [`Scoped::query`] gives.
pub fn check_scoped_read(sql: &str) -> Result<(), Error> {
    reads::relations_read(sql)
        .map(drop)
        .map_err(Error::InvalidQuery)
}

/// A [`Client`] bound to one caller's tenant. Built by [`Client::scoped`].
#[derive(Clone, Copy)]
pub struct Scoped<'a> {
    client: &'a Client,
    scope: TenantScope,
}

impl core::fmt::Debug for Scoped<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Scoped")
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

impl<'a> Scoped<'a> {
    pub(crate) fn new(client: &'a Client, ctx: &SecurityContext) -> Result<Self, Error> {
        Ok(Self {
            client,
            scope: TenantScope::of(ctx)?,
        })
    }

    /// Returns a read of `sql` in which the server filters every relation the
    /// statement reads — in joins, CTEs and subqueries too — to this tenant.
    /// Bind values with `?`; never format them into `sql`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidQuery`] if `sql` is not one read the filter can
    /// bind: a table function, a dictionary or Join-table function,
    /// `IN <table>`, or an inline setting that could lift the filter.
    pub fn query(&self, sql: &str) -> Result<ScopedQuery, Error> {
        let scope = self.scope;
        let relations = reads::relations_read(sql).map_err(|reason| {
            tracing::warn!(reason = %reason, "refused a tenant-scoped read");
            Error::InvalidQuery(reason)
        })?;
        let filters = table_filters(&relations, &self.client.config().database, scope);

        let query = self
            .client
            .system_query(sql)
            .with_setting("quota_key", scope.quota_key());
        Ok(ScopedQuery(match filters {
            Some(filters) => query.with_setting("additional_table_filters", filters),
            None => query,
        }))
    }
}

impl Scoped<'_> {
    /// Returns a read no tenant filter bounds, for rows that belong to no
    /// tenant, read on behalf of this tenant: it spends this tenant's quota
    /// bucket, not the bucket that every tenant of the service user shares.
    pub fn unfiltered(&self, sql: &str) -> clickhouse::query::Query {
        self.client
            .system_query(sql)
            .with_setting("quota_key", self.scope.quota_key())
    }
}

/// A read bound to one tenant. It offers no way to change the settings that
/// bind it.
#[must_use]
pub struct ScopedQuery(clickhouse::query::Query);

impl core::fmt::Debug for ScopedQuery {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("ScopedQuery").finish_non_exhaustive()
    }
}

impl ScopedQuery {
    /// Binds a value. A value only: `clickhouse::sql::Identifier` would put a
    /// relation into the statement after the scope parsed it.
    pub fn bind(self, value: impl serde::Serialize) -> Self {
        Self(self.0.bind(value))
    }

    /// # Errors
    ///
    /// Returns [`Error::InvalidQuery`] for a setting outside the tags and
    /// resource limits a caller may set.
    pub fn with_setting(self, name: &str, value: impl Into<String>) -> Result<Self, Error> {
        if !CALLER_SETTINGS.contains(&name) {
            tracing::warn!(setting = %name, "refused a setting on a tenant-scoped read");
            return Err(Error::InvalidQuery(format!(
                "setting `{name}` is not allowed on a tenant-scoped read"
            )));
        }
        Ok(Self(self.0.with_setting(name, value)))
    }

    /// # Errors
    ///
    /// Returns the error of [`clickhouse::query::Query::fetch_all`].
    pub async fn fetch_all<T>(self) -> clickhouse::error::Result<Vec<T>>
    where
        T: clickhouse::RowOwned + clickhouse::RowRead,
    {
        self.0.fetch_all().await
    }

    /// # Errors
    ///
    /// Returns the error of [`clickhouse::query::Query::fetch_one`].
    pub async fn fetch_one<T>(self) -> clickhouse::error::Result<T>
    where
        T: clickhouse::RowOwned + clickhouse::RowRead,
    {
        self.0.fetch_one().await
    }

    /// # Errors
    ///
    /// Returns the error of [`clickhouse::query::Query::fetch_optional`].
    pub async fn fetch_optional<T>(self) -> clickhouse::error::Result<Option<T>>
    where
        T: clickhouse::RowOwned + clickhouse::RowRead,
    {
        self.0.fetch_optional().await
    }

    /// # Errors
    ///
    /// Returns the error of [`clickhouse::query::Query::fetch_bytes`].
    pub fn fetch_bytes(
        self,
        format: impl AsRef<str>,
    ) -> clickhouse::error::Result<clickhouse::query::BytesCursor> {
        self.0.fetch_bytes(format)
    }
}

/// The `additional_table_filters` map that binds every relation in
/// `relations` to `scope`, or `None` when the statement reads none.
///
/// SAFETY: no relation is exempt. A relation without the tenant column fails
/// the read on the server, so a metadata read goes through `system_query`.
fn table_filters(
    relations: &std::collections::BTreeSet<Relation>,
    own_database: &str,
    scope: TenantScope,
) -> Option<String> {
    let mut entries = relations
        .iter()
        .map(|relation| qualified(relation, own_database))
        .peekable();
    entries.peek()?;

    let mut map = String::from("{");
    for (index, key) in entries.enumerate() {
        if index > 0 {
            map.push_str(", ");
        }
        let predicate = scope.predicate(tenant_column(&key));
        // INVARIANT: `key` holds only `[A-Za-z0-9_.]` (`reads::relation`) and
        // the predicate only a column name and a UUID, so neither can close
        // the quoted literal.
        let _ = write!(map, "'{key}': '{}'", predicate.replace('\'', "\\'"));
    }
    map.push('}');
    Some(map)
}

fn qualified(relation: &Relation, own_database: &str) -> String {
    let database = relation.database.as_deref().unwrap_or(own_database);
    format!("{database}.{}", relation.table)
}

fn tenant_column(key: &str) -> &'static str {
    TENANT_COLUMNS
        .iter()
        .find(|(relation, _)| *relation == key)
        .map_or(DEFAULT_TENANT_COLUMN, |(_, column)| column)
}

#[cfg(test)]
mod quota_tests;
#[cfg(test)]
mod tests;
