use uuid::Uuid;

pub(crate) const URL_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_URL";

pub(crate) fn client_or_skip() -> Option<insight_clickhouse::Client> {
    let url = std::env::var(URL_VAR).unwrap_or_default();
    if url.is_empty() {
        eprintln!("skipping: {URL_VAR} not set");
        return None;
    }
    let mut config = insight_clickhouse::Config::new(url, "default");
    if let (Ok(user), Ok(password)) = (
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER"),
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD"),
    ) && !user.is_empty()
    {
        config = config.with_auth(user, password);
    }
    Some(insight_clickhouse::Client::new(config))
}

#[derive(Debug)]
pub(crate) struct Observation<'a> {
    pub(crate) tenant: Uuid,
    pub(crate) source_key: &'a str,
    pub(crate) measure_key: &'a str,
    pub(crate) person: Uuid,
    pub(crate) metric_date: &'a str,
    pub(crate) value: f64,
}

pub(crate) async fn create_observation_table(
    ch: &insight_clickhouse::Client,
    table: &str,
    rows: &[Observation<'_>],
) -> anyhow::Result<()> {
    ch.system_query(&format!(
        "CREATE TABLE {table} (insight_tenant_id UUID, source_key String, entity_type String, \
         entity_id String, metric_date Date, measure_key String, observed_at DateTime64(3), \
         value Float64, subject_key Nullable(String), \
         dimensions Array(Tuple(key String, value String, label Nullable(String)))) \
         ENGINE = MergeTree ORDER BY insight_tenant_id"
    ))
    .execute()
    .await?;
    for row in rows {
        ch.system_query(&format!(
            "INSERT INTO {table} VALUES (?, ?, 'person', ?, ?, ?, now64(3), ?, NULL, [])"
        ))
        .bind(row.tenant.to_string())
        .bind(row.source_key)
        .bind(row.person.to_string())
        .bind(row.metric_date)
        .bind(row.measure_key)
        .bind(row.value)
        .execute()
        .await?;
    }
    Ok(())
}
