#!/usr/bin/env bash
# One grant-less ClickHouse user per service, each with the role in its
# `<name>-role.sql`. Idempotent. A user is skipped while its password is unset.
# Env: CLICKHOUSE_{URL,USER,PASSWORD} (admin), CLICKHOUSE_DATABASE,
# CLICKHOUSE_SYNC_USER, and the password variable of each entry in SERVICE_USERS.
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)"
source "$SCRIPT_DIR/../lib/ch-exec.sh"

: "${CLICKHOUSE_DATABASE:?CLICKHOUSE_DATABASE must be set (the Insight app database)}"
app_database="$(ch_identifier "${CLICKHOUSE_DATABASE}")"

# user | role | role file | password variable | reads across replicas | app database table it reads
SERVICE_USERS=(
  "insight_connectors|insight_connectors_ro|connectors-role.sql|CLICKHOUSE_CONNECTORS_PASSWORD|remote|bronze_insert_events"
  "insight_v3|insight_v3_rw|v3-writer-role.sql|CLICKHOUSE_V3_PASSWORD|local|"
  "insight_identity|insight_identity_rw|identity-role.sql|CLICKHOUSE_IDENTITY_PASSWORD|local|"
  "insight_reconcile|insight_reconcile_rw|reconcile-role.sql|CLICKHOUSE_RECONCILE_PASSWORD|remote|"
)

# SAFETY: the query log holds the query text of every user and tenant. The
# run-history observer needs only the sync stages, which run as the sync user.
# Internal queries log an empty user, so no sync user must match no row.
query_log_filter() {
  if [[ -z "${CLICKHOUSE_SYNC_USER:-}" ]]; then
    printf '0'
    return
  fi
  printf 'user = %s' "$(ch_string_literal "${CLICKHOUSE_SYNC_USER}")"
}

provision_service_user() {
  local user="$1" role="$2" role_file="$3" password_var="$4" reach="$5" app_table="$6"
  local secret="${!password_var:-}"

  if [[ -z "${secret}" ]]; then
    echo "  NOTE: ${password_var} is not set. The script skips ${user}."
    return 0
  fi

  run_ch < "$SCRIPT_DIR/${role_file}"
  # The operator names the app database, so a role file cannot.
  if [[ -n "${app_table}" ]]; then
    printf 'GRANT SELECT ON %s.%s TO %s' "${app_database}" "${app_table}" "${role}" | _ch_http_query >/dev/null
  fi
  # INVARIANT: the policy stands before the role reaches its user.
  if [[ "${role}" == insight_connectors_ro ]]; then
    printf 'CREATE ROW POLICY OR REPLACE insight_connectors_query_log ON system.query_log FOR SELECT USING %s TO insight_connectors_ro' \
      "$(query_log_filter)" | _ch_http_query >/dev/null
  fi
  # clusterAllReplicas() needs REMOTE.
  if [[ "${reach}" == "remote" ]] && ch_cluster_mode; then
    printf 'GRANT REMOTE ON *.* TO %s' "${role}" | _ch_http_query >/dev/null
  fi

  local password
  password="$(ch_string_literal "${secret}")"
  printf 'CREATE USER IF NOT EXISTS %s IDENTIFIED BY %s' "${user}" "${password}" | _ch_http_query >&2
  printf 'ALTER USER %s IDENTIFIED BY %s' "${user}" "${password}" | _ch_http_query >&2
  run_ch <<SQL
GRANT ${role} TO ${user};
ALTER USER ${user} DEFAULT ROLE ${role};
SQL
  echo "  ${user} ready (${role})"
}

for entry in "${SERVICE_USERS[@]}"; do
  IFS='|' read -r user role role_file password_var reach app_table <<< "${entry}"
  provision_service_user "${user}" "${role}" "${role_file}" "${password_var}" "${reach}" "${app_table}"
done
