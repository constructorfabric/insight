CREATE ROLE IF NOT EXISTS insight_reconcile_rw;

GRANT SELECT, INSERT, ALTER UPDATE ON ingestion_history.sync_events TO insight_reconcile_rw;
GRANT SELECT, INSERT ON ingestion_history.connector_removals TO insight_reconcile_rw;
GRANT SELECT ON bronze_*.* TO insight_reconcile_rw;
