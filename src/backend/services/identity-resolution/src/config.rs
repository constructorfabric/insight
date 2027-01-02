use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityPolicy {
    #[default]
    OrgChart,
    Flat,
}

impl VisibilityPolicy {
    #[must_use]
    pub fn is_flat(self) -> bool {
        matches!(self, Self::Flat)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct GearConfig {
    pub database_url: SecretString,
    pub org_chart_source_type: String,
    pub roster_source_type: String,
    pub expand_subordinates: bool,
    pub max_depth: usize,
    pub clickhouse_url: String,
    pub clickhouse_database: String,
    pub clickhouse_user: String,
    pub clickhouse_password: SecretString,
    pub clickhouse_cluster_mode: bool,
    pub clickhouse_cluster_name: String,
    pub clickhouse_query: insight_clickhouse::QueryBounds,
    pub tenant_default_id: String,
    pub visibility_policy: VisibilityPolicy,
    pub audit: insight_audit::AuditConfig,
}

impl GearConfig {
    #[must_use]
    pub fn topology(&self) -> insight_clickhouse::Topology {
        insight_clickhouse::Topology::new(
            self.clickhouse_cluster_mode,
            &self.clickhouse_cluster_name,
        )
    }

    #[must_use]
    pub fn clickhouse_config(&self) -> insight_clickhouse::Config {
        let config =
            insight_clickhouse::Config::new(&self.clickhouse_url, &self.clickhouse_database)
                .with_query_bounds(self.clickhouse_query)
                .with_topology(self.topology());
        if self.clickhouse_user.is_empty() {
            return config;
        }

        config.with_auth(
            &self.clickhouse_user,
            self.clickhouse_password.expose_secret(),
        )
    }
}

impl Default for GearConfig {
    fn default() -> Self {
        Self {
            database_url: SecretString::default(),
            org_chart_source_type: "bamboohr".to_owned(),
            roster_source_type: String::new(),
            expand_subordinates: true,
            max_depth: 16,
            clickhouse_url: String::new(),
            clickhouse_database: "identity".to_owned(),
            clickhouse_user: String::new(),
            clickhouse_password: SecretString::default(),
            clickhouse_cluster_mode: false,
            clickhouse_cluster_name: String::new(),
            clickhouse_query: insight_clickhouse::QueryBounds::default(),
            tenant_default_id: String::new(),
            visibility_policy: VisibilityPolicy::OrgChart,
            audit: insight_audit::AuditConfig::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(json: serde_json::Value) -> Result<GearConfig, serde_json::Error> {
        serde_json::from_value(json)
    }

    #[test]
    fn an_absent_policy_reads_as_org_chart() -> anyhow::Result<()> {
        let config = config(serde_json::json!({}))?;

        assert_eq!(config.visibility_policy, VisibilityPolicy::OrgChart);
        Ok(())
    }

    #[test]
    fn each_policy_is_named_as_the_wire_names_it() -> anyhow::Result<()> {
        for (value, expected) in [
            ("org_chart", VisibilityPolicy::OrgChart),
            ("flat", VisibilityPolicy::Flat),
        ] {
            let config = config(serde_json::json!({ "visibility_policy": value }))?;

            assert_eq!(config.visibility_policy, expected, "for: {value}");
        }
        Ok(())
    }

    #[test]
    fn a_value_that_is_not_a_policy_refuses_to_load() {
        for value in ["Flat", "FLAT", "flatt", "", "org-chart"] {
            assert!(
                config(serde_json::json!({ "visibility_policy": value })).is_err(),
                "should refuse: {value:?}"
            );
        }
    }

    #[test]
    fn an_absent_audit_section_reads_as_the_disabled_default() -> anyhow::Result<()> {
        let config = config(serde_json::json!({}))?;

        assert!(config.audit.brokers.is_empty());
        assert_eq!(config.audit.topic, insight_audit::DEFAULT_TOPIC);
        Ok(())
    }

    #[test]
    fn the_audit_brokers_reach_the_producer_config() -> anyhow::Result<()> {
        let config = config(serde_json::json!({
            "audit": { "brokers": "redpanda:9092", "retention_ms": 0, "replication_factor": 3 },
        }))?;

        assert_eq!(config.audit.brokers, "redpanda:9092");
        assert_eq!(config.audit.retention_ms, 0);
        assert_eq!(config.audit.replication_factor, 3);
        assert!(
            serde_json::from_value::<GearConfig>(serde_json::json!({ "audit": { "broker": "x" } }))
                .is_err(),
            "a misspelt audit key must refuse to load"
        );
        Ok(())
    }

    #[test]
    fn only_the_flat_policy_reports_itself_flat() {
        assert!(VisibilityPolicy::Flat.is_flat());
        assert!(!VisibilityPolicy::OrgChart.is_flat());
    }

    #[test]
    fn an_install_that_says_nothing_is_a_standalone_single_node() -> anyhow::Result<()> {
        let config = config(serde_json::json!({}))?;

        assert_eq!(config.topology(), insight_clickhouse::Topology::Standalone);
        Ok(())
    }

    #[test]
    fn the_configured_query_bounds_reach_the_clickhouse_client() -> anyhow::Result<()> {
        let config = config(serde_json::json!({
            "clickhouse_query": { "timeout_secs": 300, "max_threads": 2, "max_memory_bytes": 1_073_741_824_u64 },
        }))?;

        let client = config.clickhouse_config();

        assert_eq!(
            client.query_timeout,
            Some(std::time::Duration::from_secs(300))
        );
        assert_eq!(client.query_max_threads, Some(2));
        assert_eq!(client.query_max_memory_bytes, Some(1_073_741_824));
        Ok(())
    }

    #[test]
    fn the_operators_pair_reaches_the_writer_as_one_topology() -> anyhow::Result<()> {
        let config = config(serde_json::json!({
            "clickhouse_cluster_mode": true,
            "clickhouse_cluster_name": "insight_cluster",
        }))?;

        assert_eq!(config.topology(), insight_clickhouse::Topology::Replicated);
        Ok(())
    }
}
