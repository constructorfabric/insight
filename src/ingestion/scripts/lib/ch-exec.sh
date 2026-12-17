#!/usr/bin/env bash
# Shared ClickHouse access helpers for the in-cluster migration Job, which
# applies DDL against the EXTERNAL ClickHouse over its HTTP interface.
#
# ClickHouse is always external (both clusters install the L2 infra as
# separate releases via `make deploy`), so there is no in-cluster pod to
# `kubectl exec` into. HTTP is the only path.
#
# Sourced by apply-ch-migrations.sh, lib/ch-topology.sh and the bootstrap-db
# access-provisioning scripts.
# Exposes:
#   run_ch           — execute a (multi-statement) SQL block read from stdin.
#   ch_table_exists  — `ch_table_exists <db> <table>`; exit 0 if present, 1 if
#                      absent; a probe that did not answer stops the script.
#   ch_table_engine  — `ch_table_engine <db> <table>`; the engine, empty if
#                      absent, failure if the probe did not run.
#   ch_column_type   — `ch_column_type <db> <table> <column>`; the type as
#                      system.columns states it, empty if absent, failure if
#                      the probe did not run.
#   ch_scalar        — one numeric answer of a SELECT, or failure.
#   ch_string_literal — `ch_string_literal <value>`; the value as a quoted SQL
#                      string literal, safe to splice into one statement.
#   ch_identifier    — `ch_identifier <name>`; the name as a backquoted SQL
#                      identifier.
#   ch_cluster_mode  — succeeds where the install declared itself clustered.
#
# Required env:
#   CLICKHOUSE_URL       e.g. http://ch-host:8123
#   CLICKHOUSE_USER, CLICKHOUSE_PASSWORD
# Optional env:
#   CLICKHOUSE_CLUSTER_MODE  true -> every request carries the cluster session
#                            settings below; unset or false -> the request is
#                            exactly the standalone one.

[[ -n "${__CH_EXEC_SH:-}" ]] && return 0
__CH_EXEC_SH=1

: "${CLICKHOUSE_URL:?CLICKHOUSE_URL must be set (e.g. http://ch-host:8123)}"
: "${CLICKHOUSE_USER:?CLICKHOUSE_USER must be set}"
: "${CLICKHOUSE_PASSWORD:?CLICKHOUSE_PASSWORD must be set}"

ch_cluster_mode() {
  local mode
  mode="$(printf '%s' "${CLICKHOUSE_CLUSTER_MODE:-false}" | tr '[:upper:]' '[:lower:]' | tr -d '[:space:]')"
  case "${mode}" in
    1 | true | yes | on) return 0 ;;
    *) return 1 ;;
  esac
}

# Per-statement ceiling for coordinated DDL in cluster mode. Only ACTIVE
# replicas are waited for: an inactive one replays its Keeper queue entry when
# it returns, and ch-topology.sh's completeness guard reports the lag until then.
CH_DDL_TASK_TIMEOUT_S=60
# Transport ceiling per request in cluster mode; only a hung connection reaches
# it, a statement that moves rows is allowed the rest. A caller that copies
# whole tables (convert-database-to-cluster.sh) raises it before sourcing.
CH_HTTP_MAX_TIME_S="${CH_HTTP_MAX_TIME_S:-900}"

# The session a clustered deploy runs under, as URL parameters so no `.sql`
# statement has to spell them.
# WORKAROUND: parallel_distributed_insert_select=0 — CH 25.7 (fixed by 26.9)
# fails `INSERT INTO <Replicated*> WITH c AS (...) SELECT ... FROM c` otherwise.
# INVARIANT: insert_quorum=auto + insert_quorum_parallel=0 +
# select_sequential_consistency=1 is what lets a count taken through the load
# balancer judge a rebuild; with a replica down an INSERT fails loudly instead.
# allow_nondeterministic_mutations=1: a Replicated table rejects `ALTER ...
# UPDATE/DELETE` with a subquery without it. mutations_sync/alter_sync=2 wait
# for every replica (3 is accepted by 25.7.5 but waits for one replica only).
CH_CLUSTER_SESSION_SETTINGS="distributed_ddl_output_mode=throw_only_active"
CH_CLUSTER_SESSION_SETTINGS+="&distributed_ddl_task_timeout=${CH_DDL_TASK_TIMEOUT_S}"
CH_CLUSTER_SESSION_SETTINGS+="&parallel_distributed_insert_select=0"
CH_CLUSTER_SESSION_SETTINGS+="&insert_quorum=auto&insert_quorum_parallel=0&select_sequential_consistency=1"
CH_CLUSTER_SESSION_SETTINGS+="&allow_nondeterministic_mutations=1"
CH_CLUSTER_SESSION_SETTINGS+="&mutations_sync=2&alter_sync=2"

# Execute the SQL piped on stdin as one statement over the HTTP interface.
# The body is sent verbatim as the POST payload (--data-binary) — form
# encoding would mangle the SQL into `query=CREATE+...` (Code 62).
#
# Credentials go via ClickHouse's native auth headers, NOT `-u`: the
# username header is harmless in argv, but the password is fed through a
# header file (process substitution) so it never lands in curl's argv (and
# thus /proc/<pid>/cmdline, visible to any process in the pod).
#
# INVARIANT: a standalone install sends exactly this request; cluster mode adds
# the session settings above and the transport ceiling.
_ch_http_query() {
  local url="${CLICKHOUSE_URL%/}/" max_time=()
  if ch_cluster_mode; then
    url+="?${CH_CLUSTER_SESSION_SETTINGS}"
    max_time=(--max-time "${CH_HTTP_MAX_TIME_S}")
  fi
  curl -sS --fail-with-body ${max_time[@]+"${max_time[@]}"} \
    -H "X-ClickHouse-User: ${CLICKHOUSE_USER}" \
    -H @<(printf 'X-ClickHouse-Key: %s' "${CLICKHOUSE_PASSWORD}") \
    --data-binary @- \
    "${url}"
}

