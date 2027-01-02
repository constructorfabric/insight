#!/usr/bin/env bash
# Create every ClickHouse database this release owns and the table of connector
# removals, and provision the access that reads them.
#
# THE creation site: the deploy hook, the chart's pre-install Job and the
# compose bootstrap all run this, and every migration and dbt hook may assume
# its database already stands.
#
# Epic #2010 puts the cluster fork on this one statement: inside a `Replicated`
# database every later DDL is logged in Keeper and replayed on every replica,
# so no relation in one of these databases carries an `ON CLUSTER` clause.
# That holds only while this stays the only site. Replaying the DDL is not
# replicating the rows, though — a table still states its own `Replicated*`
# engine, which is why the dbt models and the numbered migrations render a
# prefix from the same flag.
#
# Bronze is not here and will not be. `bronze_*` is created by
# destination-clickhouse at sync time from the connector's own catalogue, and
# its topology travels with the destination config. It stays an Atomic
# database that replays nothing, so a heal or migration that touches a bronze
# relation is the one place a clause is emitted (apply-ch-migrations.sh,
# `/*@@ON_CLUSTER@@*/`).
#
# The grants run from here on purpose: a role is granted on a database by name
# long before that database exists (see bootstrap-db/presentation-role.sql), so
# running them together is the only way the two are read together.
#
# Idempotent — `IF NOT EXISTS` throughout, every provisioning script re-runnable
# — so a warm upgrade re-runs this as a no-op.
#
# Required env (same contract as apply-ch-migrations.sh, via lib/ch-exec.sh):
#   CLICKHOUSE_URL       e.g. http://ch-host:8123
#   CLICKHOUSE_USER, CLICKHOUSE_PASSWORD
#   CLICKHOUSE_DATABASE  the Insight app database
#
# Optional env:
#   CLICKHOUSE_CLUSTER_MODE  true -> the DDL emitted here replicates
#   CLICKHOUSE_CLUSTER_NAME  the cluster the ON CLUSTER clause names
#   CLICKHOUSE_PROVISION_ACCESS  false -> no role or user is created or
#                            revoked here; the operator provisions them
#                            (clickhouse.provisionAccess)
#   MCP_ENABLED / SQL_API_ENABLED  provision the MCP SQL-explorer reader
#   INSIGHT_V3_CORE_ENABLED  provision the custom assistant's reader
#   CLICKHOUSE_STRIP_DISABLED_ACCESS  false -> leave the access of a disabled
#                            insight-v3-core for a later run to strip
#   CLICKHOUSE_{CONNECTORS,V3,IDENTITY,RECONCILE}_PASSWORD  provision that
#                            service's own user (bootstrap-db/provision-service-users.sh)
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)"

: "${CLICKHOUSE_DATABASE:?CLICKHOUSE_DATABASE must be set (the Insight app database)}"

source "$SCRIPT_DIR/lib/ch-topology.sh"
source "$SCRIPT_DIR/lib/warehouse-floor.sh"

# The app database holds gold and is named by the operator; the rest are fixed.
# `staging` and `silver` are the dbt layers, `identity` the resolver's inputs
# and its persons mirror, `config` the operator-authored mappings dbt reads as
# sources, `presentation` the writable namespace for saved results,
# `product_usage` adoption events, `ingestion_history` what the sweep
# copies out of the data mover, `insight_datasets` the record tables
# insight-v3-core declares a dataset into, `dbt_test__audit` the failing rows
# a `store_failures` test keeps.
DATABASES=(
  "${CLICKHOUSE_DATABASE}"
  staging
  silver
  identity
  config
  presentation
  product_usage
  ingestion_history
  insight_datasets
  dbt_test__audit
)

# INVARIANT: before the topology guard, which would tell the operator to drop the whole database.
ch_assert_no_tenant_copies

# Nothing is created or granted until the server can serve the topology the
# install declared: Keeper for the database engine below, a replicated access
# backend for the roles further down, and no database already standing with the
# wrong engine. A standalone install is checked too, in the one direction that
# loses data (see lib/ch-topology.sh).
ch_assert_topology "${DATABASES[@]}"

ON_CLUSTER="$(ch_on_cluster)"

echo "=== Creating databases${ON_CLUSTER:+ (${ON_CLUSTER})} ==="
for database in "${DATABASES[@]}"; do
  echo "  ${database}"
  printf 'CREATE DATABASE IF NOT EXISTS `%s` %s %s' \
    "${database}" "${ON_CLUSTER}" "$(ch_database_engine "${database}")" | run_ch
done

# INVARIANT: here and not with the other migrations, which run after the upgrade. A
# transform of the new release can run before them, and every silver union reads this table.
echo "=== Creating the table of connector removals ==="
ch_render_topology < "$SCRIPT_DIR/migrations/20261222000000_connector-removals.sql" | run_ch

# INVARIANT: skipped as one block when access is the operator's — a deploy
# that creates no role must revoke none either.
provision_access() {
  echo "=== Provisioning presentation access (role + grant-less user) (#1963/#1964) ==="
  bash "$SCRIPT_DIR/bootstrap-db/provision-presentation-access.sh"

  if [[ -n "${CLICKHOUSE_SYNC_USER:-}" ]]; then
    bash "$SCRIPT_DIR/bootstrap-db/provision-sync-access.sh"
  fi

  # Gated like the MCP reader below: `insight_v3_ro` reads every table,
  # and an installation that never runs the custom assistant has no use for a
  # role that can.
  if [[ "${INSIGHT_V3_CORE_ENABLED:-false}" == "true" ]]; then
    echo "=== Provisioning insight-v3-core query access (grant-less reader) ==="
    bash "$SCRIPT_DIR/bootstrap-db/provision-v3-access.sh"
  elif [[ "${CLICKHOUSE_STRIP_DISABLED_ACCESS:-true}" == "true" ]]; then
    echo "=== insight-v3-core disabled; stripping the assistant's read ==="
    bash "$SCRIPT_DIR/bootstrap-db/revoke-v3-access.sh"
  else
    echo "=== insight-v3-core disabled; the post-upgrade hook strips its access after the upgrade succeeds ==="
  fi

  echo "=== Provisioning one user per service (connectors, insight-v3-core, identity-resolution, reconcile) ==="
  # INVARIANT: a disabled insight-v3-core gets no dataset writer back after the strip above.
  if [[ "${INSIGHT_V3_CORE_ENABLED:-false}" == "true" ]]; then
    bash "$SCRIPT_DIR/bootstrap-db/provision-service-users.sh"
  else
    CLICKHOUSE_V3_PASSWORD="" bash "$SCRIPT_DIR/bootstrap-db/provision-service-users.sh"
  fi

  if [[ "${MCP_ENABLED:-false}" == "true" || "${SQL_API_ENABLED:-false}" == "true" ]]; then
    echo "=== Provisioning MCP SQL explorer access ==="
    bash "$SCRIPT_DIR/bootstrap-db/provision-mcp-access.sh"
  else
    echo "=== MCP SQL explorer disabled; skipping access provisioning ==="
  fi

  echo "=== Provisioning grafana access (SELECT-only role + grant-less user) (#2888) ==="
  bash "$SCRIPT_DIR/bootstrap-db/provision-grafana-access.sh"

  # INVARIANT: after every service user above; the quota names only users that exist.
  echo "=== Provisioning the per-tenant read quota (#4391) ==="
  bash "$SCRIPT_DIR/bootstrap-db/provision-tenant-quota.sh"
}

if ch_provision_access; then
  provision_access
else
  echo "=== Access provisioning is off (clickhouse.provisionAccess: false); roles and users are the operator's ==="
fi
