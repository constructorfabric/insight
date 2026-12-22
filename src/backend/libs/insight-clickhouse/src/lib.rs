pub mod config;
mod consistency;
mod coordination;
pub mod ddl;
pub mod error;
pub mod missing_relation;
mod probe;
pub mod quota;
mod read_only;
pub mod scope;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod topology;

pub use config::{Config, QueryBounds};
pub use consistency::ReplicaNotInQuorum;
pub use coordination::{DDL_TASK_TIMEOUT, InactiveReplicasPending, Unfinished};
pub use ddl::{Ddl, TableSpec};
pub use error::Error;
pub use missing_relation::MissingRelation;
pub use quota::QuotaExceeded;
pub use read_only::ReadOnlyReplica;
pub use scope::{Scoped, ScopedQuery, check_scoped_read};
pub use topology::Topology;

use std::num::NonZeroU64;
use std::time::Duration;

use clickhouse::Client as ChClient;
use clickhouse::sql::Identifier;
use toolkit_security::SecurityContext;
use uuid::Uuid;

/// The longest a replica waits in [`Client::sync_every_replica`].
pub const SYNC_TIMEOUT: Duration = Duration::from_secs(300);
const REPLICATED_TABLE: &str = "SELECT ifNull(
    (SELECT engine FROM system.databases WHERE name = currentDatabase()) = 'Replicated'
    AND startsWith(
        (SELECT engine FROM system.tables WHERE database = currentDatabase() AND name = ?),
        'Replicated'
    ),
    0) != 0";

#[derive(Clone)]
pub struct Client {
    inner: ChClient,
    config: Config,
}

impl Client {
    #[must_use]
    pub fn new(config: Config) -> Self {
        let mut inner = ChClient::default()
            .with_url(&config.url)
            .with_database(&config.database);

        if let Some(user) = &config.user {
            inner = inner.with_user(user);
        }
        if let Some(password) = &config.password {
            inner = inner.with_password(password);
        }

        Self { inner, config }
    }

    #[must_use]
    pub fn with_log_comment(mut self, comment: String) -> Self {
        self.inner = self.inner.with_setting("log_comment", comment);
        self
    }

