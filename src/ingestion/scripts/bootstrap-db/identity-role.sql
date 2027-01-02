-- insight_identity_rw: identity-resolution. The table wildcard limits writes
-- to `identity_persons` and its staging tables; dbt owns the other relations.

CREATE ROLE IF NOT EXISTS insight_identity_rw;

GRANT SELECT ON identity.identity_inputs TO insight_identity_rw;
GRANT SELECT, INSERT, CREATE TABLE, DROP TABLE, ALTER DELETE ON identity.identity_persons* TO insight_identity_rw;
-- On a cluster the persons sync sizes its quorum insert from the replica count.
GRANT SELECT(database, table, active_replicas) ON system.replicas TO insight_identity_rw;
