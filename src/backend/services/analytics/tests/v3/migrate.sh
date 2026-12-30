#!/usr/bin/env bash
# Apply the migrations of analytics and its insight-v3-core gear to the live-test databases.
set -euo pipefail

# shellcheck source=SCRIPTDIR/host.sh
source "$(dirname "${BASH_SOURCE[0]}")/host.sh"

host_env "${INTEGRATION_TESTS_V3_MARIADB_URL:?}" "${INTEGRATION_TESTS_CLICKHOUSE_URL:?}" \
  "${INTEGRATION_TESTS_CLICKHOUSE_USER:-}" "${INTEGRATION_TESTS_CLICKHOUSE_PASSWORD:-}" \
  "${INTEGRATION_TESTS_IDENTITY_URL:-http://identity.invalid}"
"${HOST_ENV[@]}" "$(host_binary)" --config "$HOST_CONFIG" migrate
