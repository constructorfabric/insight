-- insight_v3_rw: the insight-v3-core dataset store. A declare creates its
-- table and a delete drops it, on the request path.

CREATE ROLE IF NOT EXISTS insight_v3_rw;

GRANT SELECT, INSERT, CREATE TABLE, DROP TABLE ON insight_datasets.* TO insight_v3_rw;
-- The migration sets the insert deduplication window on each dataset table.
GRANT ALTER MODIFY SETTING ON insight_datasets.* TO insight_v3_rw;
-- The migration syncs every replica before the heal reads a dataset table.
GRANT SYSTEM SYNC REPLICA ON insight_datasets.* TO insight_v3_rw;
-- Permits only the ON CLUSTER form of statements that this role holds.
GRANT CLUSTER ON *.* TO insight_v3_rw;