# The HTTP interface runs one statement per request, so a multi-statement
# heredoc/file is fanned out statement-by-statement. We first drop full-line
# `--` comments (mirrors the init.sh sed pass + silver.py _split_statements),
# then split on `;`.
#
# DDL-ONLY invariant: splitting on `;` assumes no `;` inside string literals
# or /* */ blocks, and no inline `-- ...; ...` trailer. Every migration +
# placeholder honours this (same simplification silver.py relies on). A
# future migration with an in-string `;` MUST not use this path unguarded.
#
# Returns non-zero at the FIRST statement ClickHouse rejects and sends nothing
# after it. A block that swaps or drops a table must never reach the swap when
# the statement that filled the replacement failed.
run_ch() {
  local sql stmt
  sql="$(sed -E '/^[[:space:]]*--/d')"
  while IFS= read -r -d ';' stmt; do
    # Skip whitespace-only segments (e.g. the tail after the last `;`). CH
    # tolerates leading/trailing whitespace, so non-empty segments are sent
    # as-is — no fragile per-line trim needed.
    [[ "$stmt" =~ [^[:space:]] ]] || continue
    printf '%s' "$stmt" | _ch_http_query || return 1
  done < <(printf '%s;' "$sql")
}

# One numeric scalar from a SELECT, or failure. A guard that reads an empty
# or non-numeric answer must stop the deploy, not fall through as "nothing to
# do" — and never as "safe to proceed".
ch_scalar() {
  local value
  value="$(printf '%s' "$1" | _ch_http_query | tr -d '[:space:]')" || return 1
  [[ "${value}" =~ ^[0-9]+$ ]] || return 1
  printf '%s' "${value}"
}

# INVARIANT: the literal can hold `;`, so send it as one statement, never
# through run_ch.
# WORKAROUND: the quote and its escape are variables — bash 3.2 and 5 read a
# backslash-escaped quote in a substitution differently.
ch_string_literal() {
  local quote="'" escaped_quote="\\'"
  local value="${1//\\/\\\\}"
  value="${value//$quote/$escaped_quote}"
  printf "'%s'" "${value}"
}

ch_identifier() {
  local tick='`' escaped_tick='\`'
  local name="${1//\\/\\\\}"
  name="${name//$tick/$escaped_tick}"
  printf '`%s`' "${name}"
}

# The rows of a SELECT, as the query's FORMAT spells them. Fails when the
# query did not run: a caller that acts on each row must not read a failed
# query as no rows.
ch_rows() {
  printf '%s' "$1" | _ch_http_query
}

# 0 when the table stands, 1 when the server answered that it does not.
# SAFETY: exits, never returns, on an unanswered probe — every caller is
# `ch_table_exists ... || return 0`, and `||` would read any failure as absent.
ch_table_exists() {
  local db="$1" tbl="$2" result
  if ! result="$(printf "SELECT count() FROM system.tables WHERE database='%s' AND name='%s'" \
    "$db" "$tbl" | _ch_http_query)"; then
    _ch_table_probe_unanswered "${db}" "${tbl}"
    exit 1
  fi
  case "$(printf '%s' "${result}" | tr -d '[:space:]')" in
    1) return 0 ;;
    0) return 1 ;;
    *) _ch_table_probe_unanswered "${db}" "${tbl}"; exit 1 ;;
  esac
}

_ch_table_probe_unanswered() {
  cat >&2 <<MSG
ERROR: could not read system.tables to tell whether ${1}.${2} stands.

       A heal guarded on that table would have been skipped as if the table
       were absent, and this deploy would have reported success over a shape
       it never healed. A probe that did not answer is not a probe that
       answered "absent". Nothing was changed for this heal; the steps before
       it stand as applied. Fix the connection, or the deploy admin's access
       to system.tables, and re-run the deploy — every step is re-runnable.
MSG
}

# The engine of one table, empty when there is none. Fails when the lookup did
# not run: a caller that acts on the engine (a rebuild copies it) must not read
# a failed probe as an absent table.
ch_table_engine() {
  local db="$1" tbl="$2" engine
  engine="$(printf "SELECT engine FROM system.tables WHERE database='%s' AND name='%s'" \
    "$db" "$tbl" | _ch_http_query)" || return 1
  printf '%s' "${engine}" | tr -d '[:space:]'
}

# The type of one column as system.columns states it, empty when the table or
# the column is absent. Fails when the lookup did not run: a caller that acts
# on the type (a retype narrows or widens the column) must not read a failed
# probe as an absent column.
ch_column_type() {
  local db="$1" tbl="$2" column="$3" type
  type="$(printf "SELECT type FROM system.columns WHERE database='%s' AND table='%s' AND name='%s'" \
    "$db" "$tbl" "$column" | _ch_http_query)" || return 1
  printf '%s' "${type}" | tr -d '\n'
}

