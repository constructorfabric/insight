#!/usr/bin/env bash
# Every line is one JSON object on stdout, picked up by the cluster's log
# collector (Alloy → Loki; `level` is promoted to a Loki label). Workflow pods
# are GC'd minutes after completion, so stdout+collector is the only durable
# destination.
#
# log_run_summary ALWAYS emits reconcile.completed — even on a no-op run: a
# missing reconcile.completed in Loki MEANS the loop did not run, which is
# exactly what the absence-alert watches.
#
# RECONCILE_RUN_ID (the Argo workflow pod name, injected by the chart) is
# stamped on every line so one tick's lines group together in Loki.
# INSIGHT_TENANT_ID (the install tenant) is stamped on every line as tenant_id.

# NOTE: this file is sourced; no top-level `set -euo pipefail`.

RECONCILE_T0=""

log_init() {
  RECONCILE_T0="$(date +%s)"
}

_log_json() {
  local level="$1" event="$2" msg="$3" extra="${4:-{\}}"
  jq -cn \
    --arg ts "$(date -u +%FT%TZ)" \
    --arg level "$(printf '%s' "${level}" | tr '[:upper:]' '[:lower:]')" \
    --arg event "${event}" \
    --arg msg "${msg}" \
    --arg run_id "${RECONCILE_RUN_ID:-}" \
    --arg tenant_id "${INSIGHT_TENANT_ID:-}" \
    --argjson extra "${extra}" \
    '{ts: $ts, level: $level, component: "reconcile"}
     + (if $event     != "" then {event: $event}         else {} end)
     + (if $msg       != "" then {msg: $msg}             else {} end)
     + (if $run_id    != "" then {run_id: $run_id}       else {} end)
     + (if $tenant_id != "" then {tenant_id: $tenant_id} else {} end)
     + $extra'
}

# @cpt-begin:cpt-insightspec-algo-reconcile-write-log-line-on-change:p1
log_line() {
  local level="$1"; shift
  local msg="$*"
  if [[ -z "$msg" ]]; then
    return 0
  fi
  _log_json "${level}" "" "${msg}" "{}"
}
# @cpt-end:cpt-insightspec-algo-reconcile-write-log-line-on-change:p1

log_event() {
  local event="${1:?log_event: event name required}"
  local msg="${2:-}"
  local extra="${3:-{\}}"
  _log_json INFO "${event}" "${msg}" "${extra}"
}

log_run_summary() {
  local changes="${1:-0}"
  local errs="${2:-0}"
  local dur=0
  [[ -n "${RECONCILE_T0}" ]] && dur=$(( ($(date +%s) - RECONCILE_T0) * 1000 ))
  local status="success"
  [[ "${errs}" -gt 0 ]] && status="failed"
  _log_json "$([[ "${errs}" -gt 0 ]] && echo ERROR || echo INFO)" \
    "reconcile.completed" \
    "reconcile finished: ${changes} change(s), ${errs} error(s)" \
    "{\"status\":\"${status}\",\"changes\":${changes},\"errors\":${errs},\"duration_ms\":${dur}}"
}

log_close() {
  :
}
