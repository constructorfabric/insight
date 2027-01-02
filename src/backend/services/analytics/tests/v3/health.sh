#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=SCRIPTDIR/host.sh
source "$(dirname "${BASH_SOURCE[0]}")/host.sh"
port="${INSIGHT_V3_CORE_TEST_PORT:-18086}"
clickhouse_url="${INSIGHT_V3_CORE_TEST_CLICKHOUSE_URL:-${INTEGRATION_TESTS_CLICKHOUSE_URL:-http://127.0.0.1:18123}}"
log_file="$(mktemp)"
pid=""

# Invoked by the EXIT trap below.
# shellcheck disable=SC2329
cleanup() {
  if [[ -n "$pid" ]]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -f "$log_file"
}
trap cleanup EXIT

database_url="${INTEGRATION_TESTS_V3_MARIADB_URL:-mysql://insight:insight@127.0.0.1:3306/insight_v3}"
identity_url="${INTEGRATION_TESTS_IDENTITY_URL:-http://identity.invalid}"

healthcheck() {
  local status
  status="$(curl --connect-timeout 2 --max-time 5 --silent \
    --output /dev/null --write-out '%{http_code}' "$1")" || return
  [[ "$status" == "200" ]]
}

# INVARIANT: the wait below covers startup only; the build stays outside it.
binary="$(host_binary)"
host_env "$database_url" "$clickhouse_url" \
  "${INTEGRATION_TESTS_CLICKHOUSE_USER:-insight}" "${INTEGRATION_TESTS_CLICKHOUSE_PASSWORD:-insight}" "$identity_url"

"${HOST_ENV[@]}" "APP__gears__api_gateway__config__bind_addr=127.0.0.1:$port" \
  "$binary" --config "$HOST_CONFIG" migrate >"$log_file" 2>&1 || { cat "$log_file"; exit 1; }
"${HOST_ENV[@]}" "APP__gears__api_gateway__config__bind_addr=127.0.0.1:$port" \
  "$binary" --config "$HOST_CONFIG" run >"$log_file" 2>&1 &
pid=$!

for _ in {1..240}; do
  if ! kill -0 "$pid" 2>/dev/null; then
    cat "$log_file"
    exit 1
  fi

  if healthcheck "http://127.0.0.1:$port/health" && \
     healthcheck "http://127.0.0.1:$port/healthz"; then
    exit 0
  fi

  sleep 0.25
done

echo "analytics with the insight-v3-core gear did not answer /health and /healthz within 60 s." >&2
cat "$log_file"
exit 1
