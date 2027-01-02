#!/usr/bin/env bash
# Provision the per-tenant read quota `insight_tenant` on the service users.
# A tenant-bound read sends its tenant as `quota_key`. Each tenant spends one
# bucket across all the services. A statement without `quota_key` spends the
# bucket of its user.
# Idempotent. Off: the script drops the quota.
# Env: CLICKHOUSE_{URL,USER,PASSWORD} (admin), CLICKHOUSE_TENANT_QUOTA_ENABLED,
# CLICKHOUSE_TENANT_QUOTA_INTERVAL_SECS, CLICKHOUSE_TENANT_QUOTA_MAX_<LIMIT>,
# CLICKHOUSE_V3_READER_USER.
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)"
source "$SCRIPT_DIR/../lib/ch-exec.sh"

QUOTA=insight_tenant
reader_user="${CLICKHOUSE_V3_READER_USER:-insight_v3_reader}"
# provision-v3-access.sh creates no user under a name that is not an identifier.
case "${reader_user}" in *[^A-Za-z0-9_]*) reader_user=insight_v3_reader ;; esac
SERVICE_USERS=(presentation insight_v3 "${reader_user}" insight_identity insight_connectors insight_mcp)
# Each limit is `<quota resource>|<env suffix>`.
LIMITS=(
  "queries|QUERIES"
  "query_selects|QUERY_SELECTS"
  "result_rows|RESULT_ROWS"
  "read_rows|READ_ROWS"
  "read_bytes|READ_BYTES"
  "execution_time|EXECUTION_TIME_SECS"
)

drop_quota() {
  printf 'DROP QUOTA IF EXISTS %s' "${QUOTA}" | _ch_http_query >/dev/null
}

positive_integer() {
  [[ "$1" =~ ^[1-9][0-9]*$ ]]
}

if [[ "${CLICKHOUSE_TENANT_QUOTA_ENABLED:-false}" != "true" ]]; then
  drop_quota
  echo "  tenant quota off; ${QUOTA} dropped"
  exit 0
fi

interval="${CLICKHOUSE_TENANT_QUOTA_INTERVAL_SECS:-60}"
if ! positive_integer "${interval}"; then
  echo "  ERROR: CLICKHOUSE_TENANT_QUOTA_INTERVAL_SECS must be a positive integer, got '${interval}'" >&2
  exit 1
fi

maxima=()
for entry in "${LIMITS[@]}"; do
  IFS='|' read -r resource suffix <<< "${entry}"
  var="CLICKHOUSE_TENANT_QUOTA_MAX_${suffix}"
  value="${!var:-}"
  [[ -z "${value}" ]] && continue
  if ! positive_integer "${value}"; then
    echo "  ERROR: ${var} must be a positive integer, got '${value}'" >&2
    exit 1
  fi
  maxima+=("${resource} = ${value}")
done
if [[ ${#maxima[@]} -eq 0 ]]; then
  echo "  ERROR: the tenant quota is on, but no CLICKHOUSE_TENANT_QUOTA_MAX_* limit is set" >&2
  exit 1
fi

# INVARIANT: `TO` names only users that exist; the server refuses an unknown one.
# A user this install does not provision (the MCP reader, the v3 writer) is skipped.
names="$(printf "'%s'," "${SERVICE_USERS[@]}")"
present="$(ch_rows "SELECT name FROM system.users WHERE name IN (${names%,}) ORDER BY name FORMAT TSV")"
if [[ -z "${present}" ]]; then
  drop_quota
  echo "  WARN: the tenant quota is on, but no service user exists; ${QUOTA} dropped" >&2
  exit 0
fi
holders="$(printf '%s\n' "${present}" | sed 's/^/`/; s/$/`/' | paste -sd, -)"
limits="$(printf '%s\n' "${maxima[@]}" | paste -sd, -)"

# OR REPLACE converges a changed interval, which ALTER QUOTA would add beside
# the old one. The replace also refills every bucket.
printf 'CREATE QUOTA OR REPLACE %s KEYED BY client_key, user_name FOR INTERVAL %s second MAX %s TO %s' \
  "${QUOTA}" "${interval}" "${limits}" "${holders}" | _ch_http_query >/dev/null
echo "  ${QUOTA} ready: per ${interval}s, ${limits}; on $(printf '%s' "${present}" | paste -sd' ' -)"