    /// Returns this connection bound to the tenant of `ctx`. Every read of a
    /// service on behalf of a tenant goes through it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidQuery`] if `ctx` carries no tenant.
    pub fn scoped(&self, ctx: &SecurityContext) -> Result<Scoped<'_>, Error> {
        Scoped::new(self, ctx)
    }

    /// Returns this connection bound to `tenant`, for a read that names its
    /// tenant without a caller's [`SecurityContext`]: a background job.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidQuery`] for the nil tenant.
    pub fn scoped_to(&self, tenant: Uuid) -> Result<Scoped<'_>, Error> {
        Scoped::for_tenant(self, tenant)
    }

    /// Returns a statement that no tenant bounds: a write, DDL, a metadata
    /// probe, or a batch job over every tenant. A read on behalf of one
    /// tenant uses [`scoped`](Self::scoped) instead.
    ///
    /// Use bind parameters (`?`) for all user-supplied values.
    /// **Never** interpolate values into the SQL string.
    pub fn system_query(&self, sql: &str) -> clickhouse::query::Query {
        self.bounded(self.inner.query(sql))
    }

    /// Returns a statement no tenant filter bounds, whose usage counts against
    /// `tenant`'s quota bucket. The statement itself must select `tenant`'s rows:
    /// for a job that names its tenant without a caller's [`SecurityContext`],
    /// or a read whose relations hold rows of no tenant.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidQuery`] for the nil tenant: its usage would
    /// land in the bucket of the whole service user.
    pub fn tenant_query(&self, tenant: Uuid, sql: &str) -> Result<clickhouse::query::Query, Error> {
        let scope = scope::TenantScope::named(tenant)?;
        Ok(self
            .system_query(sql)
            .with_setting("quota_key", scope.quota_key()))
    }

    fn bounded(&self, mut q: clickhouse::query::Query) -> clickhouse::query::Query {
        if let Some(timeout) = self.config.query_timeout {
            q = q.with_setting("max_execution_time", timeout.as_secs().to_string());
        }
        if let Some(max_threads) = self.config.query_max_threads {
            q = q.with_setting("max_threads", max_threads.to_string());
        }
        if let Some(max_memory_bytes) = self.config.query_max_memory_bytes {
            q = q.with_setting("max_memory_usage", max_memory_bytes.to_string());
        }
        q
    }

    /// Returns an unscoped read of system tables for a background poll. It
    /// fails when a replica it names is unreachable, and the server stops it
    /// after `limit_secs`. Wait on it for longer than `limit_secs`.
    pub fn system_probe(&self, sql: &str, limit_secs: NonZeroU64) -> clickhouse::query::Query {
        let mut query = self.system_query(sql);
        for (name, value) in probe::settings(limit_secs) {
            query = query.with_setting(name, value);
        }
        query
    }

    /// Returns an unscoped query whose answer includes every row a
    /// [`consistent_insert`](Self::consistent_insert) on this warehouse has
    /// confirmed — the read half of a sequence whose next decision depends on
    /// this caller's own write.
    ///
    /// Identical to [`system_query`](Self::system_query) on a standalone
    /// warehouse, and bound to no tenant like it.
    pub fn system_consistent_query(&self, sql: &str) -> clickhouse::query::Query {
        let mut query = self.system_query(sql);
        for (name, value) in consistency::read_settings(self.config.topology) {
            query = query.with_setting(*name, *value);
        }
        query
    }

    /// Returns an unscoped `INSERT ... SELECT` that writes like
    /// [`consistent_insert`](Self::consistent_insert). Its `SELECT` reads every
    /// part the replica holds, also parts written without a quorum.
    pub fn system_quorum_copy(&self, sql: &str) -> clickhouse::query::Query {
        let mut query = self.system_query(sql);
        for (name, value) in consistency::write_settings(self.config.topology) {
            query = query.with_setting(*name, *value);
        }
        query
    }

    /// Makes every active replica fetch all parts of `table` that a replica
    /// holds, so a plain read on any replica sees them. No-op unless the
    /// database is `Replicated` and the table is `Replicated*`.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if a replica refuses the sync or does not finish it
    /// within [`SYNC_TIMEOUT`].
    pub async fn sync_every_replica(&self, table: &str) -> Result<(), Error> {
        let replicated: bool = self
            .system_query(REPLICATED_TABLE)
            .bind(table)
            .fetch_one()
            .await?;
        if !replicated {
            return Ok(());
        }

        let wait = SYNC_TIMEOUT.as_secs().to_string();
        // INVARIANT: a Replicated database is also a cluster of its own name,
        // so this needs no cluster name from the config.
        self.system_query("SYSTEM SYNC REPLICA ON CLUSTER ? ?.?")
            .bind(Identifier(&self.config.database))
            .bind(Identifier(&self.config.database))
            .bind(Identifier(table))
            .with_setting("distributed_ddl_output_mode", "throw_only_active")
            .with_setting("distributed_ddl_task_timeout", wait.as_str())
            .with_setting("receive_timeout", wait.as_str())
            .execute()
            .await?;
        Ok(())
    }

    /// Returns an insert a following [`system_consistent_query`](Self::system_consistent_query)
    /// is guaranteed to see.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if the insert handle cannot be opened.
    pub async fn consistent_insert<T: clickhouse::Row>(
        &self,
        table: &str,
    ) -> Result<clickhouse::insert::Insert<T>, Error> {
        let mut insert = self.inner.insert::<T>(table).await?;
        for (name, value) in consistency::write_settings(self.config.topology) {
            insert = insert.with_setting(*name, *value);
        }
        Ok(insert)
    }

    /// Returns an insert that every active replica confirms, so a
    /// [`Ddl::ReplacePartition`] finds the rows on any replica.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if `table` is not a replicated table of this database,
    /// or if the insert handle cannot be opened.
    pub async fn insert_on_every_active_replica<T: clickhouse::Row>(
        &self,
        table: &str,
    ) -> Result<clickhouse::insert::Insert<T>, Error> {
        if !self.config.topology.is_replicated() {
            return self.consistent_insert(table).await;
        }

        let active_replicas: u32 = self
            .system_query(
                "SELECT active_replicas FROM system.replicas WHERE database = ? AND table = ?",
            )
            .bind(&self.config.database)
            .bind(table)
            .fetch_one()
            .await?;
        let mut insert = self.inner.insert::<T>(table).await?;
        for (name, value) in consistency::every_active_replica_settings(active_replicas) {
            insert = insert.with_setting(name, value);
        }
        Ok(insert)
    }

    /// Returns the statement `ddl` renders to, once this connection has
    /// agreed that it is its own to run.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidQuery`] if the statement names a database other
    /// than the one this connection is scoped to — a service changes the data
    /// layer in its own database and nowhere else.
    pub fn ddl_sql(&self, ddl: &Ddl) -> Result<String, Error> {
        if ddl.database() != self.config.database {
            tracing::warn!(
                statement = %ddl.database(),
                own = %self.config.database,
                "rejected DDL aimed outside this connection's database"
            );
            return Err(Error::InvalidQuery(format!(
                "this connection owns `{}`, so it cannot change `{}`",
                self.config.database,
                ddl.database()
            )));
        }

        Ok(ddl.render(self.config.topology))
    }

    /// Refuses to work against `database` unless it stands with an engine
    /// that agrees with this connection's topology.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Topology`] with the remedy, or [`Error::Clickhouse`]
    /// if `system.databases` could not be read.
    pub async fn assert_database_topology(&self, database: &str) -> Result<(), Error> {
        // INVARIANT: probed from `system`, not the connection's own database:
        // the server rejects any query sent in the name of a database that
        // does not exist, which is the first case this check reports.
        let probe = self.inner.clone().with_database("system");
        let engines: Vec<String> = self
            .bounded(probe.query("SELECT engine FROM system.databases WHERE name = ?"))
            .bind(database)
            .fetch_all()
            .await?;
        let Some(engine) = engines.into_iter().next() else {
            return Err(Error::Topology(format!(
                "database `{database}` does not exist, and this service never creates one.\n  \
                 Run src/ingestion/scripts/create-databases.sh (the chart's clickhouse-databases \
                 hook; clickhouse.createDatabases) and restart."
            )));
        };

        match (self.config.topology.is_replicated(), engine == "Replicated") {
            (true, true) | (false, false) => Ok(()),
            (true, false) => Err(Error::Topology(format!(
                "clickhouse_cluster_mode is on, but database `{database}` has engine `{engine}`; \
                 every table created in it would reach one replica only.\n  \
                 Turning the flag on does not convert it. On the node that holds it: \
                 RENAME DATABASE {database} TO standalone_{database}; \
                 CREATE DATABASE {database} ON CLUSTER with the Replicated engine; \
                 create each table with the Replicated engine; \
                 INSERT ... SELECT (FINAL for a Replacing engine); \
                 create the views in dependency order; \
                 compare the row counts and drop standalone_{database}. Then restart."
            ))),
            (false, true) => Err(Error::Topology(format!(
                "database `{database}` is Replicated, but clickhouse_cluster_mode is off; \
                 this service would emit standalone engines into it.\n  \
                 Turn clickhouse.clusterMode back on (with clickhouse.clusterName), or, on one node: \
                 CREATE DATABASE standalone_{database} with the Atomic engine; \
                 create each table with the plain engine; \
                 INSERT ... SELECT (FINAL for a Replacing engine); \
                 create the views in dependency order; \
                 compare the row counts, DROP DATABASE {database} ON CLUSTER, \
                 and RENAME DATABASE standalone_{database} TO {database}. Then restart."
            ))),
        }
    }

    /// Runs `ddl` against the warehouse.
    ///
    /// On a replicated warehouse the statement waits for the active replicas
    /// only, for at most [`DDL_TASK_TIMEOUT`]; a replica that is down replays
    /// it on return. A caller bounding the call keeps its bound above that,
    /// so a statement that finished is never taken for one that did not.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if the statement is not this connection's to run, or
    /// if the warehouse refuses it.
    pub async fn execute_ddl(&self, ddl: &Ddl) -> Result<(), Error> {
        let sql = self.ddl_sql(ddl)?;
        tracing::debug!(sql = %sql, "running data-layer DDL");
        let mut query = self.system_query(&sql);
        for (name, value) in coordination::settings(self.config.topology) {
            query = query.with_setting(name, value);
        }
        query.execute().await?;
        Ok(())
    }

    #[must_use]
    pub fn inner(&self) -> &ChClient {
        &self.inner
    }

    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_applies_auth_credentials() {
        let client = Client::new(
            Config::new("http://localhost:8123", "insight").with_auth("admin", "s3cr3t"),
        );
        assert_eq!(client.config().url, "http://localhost:8123");
        assert_eq!(client.config().database, "insight");
        assert_eq!(client.config().user.as_deref(), Some("admin"));
        assert_eq!(client.config().password.as_deref(), Some("s3cr3t"));
    }

    #[test]
    fn new_without_auth_leaves_credentials_unset() {
        let client = Client::new(Config::new("http://ch:8123", "insight"));
        assert!(client.config().user.is_none());
        assert!(client.config().password.is_none());
    }

    #[test]
    fn inner_exposes_the_raw_handle() {
        let client = Client::new(Config::new("http://localhost:8123", "insight"));
        let _raw = client.inner();
    }

    fn create_in(database: &str) -> Ddl {
        Ddl::create_table(TableSpec::merge_tree(
            database,
            "records",
            &[("id", "UUID")],
            &["id"],
        ))
    }

    /// Inside a `Replicated` database ClickHouse rejects `ON CLUSTER` on table
    /// DDL; the cluster is named once, on `CREATE DATABASE`, elsewhere.
    #[test]
    fn a_statement_carries_no_cluster_clause_on_either_topology() -> Result<(), Error> {
        for topology in [Topology::Standalone, Topology::new(true, "insight_cluster")] {
            let client =
                Client::new(Config::new("http://ch:8123", "identity").with_topology(topology));

            let sql = client.ddl_sql(&create_in("identity"))?;

            assert!(!sql.contains("ON CLUSTER"), "{sql}");
        }
        Ok(())
    }

    /// A `Replicated` database replays the DDL but replicates no rows, so the
    /// client's topology is what puts the prefix on the engine.
    #[test]
    fn the_connection_s_topology_decides_the_engine_family() -> Result<(), Error> {
        let replicated = Client::new(
            Config::new("http://ch:8123", "identity")
                .with_topology(Topology::new(true, "insight_cluster")),
        )
        .ddl_sql(&create_in("identity"))?;
        let standalone = Client::new(Config::new("http://ch:8123", "identity"))
            .ddl_sql(&create_in("identity"))?;

        assert!(
            replicated.contains("ENGINE = ReplicatedMergeTree ORDER BY"),
            "{replicated}"
        );
        assert!(
            standalone.contains("ENGINE = MergeTree ORDER BY"),
            "{standalone}"
        );
        Ok(())
    }

    #[test]
    fn every_statement_aimed_at_another_service_s_database_is_refused() {
        let client = Client::new(Config::new("http://ch:8123", "insight_datasets"));

        let refused = [
            create_in("silver"),
            Ddl::drop_table("silver", "class_commits"),
            Ddl::exchange_tables("silver", "a", "b"),
            Ddl::rename_table("silver", "a", "b"),
        ];

        for statement in refused {
            assert!(
                matches!(client.ddl_sql(&statement), Err(Error::InvalidQuery(_))),
                "a service changes its own database and nowhere else: {statement:?}"
            );
        }
    }

    fn against(mock: &clickhouse::test::Mock, topology: Topology) -> Client {
        Client::new(Config::new(mock.url(), "identity").with_topology(topology))
    }

    fn engine(mock: &clickhouse::test::Mock, engine: &str) {
        mock.add(clickhouse::test::handlers::provide(vec![engine.to_owned()]));
    }

    #[tokio::test]
    async fn a_database_whose_engine_agrees_with_the_topology_passes() -> Result<(), Error> {
        let mock = clickhouse::test::Mock::new();

        engine(&mock, "Atomic");
        against(&mock, Topology::Standalone)
            .assert_database_topology("identity")
            .await?;
        engine(&mock, "Replicated");
        against(&mock, Topology::Replicated)
            .assert_database_topology("identity")
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_database_is_reported_with_its_creation_site() {
        let mock = clickhouse::test::Mock::new();
        mock.add(clickhouse::test::handlers::provide(Vec::<String>::new()));

        let refused = against(&mock, Topology::Standalone)
            .assert_database_topology("identity")
            .await;

        let Err(Error::Topology(remedy)) = refused else {
            panic!("a missing database is refused: {refused:?}");
        };
        assert!(remedy.contains("create-databases.sh"), "{remedy}");
    }

    #[tokio::test]
    async fn an_engine_that_contradicts_the_topology_is_refused_in_both_directions() {
        let cases = [
            (
                Topology::Standalone,
                "Replicated",
                "clickhouse_cluster_mode is off",
            ),
            (
                Topology::Replicated,
                "Atomic",
                "clickhouse_cluster_mode is on",
            ),
        ];

        for (topology, found, expected) in cases {
            let mock = clickhouse::test::Mock::new();
            engine(&mock, found);

            let refused = against(&mock, topology)
                .assert_database_topology("identity")
                .await;

            let Err(Error::Topology(remedy)) = refused else {
                panic!("should refuse {found} under {topology:?}: {refused:?}");
            };
            assert!(remedy.contains(expected), "{topology:?}/{found}: {remedy}");
            assert!(remedy.contains('\n'), "a remedy is a second line: {remedy}");
        }
    }

    #[test]
    fn a_consistent_query_builds_a_handle_on_either_topology() {
        for topology in [Topology::Standalone, Topology::new(true, "insight_cluster")] {
            let client =
                Client::new(Config::new("http://ch:8123", "identity").with_topology(topology));
            let _q =
                client.system_consistent_query("SELECT count() FROM identity.identity_persons");
        }
    }

    #[derive(Debug, serde::Serialize, serde::Deserialize, clickhouse::Row)]
    struct IdRow {
        id: u64,
    }

    #[tokio::test]
    async fn with_log_comment_tags_every_query() -> Result<(), Box<dyn std::error::Error>> {
        let capture = test_support::Capture::start().await?;
        let client = Client::new(Config::new(capture.url(), "identity"))
            .with_log_comment("insight:sync=example:stage=example".to_owned());

        client
            .system_query("SELECT id FROM t")
            .fetch_all::<IdRow>()
            .await?;

        let received = capture.received();
        assert_eq!(received.len(), 1);
        assert_eq!(
            received[0].pair("log_comment"),
            Some("insight:sync=example:stage=example")
        );
        Ok(())
    }

    async fn bounds_sent(
        config: impl FnOnce(&str) -> Config,
    ) -> Result<[Option<String>; 3], Box<dyn std::error::Error>> {
        let capture = test_support::Capture::start().await?;
        let client = Client::new(config(capture.url()));

        client
            .system_query("SELECT id FROM t")
            .fetch_all::<IdRow>()
            .await?;

        let received = capture.received();
        let [query] = received.as_slice() else {
            return Err(format!("expected one request, got {}", received.len()).into());
        };
        Ok(["max_execution_time", "max_threads", "max_memory_usage"]
            .map(|name| query.pair(name).map(str::to_owned)))
    }

    #[tokio::test]
    async fn every_query_carries_the_default_bounds() -> Result<(), Box<dyn std::error::Error>> {
        let sent = bounds_sent(|url| Config::new(url, "insight")).await?;

        assert_eq!(
            sent,
            [Some("30"), Some("4"), Some("1610612736")].map(|v| v.map(str::to_owned))
        );
        Ok(())
    }

    #[tokio::test]
    async fn every_query_carries_the_configured_bounds() -> Result<(), Box<dyn std::error::Error>> {
        let bounds: QueryBounds = serde_json::from_value(serde_json::json!({
            "timeout_secs": 300,
            "max_threads": 2,
            "max_memory_bytes": 1_073_741_824_u64,
        }))?;

        let sent = bounds_sent(|url| Config::new(url, "insight").with_query_bounds(bounds)).await?;

        assert_eq!(
            sent,
            [Some("300"), Some("2"), Some("1073741824")].map(|v| v.map(str::to_owned))
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_profile_bounded_client_sends_no_setting() -> Result<(), Box<dyn std::error::Error>> {
        let sent = bounds_sent(|url| Config::new(url, "insight").without_query_bounds()).await?;

        assert_eq!(sent, [None, None, None]);
        Ok(())
    }

    #[tokio::test]
    async fn a_probe_stops_at_its_own_limit_and_fails_without_a_replica()
    -> Result<(), Box<dyn std::error::Error>> {
        let capture = test_support::Capture::start().await?;
        let client = Client::new(Config::new(capture.url(), "insight"));

        client
            .system_probe("SELECT id FROM t", NonZeroU64::MIN)
            .fetch_all::<IdRow>()
            .await?;

        let received = capture.received();
        let [probe] = received.as_slice() else {
            return Err(format!("expected one request, got {}", received.len()).into());
        };
        assert_eq!(probe.pair("max_execution_time"), Some("1"));
        assert_eq!(probe.pair("skip_unavailable_shards"), Some("0"));
        assert_eq!(probe.pair("max_threads"), Some("4"));
        assert_eq!(probe.pair("max_memory_usage"), Some("1610612736"));
        Ok(())
    }

    async fn recorded(
        topology: Topology,
    ) -> Result<Vec<test_support::Received>, Box<dyn std::error::Error>> {
        let capture = test_support::Capture::start().await?;
        let client = Client::new(Config::new(capture.url(), "identity").with_topology(topology));

        client
            .system_query("SELECT id FROM t")
            .fetch_all::<IdRow>()
            .await?;
        let mut plain = client.inner().insert::<IdRow>("t").await?;
        plain.write(&IdRow { id: 1 }).await?;
        plain.end().await?;
        client
            .system_consistent_query("SELECT id FROM t")
            .fetch_all::<IdRow>()
            .await?;
        let mut confirmed = client.consistent_insert::<IdRow>("t").await?;
        confirmed.write(&IdRow { id: 1 }).await?;
        confirmed.end().await?;
        client
            .execute_ddl(&Ddl::drop_table("identity", "t"))
            .await?;

        Ok(capture.received())
    }

    const QUORUM_PAIR: [&str; 3] = [
        "insert_quorum",
        "insert_quorum_parallel",
        "select_sequential_consistency",
    ];
    const DDL_WAIT: [&str; 2] = [
        "distributed_ddl_output_mode",
        "distributed_ddl_task_timeout",
    ];

    fn carries(received: &test_support::Received, names: &[&str]) -> bool {
        names.iter().any(|name| received.pair(name).is_some())
    }

    #[tokio::test]
    async fn only_the_consistent_pair_and_a_statement_carry_cluster_settings()
    -> Result<(), Box<dyn std::error::Error>> {
        let received = recorded(Topology::new(true, "insight_cluster")).await?;
        let Ok([plain_read, plain_write, read, write, ddl]) =
            <[test_support::Received; 5]>::try_from(received)
        else {
            panic!("five requests are sent, one per call");
        };

        assert!(!carries(&plain_read, &QUORUM_PAIR), "{plain_read:?}");
        assert!(!carries(&plain_write, &QUORUM_PAIR), "{plain_write:?}");
        assert_eq!(read.pair("select_sequential_consistency"), Some("1"));
        assert_eq!(write.pair("insert_quorum"), Some("auto"));
        assert_eq!(write.pair("insert_quorum_parallel"), Some("0"));
        assert_eq!(
            ddl.pair("distributed_ddl_output_mode"),
            Some("throw_only_active")
        );
        assert_eq!(
            ddl.pair("distributed_ddl_task_timeout"),
            Some(DDL_TASK_TIMEOUT.as_secs().to_string().as_str())
        );
        for other in [&plain_read, &plain_write, &read, &write] {
            assert!(!carries(other, &DDL_WAIT), "{other:?}");
        }

        Ok(())
    }

    const THREE_ACTIVE_REPLICAS: [u8; 4] = 3_u32.to_le_bytes();

    async fn every_active_replica_insert(
        topology: Topology,
    ) -> Result<Vec<test_support::Received>, Box<dyn std::error::Error>> {
        let capture = test_support::Capture::answering(&THREE_ACTIVE_REPLICAS).await?;
        let client = Client::new(Config::new(capture.url(), "identity").with_topology(topology));

        let mut insert = client.insert_on_every_active_replica::<IdRow>("t").await?;
        insert.write(&IdRow { id: 1 }).await?;
        insert.end().await?;

        Ok(capture.received())
    }

    #[tokio::test]
    async fn a_replicated_insert_waits_for_every_active_replica()
    -> Result<(), Box<dyn std::error::Error>> {
        let received = every_active_replica_insert(Topology::new(true, "insight_cluster")).await?;
        let Ok([probe, write]) = <[test_support::Received; 2]>::try_from(received) else {
            panic!("the replica count is read, then the rows are sent");
        };

        assert!(!carries(&probe, &QUORUM_PAIR), "{probe:?}");
        assert_eq!(write.pair("insert_quorum"), Some("3"));
        assert_eq!(write.pair("insert_quorum_parallel"), Some("0"));
        Ok(())
    }

    #[tokio::test]
    async fn a_single_node_insert_on_every_active_replica_is_a_plain_insert()
    -> Result<(), Box<dyn std::error::Error>> {
        let received = every_active_replica_insert(Topology::Standalone).await?;

        assert_eq!(received.len(), 1, "no replica count is read: {received:?}");
        assert!(!carries(&received[0], &QUORUM_PAIR), "{received:?}");
        Ok(())
    }

    #[tokio::test]
    async fn a_quorum_copy_writes_with_the_quorum_and_reads_every_part()
    -> Result<(), Box<dyn std::error::Error>> {
        let capture = test_support::Capture::start().await?;
        let client = Client::new(
            Config::new(capture.url(), "identity").with_topology(Topology::new(true, "rig")),
        );

        client
            .system_quorum_copy("INSERT INTO t SELECT id FROM s")
            .execute()
            .await?;

        let [copy] = capture.received().try_into().unwrap_or_else(|received| {
            panic!("one request is sent: {received:?}");
        });
        assert_eq!(copy.pair("insert_quorum"), Some("auto"));
        assert_eq!(copy.pair("insert_quorum_parallel"), Some("0"));
        assert_eq!(copy.pair("select_sequential_consistency"), None);
        Ok(())
    }

    async fn synced(replicated: &'static [u8]) -> Result<Vec<test_support::Received>, Error> {
        let capture = test_support::Capture::answering(replicated)
            .await
            .map_err(|error| Error::InvalidQuery(error.to_string()))?;
        let client = Client::new(Config::new(capture.url(), "insight_datasets"));

        client.sync_every_replica("ds_t").await?;

        Ok(capture.received())
    }

    #[tokio::test]
    async fn a_replicated_table_is_synced_on_every_replica_with_a_bounded_wait() -> Result<(), Error>
    {
        let Ok([_engines, sync]) = <[test_support::Received; 2]>::try_from(synced(&[1]).await?)
        else {
            panic!("the engines are read, then the sync is sent");
        };

        let wait = SYNC_TIMEOUT.as_secs().to_string();
        assert_eq!(
            sync.pair("distributed_ddl_output_mode"),
            Some("throw_only_active")
        );
        assert_eq!(
            sync.pair("distributed_ddl_task_timeout"),
            Some(wait.as_str())
        );
        assert_eq!(sync.pair("receive_timeout"), Some(wait.as_str()));
        Ok(())
    }

    #[tokio::test]
    async fn a_table_outside_a_replicated_database_is_not_synced() -> Result<(), Error> {
        let received = synced(&[0]).await?;

        assert_eq!(received.len(), 1, "only the engines are read: {received:?}");
        Ok(())
    }

    #[tokio::test]
    async fn a_single_node_is_sent_none_of_them() -> Result<(), Box<dyn std::error::Error>> {
        let received = recorded(Topology::Standalone).await?;

        assert_eq!(received.len(), 5, "one request per call: {received:?}");
        for received in received {
            assert!(!carries(&received, &QUORUM_PAIR), "{received:?}");
            assert!(!carries(&received, &DDL_WAIT), "{received:?}");
        }

        Ok(())
    }
}
