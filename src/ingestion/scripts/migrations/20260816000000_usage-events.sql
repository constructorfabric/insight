-- Product adoption events (#2573). Its own database: `presentation` is swept by
-- metric exports and customer extracts, which must never carry usage rows.
--
-- The tenant column is in the sort key, so ClickHouse cannot rename it. The
-- heal in lib/heal-usage-events-tenant-column.sh rebuilds an older table.


CREATE TABLE IF NOT EXISTS product_usage.usage_events (
    event_id          UUID DEFAULT generateUUIDv4(),
    ts                DateTime64(3, 'UTC') DEFAULT now64(3),
    insight_tenant_id UUID,
    person_id         UUID,
    session_id        String,
    event_name        LowCardinality(String),
    path              String,
    target            String,
    app_name          LowCardinality(String),
    app_version       String
) ENGINE = /*@@REPLICATED@@*/MergeTree
PARTITION BY toYYYYMM(ts)
ORDER BY (insight_tenant_id, ts, event_id);
