#!/usr/bin/env bash
# start-clickhouse.sh <container-name> [<host-port>] — bring up one throwaway
# ClickHouse for the field-parity lane and wait until it answers queries. The
# HTTP port is 8123 unless a second argument names another host port.
#
# Same version production runs (CLICKHOUSE_SERVER_IMAGE from
# scripts/bootstrap-db/pins.env, loaded into the job env), and the same flags the
# local recipe in scripts/bootstrap-db/README.md uses:
#
#   CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 — lets the `insight` admin run
#     CREATE ROLE / CREATE USER / GRANT, which bootstrap-db needs to provision
#     the read-only `presentation_ro` role. The official image
#     disables it; both compose stacks and the bitnami prod admin have it.
#
# Plus a memory limit: ClickHouse sizes itself from the RAM it can see, which
# for an unbounded container is the whole machine it shares with the rest of
# the job. CLICKHOUSE_MEM_LIMIT raises it for a lane that reports
# MEMORY_LIMIT_EXCEEDED; the config.d file keeps the server's own cap under
# whatever that limit is.
#
# Called once per phase: the lane deliberately builds each phase on a virgin
# cluster (see the workflow header).
set -euo pipefail

NAME="${1:?usage: start-clickhouse.sh <container-name> [<host-port>]}"
PORT="${2:-8123}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"

: "${CLICKHOUSE_SERVER_IMAGE:?CLICKHOUSE_SERVER_IMAGE must be set (from pins.env)}"
: "${CLICKHOUSE_USER:?CLICKHOUSE_USER must be set}"
: "${CLICKHOUSE_PASSWORD:?CLICKHOUSE_PASSWORD must be set}"
: "${CLICKHOUSE_DATABASE:?CLICKHOUSE_DATABASE must be set}"

docker run -d --name "${NAME}" -p "${PORT}:8123" \
  --memory "${CLICKHOUSE_MEM_LIMIT:-3g}" \
  -v "${REPO_ROOT}/deploy/compose/clickhouse-memory.xml:/etc/clickhouse-server/config.d/memory.xml:ro" \
  -e CLICKHOUSE_USER \
  -e CLICKHOUSE_PASSWORD \
  -e "CLICKHOUSE_DB=${CLICKHOUSE_DATABASE}" \
  -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 \
  "${CLICKHOUSE_SERVER_IMAGE}"

for _ in $(seq 1 60); do
  if curl -sS --fail-with-body "http://localhost:${PORT}/" \
      -H "X-ClickHouse-User: ${CLICKHOUSE_USER}" \
      -H "X-ClickHouse-Key: ${CLICKHOUSE_PASSWORD}" \
      --data-binary 'SELECT 1' >/dev/null 2>&1; then
    echo -n "${NAME}: ready, memory budget "
    curl -sS --fail-with-body "http://localhost:${PORT}/" \
      -H "X-ClickHouse-User: ${CLICKHOUSE_USER}" \
      -H "X-ClickHouse-Key: ${CLICKHOUSE_PASSWORD}" \
      --data-binary "SELECT formatReadableSize(toUInt64(value)) FROM system.server_settings WHERE name = 'max_server_memory_usage'" \
      || echo "unknown"
    exit 0
  fi
  sleep 1
done

echo "::error title=ClickHouse did not start::${NAME} never answered SELECT 1 within 60s"
docker logs --tail 100 "${NAME}" || true
exit 1
