#!/usr/bin/env bash
# product_usage.usage_events named its tenant column `tenant_id`. The column is
# the first column of the sort key, and ClickHouse cannot rename a key column.
# The heal copies the table into the shape of its migration, counts the copy
# against the original, swaps the copy in, counts again, and only then drops
# the original. Rows that arrive in the original during the copy are carried
# over after the swap. The copy runs one monthly partition per request: the
# table has no TTL, and a cluster request stops at CH_HTTP_MAX_TIME_S.
#
# Guarded on the old column, so a converged warehouse pays one SELECT.
#
# Sourced by apply-ch-migrations.sh after lib/ch-topology.sh.

_USAGE_EVENTS_MIGRATION="${SCRIPT_DIR:-$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)}/migrations/20260816000000_usage-events.sql"
_USAGE_EVENTS_COLUMNS="event_id, ts, insight_tenant_id, person_id, session_id, event_name, path, target, app_name, app_version"
_USAGE_EVENTS_OLD_COLUMNS="event_id, ts, tenant_id, person_id, session_id, event_name, path, target, app_name, app_version"
# INVARIANT: analytics dates an event at most 24 h before it arrives
# (MAX_BUFFERED_MS in api/usage/ingest.rs). A late row is newer than the copy
# start minus this window.
_USAGE_EVENTS_LATE_WINDOW="INTERVAL 25 HOUR"

_usage_events_count() {
  ch_scalar "SELECT count() FROM product_usage.$1"
}

# The original is under the `__rebuild` name after the EXCHANGE. Put it back
# and leave the rejected copy for inspection; the next run drops it first.
_usage_events_swap_back() {
  run_ch <<'SQL'
EXCHANGE TABLES product_usage.usage_events AND product_usage.usage_events__rebuild;
SQL
}

# INVARIANT: repairs releases without #4475 (main before <release>); delete once every CH_FLOOR_RELEASES release runs it.
heal_usage_events_tenant_column() {
  local old before copied after live copy_start months month

  old="$(ch_scalar "SELECT count() FROM system.columns
    WHERE database = 'product_usage' AND table = 'usage_events' AND name = 'tenant_id'")" || return 1
  [[ "${old}" -eq 1 ]] || return 0
  echo "  product_usage.usage_events: tenant column is tenant_id — rebuilding with insight_tenant_id"

  before="$(_usage_events_count usage_events)" || return 1
  copy_start="$(ch_scalar "SELECT toUnixTimestamp64Milli(now64(3))")" || return 1
  run_ch <<'SQL'
DROP TABLE IF EXISTS product_usage.usage_events__rebuild;
SQL
  ch_render_topology < "${_USAGE_EVENTS_MIGRATION}" \
    | sed 's/product_usage\.usage_events (/product_usage.usage_events__rebuild (/' \
    | run_ch
  months="$(ch_rows "SELECT DISTINCT toYYYYMM(ts) AS month FROM product_usage.usage_events ORDER BY month")" || return 1
  for month in ${months}; do
    [[ "${month}" =~ ^[0-9]{6}$ ]] || { echo "  product_usage.usage_events: unreadable partition ${month}" >&2; return 1; }
    run_ch <<SQL
INSERT INTO product_usage.usage_events__rebuild (${_USAGE_EVENTS_COLUMNS})
SELECT ${_USAGE_EVENTS_OLD_COLUMNS} FROM product_usage.usage_events
WHERE toYYYYMM(ts) = ${month};
SQL
  done

  copied="$(_usage_events_count usage_events__rebuild)" || return 1
  after="$(_usage_events_count usage_events)" || return 1
  if [[ "${copied}" -lt "${before}" || "${copied}" -gt "${after}" ]]; then
    echo "  product_usage.usage_events: copy holds ${copied} row(s), expected between ${before} and ${after} — leaving the table as it is" >&2
    run_ch <<'SQL'
DROP TABLE IF EXISTS product_usage.usage_events__rebuild;
SQL
    return 1
  fi

  run_ch <<'SQL'
EXCHANGE TABLES product_usage.usage_events AND product_usage.usage_events__rebuild;
SQL
  # SAFETY: from here the copy is live and the original is under `__rebuild`.
  # Each step is checked and swaps the original back on failure: under `set -e`
  # a bare failed statement would leave an unverified table live.
  after="$(_usage_events_count usage_events__rebuild)" || { _usage_events_swap_back; return 1; }
  if [[ "${after}" -gt "${copied}" ]] && ! run_ch <<SQL
INSERT INTO product_usage.usage_events (${_USAGE_EVENTS_COLUMNS})
SELECT ${_USAGE_EVENTS_OLD_COLUMNS}
FROM product_usage.usage_events__rebuild
WHERE ts >= fromUnixTimestamp64Milli(${copy_start}) - ${_USAGE_EVENTS_LATE_WINDOW}
  AND event_id NOT IN (
    SELECT event_id FROM product_usage.usage_events
    WHERE ts >= fromUnixTimestamp64Milli(${copy_start}) - ${_USAGE_EVENTS_LATE_WINDOW}
);
SQL
  then
    echo "  product_usage.usage_events: carrying the late rows over failed — swapping the original back" >&2
    _usage_events_swap_back
    return 1
  fi

  if ! live="$(_usage_events_count usage_events)" || [[ "${live}" -lt "${after}" ]]; then
    echo "  product_usage.usage_events: rebuilt table holds ${live:-?} row(s), expected at least ${after} — swapping the original back" >&2
    _usage_events_swap_back
    return 1
  fi

  run_ch <<'SQL'
DROP TABLE IF EXISTS product_usage.usage_events__rebuild;
SQL
}
