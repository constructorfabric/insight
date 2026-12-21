-- presentation_ro: read-only-by-construction role for the presentation query
-- path. Contract = SELECT only; `presentation` = SELECT/INSERT/CREATE;
-- `product_usage` = SELECT/INSERT only, `ingestion_history` = SELECT only,
-- both with DDL owned by a migration;
-- no DROP/ALTER/TRUNCATE anywhere. Idempotent. Needs an admin with
-- access_management (compose/e2e/bitnami already have it; see README.md).
-- Spec: docs/domain/presentation-layer/specs.
-- The grant-less `presentation` user that carries this role is created by
-- provision-presentation-access.sh (needs a password → not static DDL).

CREATE ROLE IF NOT EXISTS presentation_ro;

-- Contract (read-only): silver + identity + gold in `insight`.
GRANT SELECT ON silver.* TO presentation_ro;
GRANT SELECT ON identity.* TO presentation_ro;
GRANT SELECT ON insight.* TO presentation_ro;

-- presentation (writable): no destructive DDL.
-- INVARIANT: no bare CREATE: it includes CREATE DATABASE, and create-databases.sh owns the database.
GRANT SELECT, INSERT, CREATE TABLE, CREATE VIEW, CREATE DICTIONARY ON presentation.* TO presentation_ro;
-- INVARIANT: repairs releases without #4445 (main before 0.7.253); delete once every CH_FLOOR_RELEASES release runs it.
REVOKE CREATE DATABASE ON presentation.* FROM presentation_ro;

-- product_usage (append-only): adoption events. No CREATE — the table
-- comes from migrations/20260816000000_usage-events.sql. SELECT serves the
-- admin-gated usage summary; analytics checks the admin role itself for reads
-- of this database that arrive by any other route.
GRANT SELECT, INSERT ON product_usage.* TO presentation_ro;

-- ingestion_history (read-only): connector sync history. The reconcile sweep
-- writes it as its own user, so this role takes SELECT and nothing else — not
-- INSERT, not CREATE. Its DDL comes from
-- migrations/20260827000000_connector-sync-history.sql. The grant lands before
-- the database exists on a fresh install (apply-ch-migrations.sh provisions the
-- role first); ClickHouse grants by name, so that ordering is fine.
GRANT SELECT ON ingestion_history.* TO presentation_ro;

-- bronze (read-only): the ingestion-intensity view
-- (gold/bronze_insert_events.sql) is `merge(REGEXP('^bronze_'), '.*')`, which
-- resolves through the caller's grants: an ungranted bronze database fails the
-- whole query. The wildcard (ClickHouse 24.10+) covers a connector added after
-- the last deploy. query_gate.rs refuses caller SQL that names a bronze database.
GRANT SELECT ON bronze_*.* TO presentation_ro;
