-- insight_v3_ro: the query path of insight-v3-core metrics. SELECT on every
-- database except bronze, staging and the system databases; the
-- grant-less `insight_v3_reader` user that carries it is created by
-- provision-v3-access.sh (needs a password -> not static DDL).
--
-- Bronze and staging may hold uncleaned data, so no metric reads them. The revoke has a
-- wildcard, so a bronze database a connector adds later is closed too. Every
-- other table a metric reads must carry `insight_tenant_id`: the service checks
-- the column and `Client::scoped` filters by it.

CREATE ROLE IF NOT EXISTS insight_v3_ro;

-- INVARIANT: a GRANT adds to what the role holds, so the role starts from
-- none and every deploy converges it to the statements below.
REVOKE ALL ON *.* FROM insight_v3_ro;

GRANT SELECT ON *.* TO insight_v3_ro;
REVOKE SELECT ON bronze*.* FROM insight_v3_ro;
REVOKE SELECT ON staging.* FROM insight_v3_ro;
REVOKE SELECT ON system.* FROM insight_v3_ro;
REVOKE SELECT ON INFORMATION_SCHEMA.* FROM insight_v3_ro;
REVOKE SELECT ON information_schema.* FROM insight_v3_ro;
