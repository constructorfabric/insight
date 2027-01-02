# shellcheck shell=bash
# The analytics binary hosts the insight-v3-core gear. The live tests start it with these helpers:
#   host_binary                  build analytics; print the path of its binary
#   host_env <v3 database url> <clickhouse url> <clickhouse user> <clickhouse password> <identity url>
#                                set HOST_ENV: `env` and the settings of both gears, v3 on
# An empty ClickHouse user leaves the user of the config.

HOST_BACKEND_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../../.." && pwd)"
# shellcheck disable=SC2034
HOST_CONFIG="${HOST_BACKEND_DIR}/services/analytics/config/insight.yaml"
# INVARIANT: the route_prefix of the insight-v3-core gear in HOST_CONFIG.
# shellcheck disable=SC2034
HOST_V3_PREFIX=/v3

host_binary() {
  cargo build --quiet --message-format=json-render-diagnostics \
    --manifest-path "${HOST_BACKEND_DIR}/Cargo.toml" --package analytics --bin analytics |
    jq -r 'select(.reason == "compiler-artifact" and .executable != null) | .executable'
}

host_env() {
  local v3_database_url="$1" clickhouse_url="$2" clickhouse_user="$3" clickhouse_password="$4" identity_url="$5"
  local gear reports_dir
  reports_dir="$(mktemp -d)"
  # INVARIANT: the analytics gear keeps its own migration ledger, so it needs a database beside the v3 one.
  HOST_ENV=(
    env
    "APP__gears__analytics__config__database_url=${v3_database_url%/*}/analytics"
    "APP__gears__analytics__config__identity_url=${identity_url}"
    "APP__gears__analytics__config__reports__temp_dir=${reports_dir}"
    "APP__gears__insight_v3_core__config__enabled=true"
    "APP__gears__insight_v3_core__config__database_url=${v3_database_url}"
    "APP__gears__insight_v3_core__config__identity_url=${identity_url}"
    "APP__gears__insight_v3_core__config__tenant_id=${INTEGRATION_TESTS_TENANT_ID:-00000000-0000-4000-8000-000000000001}"
  )
  for gear in analytics insight_v3_core; do
    HOST_ENV+=("APP__gears__${gear}__config__clickhouse_url=${clickhouse_url}")
    if [[ -n "${clickhouse_user}" ]]; then
      HOST_ENV+=(
        "APP__gears__${gear}__config__clickhouse_user=${clickhouse_user}"
        "APP__gears__${gear}__config__clickhouse_password=${clickhouse_password}"
      )
    fi
  done
  if [[ -n "${clickhouse_user}" ]]; then
    HOST_ENV+=(
      "APP__gears__insight_v3_core__config__clickhouse_query_user=${clickhouse_user}"
      "APP__gears__insight_v3_core__config__clickhouse_query_password=${clickhouse_password}"
    )
  fi
}
