#!/usr/bin/env bash
# Provision presentation query-path access: the read-only
# `presentation_ro` role (presentation-role.sql) + the grant-less `presentation`
# user analytics connects as. Called by apply-ch-migrations.sh. Idempotent.
# Guarded: skips (non-fatal) without access_management or without a user password.
# Env: CLICKHOUSE_{URL,USER,PASSWORD} (admin), CLICKHOUSE_PRESENTATION_PASSWORD (optional).
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)"
source "$SCRIPT_DIR/../lib/ch-exec.sh"

# CREATE ROLE fails without access_management.
if ! printf 'CREATE ROLE IF NOT EXISTS presentation_ro' | _ch_http_query >/dev/null 2>&1; then
  echo "  WARN: admin lacks access_management; skipping presentation access (see bootstrap-db/README.md)"
  exit 0
fi

run_ch < "$SCRIPT_DIR/presentation-role.sql"
# Gold lives in the app database, which the operator names.
if [[ -n "${CLICKHOUSE_DATABASE:-}" ]]; then
  printf 'GRANT SELECT ON %s.* TO presentation_ro' "$(ch_identifier "${CLICKHOUSE_DATABASE}")" | _ch_http_query >/dev/null
fi
echo "  presentation_ro role ready"

if [[ -z "${CLICKHOUSE_PRESENTATION_PASSWORD:-}" ]]; then
  echo "  NOTE: CLICKHOUSE_PRESENTATION_PASSWORD unset; role only (no presentation user)"
  exit 0
fi

# Grant-less user: every privilege comes via presentation_ro. ALTER converges
# the password on warm clusters (rotation-safe).
password="$(ch_string_literal "${CLICKHOUSE_PRESENTATION_PASSWORD}")"
printf 'CREATE USER IF NOT EXISTS presentation IDENTIFIED BY %s' "${password}" | _ch_http_query >&2
printf 'ALTER USER presentation IDENTIFIED BY %s' "${password}" | _ch_http_query >&2
run_ch <<SQL
GRANT presentation_ro TO presentation;
ALTER USER presentation DEFAULT ROLE presentation_ro;
SQL
echo "  presentation user ready"
