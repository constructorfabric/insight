#!/usr/bin/env bash
# ---------------------------------------------------------------------------
# The record of removed connector instances (python/connector_removals.py), and
# the rebuild that takes their data out of analytics.
#
# Spec: docs/components/backend/connectors/specs/management/SPEC.md section 7.2.
# ---------------------------------------------------------------------------

# NOTE: this file is sourced; no top-level `set -euo pipefail`.

_REMOVALS_PY="$(cd "$(dirname "${BASH_SOURCE[0]}")/../python" && pwd)/connector_removals.py"
_REMOVALS_REBUILD_COMPONENT="connector-removal-rebuild"

# removals_record <connector> <source_id>
# INVARIANT: every removal calls this before its first delete, and deletes
# nothing when it returns non-zero. A source that is gone leaves nothing for
# the next tick to find, so its data would count without end.
removals_record() {
  local connector="$1" source_id="$2" out
  if ! out="$(python3 "${_REMOVALS_PY}" record --connector "${connector}" --source-id "${source_id}" \
      --tenant "${INSIGHT_TENANT_ID}" 2>&1)"; then
    reconcile__log ERROR "${connector}/${source_id}" "The write of the removal record failed: ${out//$'\n'/ }. The instance stays, and the next tick removes it."
    return 1
  fi
}

# removals_forget <connector> <source_id>
# INVARIANT: each pass over an instance that has its source calls this. With a
# record, the data of the running connector stays out of analytics.
removals_forget() {
  local connector="$1" source_id="$2" out
  if ! out="$(python3 "${_REMOVALS_PY}" forget --connector "${connector}" --source-id "${source_id}" \
      --tenant "${INSIGHT_TENANT_ID}" 2>&1)"; then
    reconcile__log ERROR "${connector}/${source_id}" "The delete of the removal record failed: ${out//$'\n'/ }. The next tick tries again."
    return 1
  fi
}

# removals_rebuild <opt_no_sync_trigger> <failure_level> <shipped_connector>...
# Returns non-zero when a removal waits because a step failed. It logs that step
# at <failure_level>.
removals_rebuild() {
  local opt_no_sync_trigger="$1" rc=0
  shift
  [[ "${RECONCILE_DRY_RUN:-0}" -eq 0 ]] || return 0  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
  if [[ "${opt_no_sync_trigger}" -eq 1 ]]; then
    log_line INFO "The rebuild for removed connectors is skipped (--no-sync-trigger is set)."
    return 0
  fi
  reconcile_with_object_lock "removal-rebuild" _removals_rebuild_locked "$@" || rc=$?
  [[ "${rc}" -ne 3 ]] || return 0
  return "${rc}"
}

_removals_rebuild_locked() {
  local failure_level="$1" listed answer line level created rc=0
  shift
  if ! listed="$(kubectl -n "${INSIGHT_NAMESPACE}" get workflows.argoproj.io \
      -l "app.kubernetes.io/component=${_REMOVALS_REBUILD_COMPONENT}" -o json 2>&1)"; then
    log_line "${failure_level}" "The listing of the rebuild Workflows failed: ${listed//$'\n'/ }. The next tick starts the rebuild."
    return 1
  fi
  if ! answer="$(printf '%s' "${listed}" | python3 "${_REMOVALS_PY}" rebuild --shipped "$@" 2>&1)"; then
    log_line "${failure_level}" "The read of the removal records failed: ${answer//$'\n'/ }. The next tick starts the rebuild."
    return 1
  fi

  while IFS= read -r line; do
    [[ -n "${line}" ]] || continue
    if [[ "${line}" == '{'* ]]; then
      created="$(printf '%s' "${line}" | kubectl create -f - 2>&1)" && continue
      log_line "${failure_level}" "The create of the rebuild Workflow failed: ${created//$'\n'/ }. The next tick starts the rebuild."
      return 1
    fi
    level="${line%%$'\t'*}"
    if [[ "${level}" == ERROR ]]; then
      level="${failure_level}"
      rc=1
    fi
    log_line "${level}" "${line#*$'\t'}"
  done <<<"${answer}"
  return "${rc}"
}
