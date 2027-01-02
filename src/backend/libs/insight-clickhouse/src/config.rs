use std::num::{NonZeroU32, NonZeroU64};
use std::time::Duration;

use serde::Deserialize;

use crate::topology::Topology;

const DEFAULT_QUERY_TIMEOUT_SECS: NonZeroU64 = NonZeroU64::new(30).unwrap();
const DEFAULT_QUERY_MAX_THREADS: NonZeroU32 = NonZeroU32::new(4).unwrap();
const DEFAULT_QUERY_MAX_MEMORY_BYTES: NonZeroU64 = NonZeroU64::new(1_536 * 1024 * 1024).unwrap();

/// The resources one query may take from the server. Every service reads it
/// from its config, so an operator changes the bounds without a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QueryBounds {
    pub timeout_secs: NonZeroU64,
    pub max_threads: NonZeroU32,
    pub max_memory_bytes: NonZeroU64,
}

impl Default for QueryBounds {
    fn default() -> Self {
        Self {
            timeout_secs: DEFAULT_QUERY_TIMEOUT_SECS,
            max_threads: DEFAULT_QUERY_MAX_THREADS,
            max_memory_bytes: DEFAULT_QUERY_MAX_MEMORY_BYTES,
        }
    }
}

#[derive(Clone)]
pub struct Config {
    pub url: String,
    pub database: String,
    pub user: Option<String>,
    pub password: Option<String>,
    /// Per-query timeout. Applied as `max_execution_time` setting.
    /// `None` means no timeout (`ClickHouse` server default).
    pub query_timeout: Option<Duration>,
    /// Per-query thread cap. Applied as `max_threads` setting.
    /// `None` means the `ClickHouse` server default.
    pub query_max_threads: Option<u32>,
    /// Per-query memory ceiling in bytes. Applied as `max_memory_usage`
    /// setting. `None` means the `ClickHouse` server default.
    pub query_max_memory_bytes: Option<u64>,
    /// Topology of the server this config dials. Decides the engine family of
    /// any DDL a caller emits through this client.
    pub topology: Topology,
}

impl core::fmt::Debug for Config {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Config")
            .field("url", &self.url)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("query_timeout", &self.query_timeout)
            .field("query_max_threads", &self.query_max_threads)
            .field("query_max_memory_bytes", &self.query_max_memory_bytes)
            .field("topology", &self.topology)
            .finish()
    }
}

impl Config {
    /// Defaults: no auth, [`QueryBounds::default`], standalone topology.
    #[must_use]
    pub fn new(url: impl Into<String>, database: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            database: database.into(),
            user: None,
            password: None,
            query_timeout: None,
            query_max_threads: None,
            query_max_memory_bytes: None,
            topology: Topology::Standalone,
        }
        .with_query_bounds(QueryBounds::default())
    }

    #[must_use]
    pub fn with_auth(mut self, user: impl Into<String>, password: impl Into<String>) -> Self {
        self.user = Some(user.into());
        self.password = Some(password.into());
        self
    }

    #[must_use]
    pub fn with_query_timeout(mut self, timeout: Duration) -> Self {
        self.query_timeout = Some(timeout);
        self
    }

    #[must_use]
    pub fn with_query_bounds(mut self, bounds: QueryBounds) -> Self {
        self.query_timeout = Some(Duration::from_secs(bounds.timeout_secs.get()));
        self.query_max_threads = Some(bounds.max_threads.get());
        self.query_max_memory_bytes = Some(bounds.max_memory_bytes.get());
        self
    }

    /// For a user whose settings profile bounds each query and refuses a
    /// query that sends a setting (`readonly = 1`).
    #[must_use]
    pub fn without_query_bounds(mut self) -> Self {
        self.query_timeout = None;
        self.query_max_threads = None;
        self.query_max_memory_bytes = None;
        self
    }

    #[must_use]
    pub fn with_topology(mut self, topology: Topology) -> Self {
        self.topology = topology;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_config_bounds_every_query() {
        let cfg = Config::new("http://localhost:8123", "test_db");

        assert_eq!(cfg.url, "http://localhost:8123");
        assert_eq!(cfg.database, "test_db");
        assert!(cfg.user.is_none());
        assert!(cfg.password.is_none());
        assert_eq!(cfg.query_timeout, Some(Duration::from_secs(30)));
        assert_eq!(cfg.query_max_threads, Some(4));
        assert_eq!(cfg.query_max_memory_bytes, Some(1_610_612_736));
        assert_eq!(cfg.topology, Topology::Standalone);
    }

    #[test]
    fn bounds_the_config_omits_keep_the_library_default() -> Result<(), serde_json::Error> {
        let bounds: QueryBounds = serde_json::from_value(serde_json::json!({ "max_threads": 2 }))?;

        let defaults = QueryBounds::default();

        assert_eq!(bounds.max_threads.get(), 2);
        assert_eq!(bounds.timeout_secs, defaults.timeout_secs);
        assert_eq!(bounds.max_memory_bytes, defaults.max_memory_bytes);
        Ok(())
    }

    #[test]
    fn a_bound_the_server_cannot_run_refuses_to_load() {
        for json in [
            serde_json::json!({ "timeout_secs": 0 }),
            serde_json::json!({ "max_threads": 0 }),
            serde_json::json!({ "max_memory_bytes": 0 }),
            serde_json::json!({ "max_threads": -1 }),
            serde_json::json!({ "max_thread": 2 }),
        ] {
            assert!(
                serde_json::from_value::<QueryBounds>(json.clone()).is_err(),
                "should refuse: {json}"
            );
        }
    }

    #[test]
    fn with_auth_sets_credentials() {
        let cfg = Config::new("http://ch:8123", "insight").with_auth("admin", "secret");

        assert_eq!(cfg.user.as_deref(), Some("admin"));
        assert_eq!(cfg.password.as_deref(), Some("secret"));
    }

    #[test]
    fn custom_timeout() {
        let cfg =
            Config::new("http://ch:8123", "insight").with_query_timeout(Duration::from_mins(1));

        assert_eq!(cfg.query_timeout, Some(Duration::from_mins(1)));
    }

    #[test]
    fn a_profile_bounded_user_sends_no_bound() {
        let cfg = Config::new("http://ch:8123", "insight").without_query_bounds();

        assert!(cfg.query_timeout.is_none());
        assert!(cfg.query_max_threads.is_none());
        assert!(cfg.query_max_memory_bytes.is_none());
    }

    #[test]
    fn topology_travels_with_the_connection() {
        let cfg = Config::new("http://ch:8123", "insight")
            .with_topology(Topology::new(true, "insight_cluster"));

        assert_eq!(cfg.topology, Topology::Replicated);
    }

    #[test]
    fn debug_redacts_the_password_but_keeps_other_fields() {
        let cfg = Config::new("http://ch:8123", "insight").with_auth("admin", "s3cr3t");
        let rendered = format!("{cfg:?}");

        assert!(rendered.contains("<redacted>"), "password must be redacted");
        assert!(
            !rendered.contains("s3cr3t"),
            "raw password must never appear: {rendered}"
        );
        assert!(rendered.contains("admin"), "user is not secret");
        assert!(rendered.contains("http://ch:8123"));
    }
}
