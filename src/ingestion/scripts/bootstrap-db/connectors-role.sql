-- insight_connectors_ro: the connectors service. SELECT only. The bronze view
-- reads through `merge()`, which resolves through the caller's grants.

CREATE ROLE IF NOT EXISTS insight_connectors_ro;

GRANT SELECT ON ingestion_history.sync_events TO insight_connectors_ro;
GRANT SELECT ON ingestion_history.connector_removals TO insight_connectors_ro;
GRANT SELECT ON bronze_*.* TO insight_connectors_ro;
GRANT SELECT ON system.query_log TO insight_connectors_ro;
