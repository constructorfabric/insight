-- One row for each connector instance that reconcile removed. `union_by_tag` leaves the rows
-- of these instances out of silver. `removed` is false again when an operator configures the
-- instance again. `rebuilt_at` is NULL until a rebuild took the rows out of silver and gold.
--
-- INVARIANT: no TTL. Without its record, the data of a removed instance counts again.
--
-- Spec: docs/components/backend/connectors/specs/management/SPEC.md.
CREATE TABLE IF NOT EXISTS ingestion_history.connector_removals (
    insight_tenant_id String,
    connector         String,
    source_id         String,
    removed           Bool,
    removed_at        DateTime64(3, 'UTC'),
    rebuilt_at        Nullable(DateTime64(3, 'UTC')),
    _version          UInt64
) ENGINE = /*@@REPLICATED@@*/ReplacingMergeTree(_version)
ORDER BY (insight_tenant_id, connector, source_id);
