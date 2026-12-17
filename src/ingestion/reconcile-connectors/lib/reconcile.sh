#!/usr/bin/env bash
# ---------------------------------------------------------------------------
# @cpt:cpt-insightspec-featstatus-reconcile — diff + apply engine
# @cpt-flow:cpt-insightspec-flow-reconcile-run-reconcile-v2:p1
# @cpt-algo:cpt-insightspec-algo-reconcile-diff-definition-version:p1
# @cpt-algo:cpt-insightspec-algo-reconcile-diff-source-config:p1
# @cpt-algo:cpt-insightspec-algo-reconcile-diff-connection-tags:p2
# @cpt-algo:cpt-insightspec-algo-reconcile-gc-orphans:p2
# @cpt-algo:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1
#
# Per-layer reconcile: definitions → sources → connections → optional GC.
# Driven by descriptor.yaml + K8s Secrets (desired state) and Airbyte
# (actual state). All mutations are idempotent. Recreate is rare and
# preserves stream cursors via state export/import (Decision #5).
# Sourced — never executed standalone.
#
# Function naming: `reconcile_*`; lowercase.
# ---------------------------------------------------------------------------

# NOTE: this file is sourced; no top-level `set -euo pipefail`.

: "${INSIGHT_NAMESPACE:?INSIGHT_NAMESPACE must be set, e.g. insight}"
: "${CONNECTORS_DIR:?CONNECTORS_DIR must be set, typically src/ingestion/connectors}"

_RECONCILE_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_RECONCILE_PY_DIR="$(cd "${_RECONCILE_LIB_DIR}/../python" && pwd)"

# shellcheck source=./airbyte.sh
source "${_RECONCILE_LIB_DIR}/airbyte.sh"
# shellcheck source=./discover.sh
source "${_RECONCILE_LIB_DIR}/discover.sh"
# shellcheck source=./connector-naming.sh
# Provides reconcile_compute_{connection_name,schedule,tenant} used by
# both reconcile.sh and adopt.sh. Sourced before adopt.sh so the helpers
# are resolvable regardless of which entry point loads which file first.
source "${_RECONCILE_LIB_DIR}/connector-naming.sh"
# shellcheck source=./adopt.sh
source "${_RECONCILE_LIB_DIR}/adopt.sh"
# shellcheck source=./argo.sh
source "${_RECONCILE_LIB_DIR}/argo.sh"
# shellcheck source=./log.sh
source "${_RECONCILE_LIB_DIR}/log.sh"
# shellcheck source=./validate.sh
source "${_RECONCILE_LIB_DIR}/validate.sh"
# shellcheck source=./state-backup.sh
source "${_RECONCILE_LIB_DIR}/state-backup.sh"

# Counters reset per reconcile_run.
_RECONCILE_CHANGED=0
_RECONCILE_NOOP=0
_RECONCILE_FAILED=0
_RECONCILE_SKIPPED=0
_RECONCILE_CHECK_SECS=0

# Connectors this tick refuses to touch, as `|name|` entries. Set by
# _reconcile_mark_colliding_connectors before the plan is walked.
_RECONCILE_REFUSED=""

# ---------------------------------------------------------------------------
# reconcile__log <level> <connector> <message>
# Single-line structured log to stderr (level is INFO|WARN|ERROR|CHANGE).
# Never includes secret values.
# ---------------------------------------------------------------------------
reconcile__log() {
  local level="$1" connector="$2" message="$3"
  printf '%-7s %s: %s\n' \
    "${level}" "${connector}" "${message}" >&2
  # Mirror to the audit file-log so per-connector CHANGE/INFO/WARN events
  # are not stderr-only. log_line is a noop on empty msg and on level
  # filtering; safe to call unconditionally.
  log_line "${level}" "${connector}: ${message}"
}

reconcile_converge_destination_credentials() {
  local connector="$1" destination_id="$2" refusal
  refusal="$(ab_converge_destination_credentials "${destination_id}")" || {
    if [[ "$?" -eq 3 ]]; then
      reconcile__log ERROR "${connector}" "${refusal}"
    else
      reconcile__log ERROR "${connector}" "Airbyte destination credential update failed. destination=${destination_id}"
    fi
    return 1
  }
}

# reconcile_compute_{connection_name,schedule,tenant} have moved to
# lib/connector-naming.sh so adopt.sh can call them without depending on
# the order in which reconcile.sh and adopt.sh source each other.

# ---------------------------------------------------------------------------
# reconcile_resolve_destination_id <log_subject>
# Resolves (or creates) the Airbyte destination Bronze sink owned by
# reconcile. Strategy:
#   1. If RECONCILE_DESTINATION_ID env is set (legacy / explicit override),
#      use that destination ID. An enabled sync user supplies its credentials.
#   2. Otherwise, converge the destination named RECONCILE_DESTINATION_NAME
#      (default `clickhouse-bronze`) on the configuration composed from
#      RECONCILE_DEST_CLICKHOUSE_* env — created when absent, updated when
#      its stored configuration differs (ab_ensure_destination).
# Both paths refuse a destination older than python/check_destination_version.py's
# minimum: it is reconcile's catalogues the destination runs either way.
# Caches the resolved id in _RECONCILE_DESTINATION_ID for the run.
# Echoes the destinationId on stdout; returns non-zero on failure.
# ---------------------------------------------------------------------------
reconcile_resolve_destination_id() {
  local subject="$1"
  if [[ -n "${_RECONCILE_DESTINATION_ID:-}" ]]; then
    printf '%s' "${_RECONCILE_DESTINATION_ID}"
    return 0
  fi

  local dest_id="" def_id="" def_version
  if [[ -n "${RECONCILE_DESTINATION_ID:-}" ]]; then
    dest_id="${RECONCILE_DESTINATION_ID}"
    if ! def_version="$(ab_destination_version "${dest_id}" 2>/dev/null)"; then
      reconcile__log ERROR "${subject}" \
        "RECONCILE_DESTINATION_ID=${dest_id} names no destination this Airbyte can describe"
      return 1
    fi
  else
    local definition
    if ! definition="$(ab_destination_definition_by_name Clickhouse 2>/dev/null)"; then
      reconcile__log ERROR "${subject}" \
        "Airbyte does not register a Clickhouse destination definition in this workspace — cannot bootstrap Bronze sink"
      return 1
    fi
    IFS=$'\t' read -r def_id def_version <<<"${definition}"
  fi

  local refusal
  if ! refusal="$(python3 "${_RECONCILE_PY_DIR}/check_destination_version.py" "${def_version}")"; then
    reconcile__log ERROR "${subject}" "${refusal}"
    return 1
  fi

  if [[ -z "${dest_id}" ]]; then
    local dest_name="${RECONCILE_DESTINATION_NAME:-clickhouse-bronze}"  # RULE-DEFAULTS-OK: project-fixed name, not operator-tunable
    # Required for fresh-cluster bootstrap; caller (Helm chart reconcile-cron.yaml)
    # injects them from chart values + insight-db-creds secret.
    : "${RECONCILE_DEST_CLICKHOUSE_HOST:?RECONCILE_DEST_CLICKHOUSE_HOST must be set (the in-cluster ClickHouse host for the Bronze destination)}"
    : "${RECONCILE_DEST_CLICKHOUSE_PORT:?RECONCILE_DEST_CLICKHOUSE_PORT must be set}"
    : "${RECONCILE_DEST_CLICKHOUSE_DATABASE:?RECONCILE_DEST_CLICKHOUSE_DATABASE must be set}"
    : "${RECONCILE_DEST_CLICKHOUSE_USERNAME:?RECONCILE_DEST_CLICKHOUSE_USERNAME must be set}"
    : "${RECONCILE_DEST_CLICKHOUSE_PASSWORD:?RECONCILE_DEST_CLICKHOUSE_PASSWORD must be set}"
    # connectionConfiguration for airbyte/destination-clickhouse 2.x — the shape
    # and the topology keys both live in python/compose_destination_config.py.
    # RECONCILE_DEST_CLICKHOUSE_CLUSTER_MODE / _CLUSTER_NAME are optional and
    # default to a standalone install (epic #2010).
    local config_json
    if ! config_json="$(python3 "${_RECONCILE_PY_DIR}/compose_destination_config.py")"; then
      reconcile__log ERROR "${subject}" "could not compose the Bronze destination configuration"
      return 1
    fi

    local ensure_rc=0
    dest_id="$(reconcile_with_object_lock "destination/${dest_name}" \
      ab_ensure_destination "${dest_name}" "${def_id}" "${config_json}")" || ensure_rc=$?
    if [[ "${ensure_rc}" -eq 3 ]]; then
      reconcile__log INFO "${subject}" "The lock of destination ${dest_name} is busy. The next tick reconciles it."
      return 3
    elif [[ "${ensure_rc}" -ne 0 ]]; then
      reconcile__log ERROR "${subject}" "ab_ensure_destination failed for ${dest_name}"
      return 1
    fi
    if [[ -z "${dest_id}" ]]; then
      reconcile__log ERROR "${subject}" "ab_ensure_destination returned empty id for ${dest_name}"
      return 1
    fi
  else
    reconcile_converge_destination_credentials "${subject}" "${dest_id}" || return 1
  fi
  _RECONCILE_DESTINATION_ID="${dest_id}"
  printf '%s' "${dest_id}"
}

# ---------------------------------------------------------------------------
# _reconcile_definitions_file <workspace_id>
# The definition listing on disk — the authority both removal paths read
# ownership from. Echoes the path; non-zero when it could not be established,
# leaving no file behind.
#
# INVARIANT: a listing that could not be read is NOT an empty listing. Empty
# demotes every source to `owner_of`'s name fallback, which is the weaker
# evidence these paths exist not to delete on — so both refusals below are
# refusals to delete anything at all this tick.
#
# An empty answer is one of them, whether it arrives as `[]` or as no bytes at
# all: Airbyte reports its bundled definitions on every healthy call, and an
# error body that happens to be valid JSON without a `sourceDefinitions` key
# renders as `[]` and exits 0. Nothing else tells that apart from a real answer.
# ---------------------------------------------------------------------------
_reconcile_definitions_file() {
  local workspace_id="$1" path listed
  path="$(mktemp -t insight-definitions.XXXXXX)" || return 1
  if ab_list_definitions "${workspace_id}" > "${path}" 2>/dev/null; then
    listed="$(tr -d '[:space:]' < "${path}")"
    if [[ -n "${listed}" && "${listed}" != "[]" ]]; then
      printf '%s' "${path}"
      return 0
    fi
  fi
  rm -f "${path}"
  return 1
}

# ---------------------------------------------------------------------------
# _reconcile_connector_sources <connector> <tenant>
# TSV `airbyte_source_id  instance_source_id` for each source of <connector> in
# <tenant> (python/select_connector_sources.py). Non-zero, with an ERROR in the
# log, when the Airbyte listings do not tell which sources are its.
# ---------------------------------------------------------------------------
_reconcile_connector_sources() {
  local connector="$1" tenant="$2"
  local workspace_id sources_json
  workspace_id="$(ab_workspace_id)"
  sources_json="$(ab_list_sources "${workspace_id}")"

  # Whose a source is comes from the definition Airbyte created it against, and
  # only failing that from its name — see the INVARIANT in
  # python/airbyte_sources.py.
  local known_file definitions_file
  known_file="$(mktemp -t insight-connectors.XXXXXX)" || return 1
  if ! definitions_file="$(_reconcile_definitions_file "${workspace_id}")"; then
    rm -f "${known_file}"
    log_line ERROR "${connector}: cannot read the Airbyte definition listing — removed nothing, because which sources are this connector's cannot be established"
    return 1
  fi
  disc_load_descriptors 2>/dev/null \
    | python3 "${_RECONCILE_PY_DIR}/extract_descriptor_names.py" > "${known_file}"

  if ! printf '%s' "${sources_json}" \
        | python3 "${_RECONCILE_PY_DIR}/select_connector_sources.py" \
            "${connector}" "${tenant}" "${known_file}" "${definitions_file}"; then
    rm -f "${known_file}" "${definitions_file}"
    log_line ERROR "${connector}: source selection refused the Airbyte listing. The cascade deleted nothing."
    return 1
  fi
  rm -f "${known_file}" "${definitions_file}"   # explicit cleanup; sourced libs MUST NOT install RETURN traps
}

# ---------------------------------------------------------------------------
# reconcile_cascade_delete <connector_name>
# Deletes all Airbyte connections + sources + definition (if orphaned) and
# the per-connector Argo CronWorkflow. Called when the Secret is missing.
# ---------------------------------------------------------------------------
# @cpt-begin:cpt-insightspec-algo-reconcile-cascade-delete-cronworkflow:p1
reconcile_cascade_delete() {
  local connector="$1"
  # Set to 1 when this call actually removed something (sources and/or the
  # CronWorkflow); the caller counts CHANGED vs SKIPPED off it. Dry-run
  # reports 1 — it would attempt the removal.
  _RECONCILE_CASCADE_REMOVED=0
  if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    # @cpt-begin:cpt-insightspec-algo-reconcile-cascade-delete-cronworkflow:p1:inst-cd-dry-run-guard
    _RECONCILE_CASCADE_REMOVED=1
    log_line WARN "would remove ${connector} from Airbyte — no Secret in Kubernetes"
    # @cpt-end:cpt-insightspec-algo-reconcile-cascade-delete-cronworkflow:p1:inst-cd-dry-run-guard
    return 0
  fi
  local tenant
  tenant="$(reconcile_compute_tenant "${connector}")" || return 1

  # Delete every source this connector owns, and with each one the schedule of
  # the instance it belongs to. The instance's own id is read back out of the
  # source's name rather than from a Secret: there is no Secret — that is why
  # this path is running at all. Airbyte deletes the connections of a source.
  # RECONCILE_DRY_RUN guard at top of reconcile_cascade_delete short-circuits.
  local selected
  selected="$(_reconcile_connector_sources "${connector}" "${tenant}")" || return 1

  local removed_sources=0 cron_out=""
  local airbyte_source_id instance
  # Re-delimited on US: TAB is IFS-whitespace, so a row whose instance column is
  # empty would be read as one field and a row whose source id is would shift
  # the instance into it — deleting an id that is really an instance label.
  while IFS=$'\037' read -r airbyte_source_id instance; do
    [[ -n "${airbyte_source_id}" ]] || continue
    if [[ -n "${instance}" ]] && ! _reconcile_lock_if_removed "${connector}" "${instance}"; then
      continue
    fi
    ab_delete_source "${airbyte_source_id}" >/dev/null 2>&1 || true
    removed_sources=$((removed_sources + 1))
    # A source whose name carries no instance names no instance schedule
    # either. The shapes that name none are cleared below; picking one here
    # would be guessing, and the guess would delete a sibling's.
    if [[ -z "${instance}" ]]; then
      log_line WARN "${connector}: source ${airbyte_source_id} names no instance — removed the source, left every instance CronWorkflow alone"
      continue
    fi
    # kubectl --ignore-not-found prints "… deleted" only when the object
    # existed, so non-empty output = a CronWorkflow was actually removed.
    cron_out+="$(argo_delete_cronworkflow "${connector}" "${tenant}" "${instance}" 2>/dev/null || true)"
    reconcile_unlock_instance
  done < <(printf '%s\n' "${selected}" | tr '\t' '\037')

  # A connector with no source left to read an instance out of still has the
  # schedule shapes that name no instance, from a release before one did.
  cron_out+="$(argo_delete_superseded_cronworkflows "${connector}" "${tenant}" 2>/dev/null || true)"

  # A missing Secret is stateless: this tick cannot tell "deleted since the
  # last tick" from "never existed on this cluster". What it CAN tell is
  # whether any managed resources were actually removed — a descriptor that
  # is baked into the toolbox but was never configured here must not WARN
  # about a removal that never happened.
  local removed_what=""
  if (( removed_sources > 0 )); then
    removed_what="${removed_sources} source(s)"
  fi
  if [[ -n "${cron_out}" ]]; then
    removed_what="${removed_what:+${removed_what} + }CronWorkflow"
  fi
  if [[ -n "${removed_what}" ]]; then
    _RECONCILE_CASCADE_REMOVED=1
    log_line WARN "${connector}: Secret missing in Kubernetes — removed ${removed_what}"
  else
    log_line INFO "${connector}: no Secret and no Airbyte/Argo resources — not installed on this cluster; nothing to remove"
  fi
}
# @cpt-end:cpt-insightspec-algo-reconcile-cascade-delete-cronworkflow:p1

# ---------------------------------------------------------------------------
# reconcile__json_field <field>
# Prints a non-empty top-level field of the JSON object on stdin. Fails when
# the input is not JSON or the field is empty, so a failed create is an error.
# ---------------------------------------------------------------------------
reconcile__json_field() {
  python3 -c '
import json, sys
value = json.load(sys.stdin).get(sys.argv[1]) or ""
print(value)
sys.exit(0 if value else 1)
' "$1"
}

# ---------------------------------------------------------------------------
# reconcile_classify_change <current_cfg_json> <target_cfg_json>
# Heuristic: any change in fields that re-tenant the source (host, db,
# schema, account, workspace, organization, repository, stream slice) is
# breaking. Credential rotations / interval tweaks are non-breaking.
# Echoes "breaking" or "non-breaking".
# ---------------------------------------------------------------------------
reconcile_classify_change() {
  local current_json="$1" target_json="$2"
  python3 "${_RECONCILE_PY_DIR}/classify_change.py" \
    <(printf '%s' "${current_json}") <(printf '%s' "${target_json}")
}

# ---------------------------------------------------------------------------
# Docker repository Airbyte runs every builder-published (nocode) definition
# from. A live definition on this repository is what tells reconcile the
# connector is still manifest-backed, and it is the only starting point from
# which a definition is migrated rather than left alone.
_RECONCILE_MANIFEST_REPO="airbyte/source-declarative-manifest"

# ---------------------------------------------------------------------------
# reconcile_find_custom_definition_id <workspace_id> <connector_name>
#
# The id of the Insight-managed (custom, per ADR-0009) source definition holding
# this connector's name, or empty. Emits nothing but the id, so it is safe to
# read with a command substitution — unlike anything that logs, since log_line
# writes its JSON to stdout.
# ---------------------------------------------------------------------------
reconcile_find_custom_definition_id() {
  local workspace_id="$1" connector_name="$2"
  ab_list_definitions "${workspace_id}" | python3 -c '
import sys, json
target = sys.argv[1]
for d in json.load(sys.stdin):
    if d.get("name") == target and d.get("custom") is True:
        print(d.get("sourceDefinitionId", "")); break
' "${connector_name}"
}

# ---------------------------------------------------------------------------
# reconcile_is_mirror_move <current_repo> <desired_repo>
# True when the desired repository is the current one rewritten through
# RECONCILE_IMAGE_MIRRORS: the same image, now pulled through the install's
# mirror. That repository change is migrated; any other one is left to an
# operator.
# ---------------------------------------------------------------------------
reconcile_is_mirror_move() {
  [[ "$(python3 "${_RECONCILE_PY_DIR}/mirror_image_ref.py" "$1")" == "$2" ]]
}

reconcile_definition_moves() {
  [[ "$1" != "$2" ]] && { [[ "$1" == "${_RECONCILE_MANIFEST_REPO}" ]] || reconcile_is_mirror_move "$1" "$2"; }
}

_reconcile_definition_of() {
  local definition_id def_json repository
  definition_id="$(reconcile_find_custom_definition_id "$1" "$2")" || return 1
  [[ -n "${definition_id}" ]] || return 0
  def_json="$(ab_get_definition "${definition_id}")" || return 1
  repository="$(printf '%s' "${def_json}" | python3 -c 'import sys,json;print(json.load(sys.stdin).get("dockerRepository",""))')" \
    || return 1
  printf '%s\t%s\n' "${definition_id}" "${repository}"
}

# INVARIANT: only this function migrates a definition. All tenants share one
# definition, and its migration deletes the source of every tenant. Each tenant
# pass after it creates its own source again. A connector with a held Secret
# waits: no tenant pass creates the source of that Secret in this tick.
reconcile_migrate_definitions() {
  local plan_tsv="$1" held_tenants="$2"
  local candidates workspace_id name cdk_image waits definition definition_id current_repo desired_repo
  candidates="$(printf '%s\n' "${plan_tsv}" | awk -F'\t' -v held="${held_tenants}" '
      $4 == "cdk" && $5 != "" && $9 != "" {
        image[$1] = $5
        if ($10 == "" || index(held, " " $11 " ")) waits[$1] = 1
      }
      END { for (name in image) print name "\t" image[name] "\t" (waits[name] ? 1 : 0) }' | sort)"
  [[ -n "${candidates}" ]] || return 0
  if ! workspace_id="$(ab_workspace_id)"; then
    log_line ERROR "The Airbyte workspace read failed. No definition migrates in this tick."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 0
  fi

  while IFS=$'\t' read -r name cdk_image waits; do
    [[ -n "${name}" ]] || continue
    if ! definition="$(_reconcile_definition_of "${workspace_id}" "${name}")"; then
      reconcile__log ERROR "${name}" "The definition read failed. The definition does not migrate in this tick."
      _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
      continue
    fi
    IFS=$'\t' read -r definition_id current_repo <<<"${definition}"
    [[ -n "${definition_id}" ]] || continue
    desired_repo="$(python3 "${_RECONCILE_PY_DIR}/split_docker_image_ref.py" "${cdk_image}" | cut -f1)"
    reconcile_definition_moves "${current_repo}" "${desired_repo}" || continue

    if (( waits )); then
      reconcile__log WARN "${name}" "The definition needs a migration to ${desired_repo}. A Secret of ${name} is held in this tick, so the migration waits."
      continue
    fi
    if ! reconcile_migrate_definition_kind "${name}" "${definition_id}" "${cdk_image}"; then
      reconcile__log ERROR "${name}" "definition migration failed"
      _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
      continue
    fi
    [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]] || _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
  done <<<"${candidates}"
}

# ---------------------------------------------------------------------------
# reconcile_migrate_definition_kind <connector_name> <old_definition_id> <cdk_image>
#
# Move a connector from a manifest-backed definition to a CDK-image-backed one,
# or from a CDK image to the same image under the install's registry mirror.
# Airbyte's source_definitions/update carries only dockerImageTag, so a
# definition's docker repository cannot be repointed, and definitions are found
# by name — the old one must be gone before the new one can hold the name.
#
# Delete-then-create is therefore forced, and the order below makes it safe:
# state is exported to the state backup Secret before anything is destroyed,
# and the remaining stages are self-healing — reconcile_sources finds no source
# and creates one from the descriptor and Secret, and reconcile_connections
# restores the backup onto the replacement connection. Rebuilding the source config from
# the Secret rather than copying the old one is also what drops a config field
# the rewrite retired, which the old config would otherwise carry into a spec
# that no longer accepts it.
#
# A crash at any step resumes on the next pass: sources still bound are backed
# up again and deleted, a missing definition is a first publish, and the backup
# stays in the Secret until a connection holds it.
#
# Emits the new definition id on stdout.
# ---------------------------------------------------------------------------
reconcile_migrate_definition_kind() {
  local connector_name="$1" old_definition_id="$2" cdk_image="$3"
  local workspace_id sources_json bound_sources

  # Dry run per dod-reconcile-dry-run-non-destructive.
  if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    reconcile__log CHANGE "${connector_name}" \
      "would migrate definition ${old_definition_id} to ${cdk_image}"
    return 0
  fi

  workspace_id="$(ab_workspace_id)"
  # SAFETY: an unread listing reads as "no bound sources", and the definition
  # delete below would then take their connections and state with it.
  if ! sources_json="$(ab_list_sources "${workspace_id}")"; then
    reconcile__log ERROR "${connector_name}" "Source listing failed. The migration stops before a delete."
    return 1
  fi
  # `<sourceId>\t<name>` per bound source — the name is the key the replacement
  # is created under, so it is what the state backup has to be filed against.
  bound_sources="$(printf '%s' "${sources_json}" | python3 -c '
import sys, json
target = sys.argv[1]
for s in json.load(sys.stdin):
    if s.get("sourceDefinitionId") == target:
        print("%s\t%s" % (s.get("sourceId", ""), s.get("name", "")))
' "${old_definition_id}")"

  local source_id source_name connection_id state_json
  while IFS=$'\t' read -r source_id source_name; do
    [[ -n "${source_id}" ]] || continue

    if ! connection_id="$(ab_list_connections "${workspace_id}" \
          | python3 "${_RECONCILE_PY_DIR}/select_connection_by_source.py" "${source_id}")"; then
      reconcile__log ERROR "${connector_name}" "Connection listing failed. The migration stops before a delete."
      return 1
    fi
    if [[ -n "${connection_id}" ]]; then
      if ! state_json="$(ab_get_state "${connection_id}")"; then
        reconcile__log ERROR "${connector_name}" \
          "State export for connection ${connection_id} failed. The migration stops before a delete."
        return 1
      fi
    fi
    if [[ -n "${connection_id}" ]] && reconcile_state_is_set "${state_json}"; then
      if ! printf '%s' "${state_json}" | state_backup_put "${source_name}"; then
        reconcile__log ERROR "${connector_name}" \
          "State backup of ${source_name} to Secret ${RECONCILE_STATE_BACKUP_SECRET:-} failed. The migration stops before a delete."
        return 1
      fi
      reconcile__log INFO "${connector_name}" \
        "State of ${source_name} is in Secret ${RECONCILE_STATE_BACKUP_SECRET}."
    fi

    # RECONCILE_DRY_RUN guarded at top of reconcile_migrate_definition_kind.
    if ! ab_delete_source "${source_id}" >/dev/null; then
      reconcile__log ERROR "${connector_name}" \
        "Delete of source ${source_id} failed. The migration stops; the next pass retries it."
      return 1
    fi
    reconcile__log CHANGE "${connector_name}" \
      "deleted source ${source_id} bound to the manifest-backed definition"
  done <<<"${bound_sources}"

  local builder_id
  if ! builder_id="$(ab_builder_find_by_definition "${workspace_id}" "${old_definition_id}")"; then
    reconcile__log ERROR "${connector_name}" \
      "Builder project lookup for definition ${old_definition_id} failed. The migration stops."
    return 1
  fi
  if [[ -n "${builder_id}" ]]; then
    # RECONCILE_DRY_RUN guarded at top of reconcile_migrate_definition_kind.
    if ! ab_builder_delete_project "${workspace_id}" "${builder_id}" >/dev/null; then
      reconcile__log ERROR "${connector_name}" \
        "Delete of builder project ${builder_id} failed. The migration stops; the next pass retries it."
      return 1
    fi
    reconcile__log CHANGE "${connector_name}" "deleted builder project ${builder_id}"
  fi

  # INVARIANT: a run that finds no definition creates one under this lock, so
  # it must not find the gap between the delete and the create.
  reconcile_with_object_lock "definition/${connector_name}" \
    _reconcile_replace_definition "${workspace_id}" "${connector_name}" "${old_definition_id}" "${cdk_image}"
}

_reconcile_replace_definition() {
  local workspace_id="$1" connector_name="$2" old_definition_id="$3" cdk_image="$4"
  # RECONCILE_DRY_RUN guarded at top of reconcile_migrate_definition_kind.
  if ! ab_delete_source_definition "${old_definition_id}" >/dev/null; then
    reconcile__log ERROR "${connector_name}" \
      "failed to delete manifest-backed definition ${old_definition_id}"
    return 1
  fi

  local docker_repo docker_tag new_def_id
  IFS=$'\t' read -r docker_repo docker_tag \
    < <(python3 "${_RECONCILE_PY_DIR}/split_docker_image_ref.py" "${cdk_image}")
  # RECONCILE_DRY_RUN guarded at top of reconcile_migrate_definition_kind.
  if ! new_def_id="$(ab_create_custom_cdk_definition \
                     "${workspace_id}" "${connector_name}" \
                     "${docker_repo}" "${docker_tag}")"; then
    reconcile__log ERROR "${connector_name}" \
      "definition ${old_definition_id} deleted but registering ${docker_repo}:${docker_tag} failed — the next pass republishes it as a first publish"
    return 1
  fi

  reconcile__log CHANGE "${connector_name}" \
    "migrated to cdk definition ${new_def_id} (${docker_repo}:${docker_tag}); source and connection are rebuilt by the later stages"
}

# ---------------------------------------------------------------------------
# reconcile_definitions <workspace_id> <connector_name> <target_version> <type> <connector_dir> [<cdk_image>]
# diff-definition-version algorithm. Idempotent. A run that finds no
# definition looks again under the lock of `definition/<connector_name>`, so
# two runs at once do not both create it.
#
# Per ADR-0015: target_version is strict semver MAJOR.MINOR.PATCH.
# Validation is delegated to python/classify_bump.py — non-semver target
# fails fast with exit 2 here (operator typo); legacy non-semver values on
# the Airbyte side are classified as `migration` (no full-refresh).
#
# For nocode connectors: drives the builder_projects publish/update flow.
#   - If no definition exists -> create builder project + publish manifest.
#   - If definition exists but builder project doesn't (orphan) -> delete
#     definition and recreate via builder + publish.
#   - If definition + builder both exist and version drifts ->
#     update_active_manifest.
#
# For cdk connectors: image drift via ab_set_definition_image_tag, driven by
# descriptor.images.cdk.image (a full Docker image reference; NOT descriptor.version).
# The reference is split via python/split_docker_image_ref.py into
# dockerRepository + dockerImageTag (digest or tag). When the image field is
# empty for type=cdk, WARN+skip until the image is published.
#
# Output: TSV `<action>\t<bump_kind>\t<definition_id>` on stdout where
#   action     ∈ {republish, noop, migrate}; `migrate` is a definition that
#              only reconcile_migrate_definitions can move
#   bump_kind  ∈ {none, patch, minor, major, migration}
# Returns 1 when an Airbyte call failed, 2 when this release cannot publish the
# connector: its version is not semver or its connector.yaml is missing.
# ---------------------------------------------------------------------------
reconcile_definitions() {
  local workspace_id="$1" connector_name="$2" target_version="$3" type="$4" connector_dir="${5:-}" cdk_image="${6:-}"
  local definition_id current_value action manifest_path bump_kind
  local rc=0

  # connector_dir is already a full path emitted by disc_load_descriptors
  # (e.g. "src/ingestion/connectors/collaboration/m365") — do NOT prepend
  # CONNECTORS_DIR or the path doubles up.
  manifest_path="${connector_dir}/connector.yaml"

  # Type=cdk requires cdk_image (full Docker reference). When absent,
  # WARN+skip — image not yet published. See FEATURE DoD
  # cpt-insightspec-dod-reconcile-cdk-image-required.
  if [[ "${type}" == "cdk" && -z "${cdk_image}" ]]; then
    reconcile__log WARN "${connector_name}" \
      "connector is cdk type but no image set in descriptor — skipping until image is published"
    printf 'noop\tnone\t\n'
    return 0
  fi

  # Per ADR-0015: descriptor.version is validated as strict semver only
  # when an actual diff is detected (the comparison below calls
  # classify_bump.py). Legacy values such as "2026.05.04" or "1.0" pass
  # through unchanged on the noop path so the migration to semver can
  # happen one connector at a time, on whatever cadence the operator
  # chooses, without a fleet-wide hard cutoff.
  bump_kind="none"

  # @cpt-begin:cpt-insightspec-algo-reconcile-diff-definition-version:p1:inst-ddv-if-none
  definition_id="$(reconcile_find_custom_definition_id "${workspace_id}" "${connector_name}")"
  if [[ -z "${definition_id}" && "${RECONCILE_DRY_RUN:-0}" -eq 0 && -z "${_RECONCILE_DEFINITION_LOCKED:-}" ]]; then
    _RECONCILE_DEFINITION_LOCKED=1 reconcile_with_object_lock "definition/${connector_name}" reconcile_definitions "$@"
    return
  fi

  if [[ -z "${definition_id}" ]]; then
    if [[ "${type}" == "nocode" ]]; then
      if [[ ! -f "${manifest_path}" ]]; then
        reconcile__log WARN "${connector_name}" \
          "connector is nocode type but no manifest file at ${manifest_path} — skipping"
        printf 'noop\tnone\t\n'
        return 0
      fi
      if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
        reconcile__log CHANGE "${connector_name}" \
          "would publish connector for the first time (no definition exists yet)"
        # First-time publish is treated as bump_kind=major per ADR-0015 §Bump
        # kinds: the connector has no existing state to preserve, so its first
        # sync is effectively a full-refresh from cursor zero.
        # Pseudo def_id so downstream layers stay informative in dry-run.
        # Real run reaches the live calls below and returns the real UUID.
        printf 'republish\tmajor\tDRY-RUN-PENDING-NOCODE\n'
        return 0
      fi
      local builder_id new_def_id
      if ! builder_id="$(ab_builder_create_with_manifest \
            "${workspace_id}" "${connector_name}" "${manifest_path}")"; then
        reconcile__log ERROR "${connector_name}" "failed to create connector builder project"
        return 1
      fi
      if [[ -z "${builder_id}" ]]; then
        reconcile__log ERROR "${connector_name}" "Airbyte returned empty builder project id"
        return 1
      fi
      if ! new_def_id="$(ab_builder_publish \
            "${workspace_id}" "${builder_id}" "${connector_name}" \
            "${target_version}" "${manifest_path}")"; then
        reconcile__log ERROR "${connector_name}" "failed to publish connector definition"
        return 1
      fi
      reconcile__log CHANGE "${connector_name}" \
        "published for the first time: builder project ${builder_id}, definition ${new_def_id}"
      _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
      printf 'republish\tmajor\t%s\n' "${new_def_id}"
      return 0
    fi
    # @cpt-begin:cpt-insightspec-algo-reconcile-create-cdk-definition:p1
    # @cpt-flow:cpt-insightspec-flow-reconcile-publish-cdk-definition:p1
    # type=cdk first-publish path (per ADR-0016, supersedes ADR-0011): register
    # pre-built image as custom source_definition. Reconcile never runs
    # `docker build`. The full image reference comes verbatim from
    # descriptor.images.cdk.image and is split into dockerRepository +
    # dockerImageTag via split_docker_image_ref.py.
    local docker_repo docker_tag
    IFS=$'\t' read -r docker_repo docker_tag \
      < <(python3 "${_RECONCILE_PY_DIR}/split_docker_image_ref.py" "${cdk_image}")
    if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
      reconcile__log CHANGE "${connector_name}" \
        "would register cdk image ${docker_repo}:${docker_tag} as new definition"
      # CDK first-publish: per ADR-0015 §Bump-kind storage scope, CDK bump
      # classification is deferred — first publish emits bump_kind=patch so
      # the downstream re-discover runs without triggering full-refresh.
      # Pseudo def_id so downstream layers stay informative in dry-run.
      printf 'republish\tpatch\tDRY-RUN-PENDING-CDK\n'
      return 0
    fi
    local new_def_id
    # RECONCILE_DRY_RUN guarded above (would_call branch returns early).
    if ! new_def_id="$(ab_create_custom_cdk_definition \
                       "${workspace_id}" "${connector_name}" \
                       "${docker_repo}" "${docker_tag}")"; then
      # RECONCILE_DRY_RUN guarded above; this is the error path of the live call.
      reconcile__log ERROR "${connector_name}" "failed to register cdk image as new definition"
      return 1
    fi
    reconcile__log CHANGE "${connector_name}" \
      "registered cdk image ${docker_repo}:${docker_tag} as definition ${new_def_id}"
    _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
    printf 'republish\tpatch\t%s\n' "${new_def_id}"
    return 0
    # @cpt-end:cpt-insightspec-algo-reconcile-create-cdk-definition:p1
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-diff-definition-version:p1:inst-ddv-if-none

  # @cpt-begin:cpt-insightspec-algo-reconcile-diff-definition-version:p1:inst-ddv-if-mismatch
  if [[ "${type}" == "nocode" ]]; then
    if ! current_value="$(ab_get_definition_description "${definition_id}")"; then
      reconcile__log ERROR "${connector_name}" "failed to read current connector version from Airbyte"
      return 1
    fi
    if [[ "${current_value}" == "${target_version}" ]]; then
      action="noop"
      bump_kind="none"
      _RECONCILE_NOOP=$((_RECONCILE_NOOP + 1))
    else
      action="republish"
      # Per ADR-0015: classify the diff for the caller (re-discover catalog
      # always; dispatch full-refresh on major only). `current_value` may be
      # a legacy non-semver string (e.g. "2026.05.04") — classify_bump.py
      # returns "migration" in that case (no full-refresh).
      if ! bump_kind="$(python3 "${_RECONCILE_PY_DIR}/classify_bump.py" \
            "${target_version}" "${current_value}" 2>/dev/null)"; then
        reconcile__log ERROR "${connector_name}" \
          "classify_bump rejected target '${target_version}' (must be strict semver per ADR-0015)"
        return 2
      fi
      if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
        reconcile__log CHANGE "${connector_name}" \
          "would update connector definition to version ${target_version} (bump_kind=${bump_kind})"
      else
        if [[ ! -f "${manifest_path}" ]]; then
          reconcile__log ERROR "${connector_name}" \
            "version drift but no connector.yaml at ${manifest_path}"
          return 2
        fi
        local builder_id
        builder_id="$(ab_builder_find_by_definition "${workspace_id}" "${definition_id}")"
        if [[ -z "${builder_id}" ]]; then
          # Orphan: definition with no builder project (legacy / imported
          # state). DO NOT delete — that would cascade-break linked sources
          # and connections. Operators must run the migrate-orphan helper
          # which preserves state. See tools/migrate-orphan-definition.sh.
          reconcile__log WARN "${connector_name}" \
            "ORPHAN definition ${definition_id} has no linked builder project. Version drift NOT propagated. Run \`bash src/ingestion/reconcile-connectors/tools/migrate-orphan-definition.sh ${connector_name}\` to safely recreate (state-preserving)."
          printf 'noop\tnone\t%s\n' "${definition_id}"
          return 0
        else
          if ! ab_builder_update_active_manifest \
                "${workspace_id}" "${definition_id}" "${target_version}" "${manifest_path}" >/dev/null; then
            reconcile__log ERROR "${connector_name}" "failed to publish connector definition"
            return 1
          fi
          reconcile__log CHANGE "${connector_name}" \
            "connector definition version: ${current_value} → ${target_version} (bump_kind=${bump_kind})"
        fi
        _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
      fi
    fi
  else
    # type=cdk
    local def_json
    if ! def_json="$(ab_get_definition "${definition_id}")"; then
      reconcile__log ERROR "${connector_name}" "failed to read current connector definition from Airbyte"
      return 1
    fi
    local current_repo current_tag
    current_repo="$(printf '%s' "${def_json}" | python3 -c 'import sys,json;print(json.load(sys.stdin).get("dockerRepository",""))')"
    current_tag="$(printf '%s' "${def_json}" | python3 -c 'import sys,json;print(json.load(sys.stdin).get("dockerImageTag",""))')"
    local desc_repo desc_tag
    IFS=$'\t' read -r desc_repo desc_tag \
      < <(python3 "${_RECONCILE_PY_DIR}/split_docker_image_ref.py" "${cdk_image}")

    if [[ "${current_repo}" != "${desc_repo}" ]] && ! reconcile_definition_moves "${current_repo}" "${desc_repo}"; then
      # Two CDK image repositories differing is a registry move or a descriptor
      # typo, not a change of connector kind, and tearing a live source down for
      # either would be out of all proportion. Unchanged from before: WARN and
      # leave it to an operator. The one move recognised is the install turning
      # on a mirror for the image's registry, migrated by
      # reconcile_migrate_definitions: the old reference is one the cluster may
      # not pull, so leaving it means a source that never runs.
      reconcile__log WARN "${connector_name}" \
        "cdk image repository changed (${current_repo} → ${desc_repo}); manual recreate-with-state needed — skipping for now"
      printf 'noop\tnone\t%s\n' "${definition_id}"
      return 0
    fi

    if [[ "${current_repo}" != "${desc_repo}" ]]; then
      printf 'migrate\tnone\t%s\n' "${definition_id}"
      return 0
    fi
    current_value="${current_tag}"
    if [[ "${current_tag}" == "${desc_tag}" ]]; then
      action="noop"
      bump_kind="none"
      _RECONCILE_NOOP=$((_RECONCILE_NOOP + 1))
    else
      action="republish"
      # Per ADR-0015 §Bump-kind storage scope: CDK image bumps emit
      # bump_kind=patch so re-discover runs without full-refresh. Operators
      # who need a CDK full-refresh dispatch it explicitly.
      bump_kind="patch"
      if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
        reconcile__log CHANGE "${connector_name}" \
          "would update connector definition to version ${desc_tag}"
      else
        if ! ab_set_definition_image_tag "${definition_id}" "${desc_tag}" >/dev/null; then
          reconcile__log ERROR "${connector_name}" "failed to update cdk image tag in Airbyte"
          return 1
        fi
        reconcile__log CHANGE "${connector_name}" \
          "cdk image tag: ${current_tag} → ${desc_tag}"
        _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
      fi
    fi
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-diff-definition-version:p1:inst-ddv-if-mismatch

  # @cpt-begin:cpt-insightspec-algo-reconcile-diff-definition-version:p1:inst-ddv-return-noop
  printf '%s\t%s\t%s\n' "${action}" "${bump_kind}" "${definition_id}"
  return "${rc}"
  # @cpt-end:cpt-insightspec-algo-reconcile-diff-definition-version:p1:inst-ddv-return-noop
}

# ---------------------------------------------------------------------------
# reconcile_sources <connector_name> <target_cfg_json> <secret_cfg_hash> \
#                   <definition_id> <expected_source_name>
# diff-source-config algorithm. Returns TSV "action\tsource_id" on stdout.
# Action one of: create | update | recreate | noop.
# ---------------------------------------------------------------------------
reconcile_sources() {
  local connector_name="$1" target_cfg_json="$2" secret_cfg_hash="$3"
  local definition_id="$4" expected_source_name="$5"
  local namespace_format="${6:?reconcile_sources: namespace_format (arg 6) required — from descriptor.connection.namespace, no fallback}"
  local workspace_id sources_json source_id current_cfg_json action change_class

  # @cpt-begin:cpt-insightspec-algo-reconcile-diff-source-config:p1:inst-dsc-name
  workspace_id="$(ab_workspace_id)"
  if ! sources_json="$(ab_list_sources "${workspace_id}")" || [[ -z "${sources_json}" ]]; then
    reconcile__log ERROR "${connector_name}" "Source listing failed. Reconcile stops before a create."
    return 1
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-diff-source-config:p1:inst-dsc-name

  # @cpt-begin:cpt-insightspec-algo-reconcile-diff-source-config:p1:inst-dsc-if-none
  if ! source_id="$(printf '%s' "${sources_json}" | python3 -c '
import sys, json
target = sys.argv[1]
listed = json.load(sys.stdin)
if not isinstance(listed, list):
    sys.exit("the source listing is not a list")
for s in listed:
    if isinstance(s, dict) and s.get("name") == target:
        print(s.get("sourceId", "")); break
' "${expected_source_name}")"; then
    reconcile__log ERROR "${connector_name}" "Source listing is unreadable. Reconcile stops before a create."
    return 1
  fi
  if [[ -z "${source_id}" ]]; then
    if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
      reconcile__log CHANGE "${connector_name}" \
        "would create source ${expected_source_name}"
    else
      local created
      if ! created="$(ab_create_source "${workspace_id}" "${definition_id}" \
                  "${expected_source_name}" "${target_cfg_json}")" \
          || ! source_id="$(reconcile__json_field sourceId <<<"${created}")"; then
        reconcile__log ERROR "${connector_name}" "source ${expected_source_name} create failed"
        return 1
      fi
      reconcile__log CHANGE "${connector_name}" "source ${source_id} created"
      _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
    fi
    printf 'create\t%s\n' "${source_id}"
    return 0
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-diff-source-config:p1:inst-dsc-if-none

  # @cpt-begin:cpt-insightspec-algo-reconcile-diff-source-config:p1:inst-dsc-if-stale-def
  if ! current_cfg_json="$(printf '%s' "${sources_json}" \
        | python3 "${_RECONCILE_PY_DIR}/select_source_config_by_name.py" \
            "${expected_source_name}")" \
      || ! change_class="$(reconcile_classify_change "${current_cfg_json}" "${target_cfg_json}")"; then
    reconcile__log ERROR "${connector_name}" "source ${source_id} config diff failed — the source stays as it is"
    return 1
  fi
  case "${change_class}" in
    breaking)
      action="recreate"
      if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
        reconcile__log CHANGE "${connector_name}" \
          "would recreate source ${source_id} (config change is breaking — state preserved across recreate)"
      else
        local recreate_result new_src_id recreate_rc=0
        recreate_result="$(reconcile_recreate_with_state "" "${source_id}" "${definition_id}" \
              "${expected_source_name}" "${target_cfg_json}" "${secret_cfg_hash}" \
              "${connector_name}" "${namespace_format}")" || recreate_rc=$?
        if [[ "${recreate_rc}" -eq 3 ]]; then
          return 3
        elif [[ "${recreate_rc}" -ne 0 ]]; then
          reconcile__log ERROR "${connector_name}" \
            "reconcile_recreate_with_state failed for source ${source_id}"
          return 1
        fi
        # recreate_result last line is `<new_source_id>\t<new_connection_id>`.
        new_src_id="$(printf '%s' "${recreate_result}" | tail -1 | awk -F'\t' '{print $1}')"
        if [[ -n "${new_src_id}" ]]; then
          # Use the NEW source id for the rest of the layer; the old one
          # was deleted inside reconcile_recreate_with_state.
          source_id="${new_src_id}"
        fi
        _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
      fi
      ;;
    non-breaking)
  # @cpt-end:cpt-insightspec-algo-reconcile-diff-source-config:p1:inst-dsc-if-stale-def
      # @cpt-begin:cpt-insightspec-algo-reconcile-diff-source-config:p1:inst-dsc-return-update
      action="update"
      if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
        reconcile__log CHANGE "${connector_name}" \
          "would update source ${source_id} with new credentials"
      else
        if ! ab_update_source "${source_id}" "${target_cfg_json}" \
            "${expected_source_name}" >/dev/null; then
          reconcile__log ERROR "${connector_name}" "source ${source_id} update failed — the source keeps its old config"
          return 1
        fi
        reconcile__log INFO "${connector_name}" "source ${source_id} updated"
        _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
      fi
      # @cpt-end:cpt-insightspec-algo-reconcile-diff-source-config:p1:inst-dsc-return-update
      ;;
    noop)
      action="noop"
      _RECONCILE_NOOP=$((_RECONCILE_NOOP + 1))
      ;;
    *)
      reconcile__log ERROR "${connector_name}" "source ${source_id} config diff gave '${change_class}' — the source stays as it is"
      return 1
      ;;
  esac
  printf '%s\t%s\n' "${action}" "${source_id}"
}

# ---------------------------------------------------------------------------
# reconcile_connection_has_state <connection_id>
# True when Airbyte holds a sync state for the connection.
# ---------------------------------------------------------------------------
reconcile_connection_has_state() {
  local state_json
  state_json="$(ab_get_state "$1")" || return 2
  reconcile_state_is_set "${state_json}"
}

# reconcile_state_is_set <state_json>  — false for Airbyte's `not_set` state.
reconcile_state_is_set() {
  printf '%s' "$1" | python3 -c '
import json, sys
sys.exit(0 if json.load(sys.stdin).get("stateType", "not_set") != "not_set" else 1)
'
}

# ---------------------------------------------------------------------------
# reconcile_restore_state_backup <connector_name> <source_name> <connection_id>
# Moves the state that a definition migration backed up for this source onto
# its connection, then drops the backup. A connection with a state of its own
# synced after the migration, so its state is newer and the backup is dropped.
# Any error fails the tick and keeps the backup for the next pass.
# ---------------------------------------------------------------------------
reconcile_restore_state_backup() {
  local connector_name="$1" source_name="$2" connection_id="$3"
  local backup has_state=0

  if ! backup="$(state_backup_get "${source_name}")"; then
    reconcile__log ERROR "${connector_name}" \
      "Read of Secret ${RECONCILE_STATE_BACKUP_SECRET:-} failed. The connection setup stops."
    return 1
  fi
  [[ -n "${backup}" ]] || return 0

  reconcile_connection_has_state "${connection_id}" || has_state=$?
  if [[ "${has_state}" -eq 2 ]]; then
    reconcile__log ERROR "${connector_name}" \
      "State read for connection ${connection_id} failed. The backup stays in the Secret."
    return 1
  fi
  if [[ "${has_state}" -eq 0 ]]; then
    reconcile__log WARN "${connector_name}" \
      "Connection ${connection_id} holds a state. Reconcile drops the backup of ${source_name} and does not restore it."
  elif ! ab_create_or_update_state "${connection_id}" "${backup}" >/dev/null; then
    reconcile__log ERROR "${connector_name}" \
      "State restore onto connection ${connection_id} failed. The backup stays in the Secret; the next pass retries it."
    return 1
  else
    reconcile__log CHANGE "${connector_name}" \
      "restored state onto migrated connection ${connection_id}"
  fi

  if ! state_backup_drop "${source_name}"; then
    reconcile__log ERROR "${connector_name}" \
      "Delete of the backup of ${source_name} from Secret ${RECONCILE_STATE_BACKUP_SECRET} failed. The next pass retries it."
    return 1
  fi
}

# ---------------------------------------------------------------------------
# reconcile_connections <connector_name> <source_id> <secret_cfg_hash> \
#                       <namespace> <source_name> <source_cfg_json>
# diff-connection-tags algorithm. PATCHes connection tags so the set
# contains `insight` and a single `cfg-hash:<hash>` entry. Idempotent.
# Tag-only changes do NOT set data_changed (per ADR-0008).
# On cfg-hash drift it first updates the source with <source_cfg_json>.
# ---------------------------------------------------------------------------
reconcile_connections() {
  local connector_name="$1" source_id="$2" secret_cfg_hash="$3"
  local namespace_format="${4:?reconcile_connections: namespace_format (arg 4) required — from descriptor.connection.namespace, no fallback}"
  local source_name="${5:-}"
  local source_cfg_json="${6:?reconcile_connections: source_cfg_json (arg 6) required — the merged config of the source}"
  local rotated=0
  local workspace_id connections_json filtered

  # @cpt-begin:cpt-insightspec-algo-reconcile-diff-connection-tags:p2:inst-dct-find-tag
  workspace_id="$(ab_workspace_id)"
  # SAFETY: an unread listing must stop here — read as empty, it would bootstrap
  # a second connection beside the one holding the sync state.
  if ! connections_json="$(ab_list_connections "${workspace_id}")"; then
    reconcile__log ERROR "${connector_name}" "ab_list_connections failed for source ${source_id}"
    return 1
  fi
  if ! filtered="$(printf '%s' "${connections_json}" \
        | python3 "${_RECONCILE_PY_DIR}/select_connections_by_source.py" "${source_id}")"; then
    reconcile__log ERROR "${connector_name}" "unreadable connection listing for source ${source_id}"
    return 1
  fi
  if [[ -z "${filtered}" ]]; then
    # Bootstrap path: source exists but has no connection yet (clean cluster
    # / first run). Create one with discovered schema, append_dedup sync mode,
    # manual schedule (Argo CronWorkflow is the sole scheduler — see
    # templates/cron-workflow.yaml.tpl), and reconcile tags. Caller treats
    # this as data-affecting.
    if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
      reconcile__log CHANGE "${connector_name}" \
        "source ${source_id} has no connection yet — will create one"
      printf 'created\t\n'
      return 0
    fi
    local destination_id
    destination_id="$(reconcile_resolve_destination_id "${connector_name}")" || return
    local discover_json sync_catalog source_catalog_id
    # disable_cache=true: bootstrap discover for a source whose definition may
    # have just been (re)created at a new image. Avoid a stale cached catalog.
    if ! discover_json="$(ab_discover_schema "${source_id}" true)"; then
      reconcile__log ERROR "${connector_name}" \
        "ab_discover_schema failed for source ${source_id}"
      return 1
    fi
    if ! sync_catalog="$(printf '%s' "${discover_json}" \
          | python3 "${_RECONCILE_PY_DIR}/normalize_catalog.py")"; then
      reconcile__log ERROR "${connector_name}" \
        "normalize_catalog failed for source ${source_id}"
      return 1
    fi
    # catalogId → sourceCatalogId: anchor schema-change detection to the
    # catalog this connection is being created with (see
    # reconcile_refresh_catalog for the stale-banner failure mode).
    source_catalog_id="$(printf '%s' "${discover_json}" \
      | python3 -c 'import sys,json;print(json.load(sys.stdin).get("catalogId") or "")')"
    # Airbyte connection is created with scheduleType=manual; Argo
    # CronWorkflow drives sync timing (reconcile_compute_schedule feeds the
    # CronWorkflow render in _reconcile_one_connector). Without this,
    # Airbyte's Temporal scheduler would fire syncs on its own cron in
    # parallel with Argo, landing Bronze rows without running dbt.
    local schedule_json='{"scheduleType":"manual"}'
    local tag_names_json tags_json
    # cfg-hash truncated to first 12 hex chars: Airbyte caps tag name at 30,
    # the prefix `cfg-hash:` is 9, full sha256 (64) blows the limit. 12 chars
    # = 48 bits of entropy — plenty to detect drift on this small key set.
    tag_names_json="$(python3 -c 'import sys, json; print(json.dumps(["insight", f"cfg-hash:{sys.argv[1][:12]}"]))' "${secret_cfg_hash}")"
    # Airbyte v1 schemas require Tag objects (tagId/workspaceId/name/color);
    # ab_resolve_tags creates any missing tags in the workspace and echoes
    # the resolved Tag-object array.
    tags_json="$(ab_resolve_tags "${workspace_id}" "${tag_names_json}")"
    # Named after the source it binds, which is what the two names have always
    # been: `{connector}-{source_id}-{tenant}` plus `-conn`. Resolving the
    # instance again here would answer with whichever one the API listed first.
    local conn_name="${source_name}-conn"
    local new_conn_json new_conn_id
    # RECONCILE_DRY_RUN guarded by short-circuit at top of bootstrap branch.
    # Per-connector ClickHouse schema comes ONLY from
    # descriptor.connection.namespace (passed in as namespace_format) — no
    # bronze_<connector> fallback: a hyphenated slug would otherwise produce an
    # invalid/mismatched DB name (e.g. bronze_bitbucket-cloud).
    if ! new_conn_json="$(ab_create_connection "${workspace_id}" "${source_id}" \
              "${destination_id}" "${conn_name}" "${schedule_json}" \
              "${tags_json}" "${sync_catalog}" "${namespace_format}" \
              "${source_catalog_id}")"; then
      reconcile__log ERROR "${connector_name}" \
        "ab_create_connection failed for source ${source_id}"
      return 1
    fi
    new_conn_id="$(printf '%s' "${new_conn_json}" \
      | python3 -c 'import sys,json;print(json.load(sys.stdin).get("connectionId",""))')"
    reconcile__log CHANGE "${connector_name}" \
      "connection ${new_conn_id} created"
    # Duplicate-guard for the check-then-create window above. The list at
    # line ~573 and the create here are not atomic, so two reconcile
    # executions overlapping on the same freshly-sourced connector can both
    # pass the empty-check and each create a connection (concurrencyPolicy:
    # Forbid on the CronWorkflow only serializes SCHEDULED runs, not
    # out-of-band / manually-triggered Workflow objects). Converge to one by
    # re-listing after the create and, if more than one connection now binds
    # this source, keeping a single deterministic winner and deleting the
    # rest. The winner is the lexicographically-smallest connectionId: every
    # racer computes the same one from the same set, so whichever execution
    # runs this block last leaves exactly one connection regardless of
    # ordering. Best-effort — a failed prune is logged, not fatal (the next
    # reconcile tick re-runs this same convergence).
    local post_list post_ids keep_id
    post_list="$(ab_list_connections "${workspace_id}" \
      | python3 "${_RECONCILE_PY_DIR}/select_connections_by_source.py" "${source_id}")"
    post_ids="$(printf '%s' "${post_list}" \
      | python3 -c 'import sys,json
ids=[json.loads(l)["connectionId"] for l in sys.stdin if l.strip()]
print("\n".join(sorted(i for i in ids if i)))')"
    if [[ "$(printf '%s\n' "${post_ids}" | grep -c .)" -gt 1 ]]; then
      keep_id="$(printf '%s\n' "${post_ids}" | head -n1)"
      reconcile__log CHANGE "${connector_name}" \
        "duplicate connections detected for source ${source_id}; keeping ${keep_id}, pruning others"
      while IFS= read -r dup_id; do
        [[ -n "${dup_id}" && "${dup_id}" != "${keep_id}" ]] || continue
        if ab_delete_connection "${dup_id}" >/dev/null 2>&1; then
          reconcile__log CHANGE "${connector_name}" \
            "pruned duplicate connection ${dup_id}"
        else
          reconcile__log ERROR "${connector_name}" \
            "failed to prune duplicate connection ${dup_id} (will retry next tick)"
        fi
      done <<< "${post_ids}"
      new_conn_id="${keep_id}"
    fi
    # RECONCILE_DRY_RUN guarded by the early return in this branch above.
    if [[ -n "${source_name}" ]] \
       && ! reconcile_restore_state_backup "${connector_name}" "${source_name}" "${new_conn_id}"; then
      return 1
    fi
    _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
    printf 'created\t%s\n' "${new_conn_id}"
    return 0
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-diff-connection-tags:p2:inst-dct-find-tag

  while IFS= read -r conn_line; do
    [[ -n "${conn_line}" ]] || continue
    local connection_id existing_tags_json desired_action
    connection_id="$(printf '%s' "${conn_line}" | python3 -c 'import sys,json;print(json.load(sys.stdin)["connectionId"])')"
    existing_tags_json="$(printf '%s' "${conn_line}" | python3 -c 'import sys,json;print(json.dumps(json.load(sys.stdin).get("tags",[])))')"
    if [[ "${RECONCILE_DRY_RUN:-0}" -eq 0 ]]; then
      local destination_id
      destination_id="$(printf '%s' "${conn_line}" | python3 -c 'import sys,json;print(json.load(sys.stdin)["destinationId"] or "")')"
      if [[ -z "${destination_id}" ]]; then
        reconcile__log ERROR "${connector_name}" "Airbyte connection has no destination ID."
        return 1
      fi
      reconcile_converge_destination_credentials "${connector_name}" "${destination_id}" || return 1
    fi
    if [[ -n "${source_name}" ]]; then
      reconcile_converge_connection_name "${connector_name}" "${connection_id}" \
        "$(printf '%s' "${conn_line}" | python3 -c 'import sys,json;print(json.load(sys.stdin).get("name") or "")')" \
        "${source_name}-conn" || return 1
      if [[ "${RECONCILE_DRY_RUN:-0}" -ne 1 ]] \
         && ! reconcile_restore_state_backup "${connector_name}" "${source_name}" "${connection_id}" >&2; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
        return 1
      fi
    fi

    # @cpt-begin:cpt-insightspec-algo-reconcile-diff-connection-tags:p2:inst-dct-if-drift
    desired_action="$(python3 "${_RECONCILE_PY_DIR}/tag_drift_check.py" \
      "${existing_tags_json}" "${secret_cfg_hash}")"
    if [[ "${desired_action}" == "patch_tags" ]]; then
      if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
        reconcile__log CHANGE "${connector_name}" "would rotate source ${source_id} credentials (cfg-hash drift)"
        reconcile__log CHANGE "${connector_name}" \
          "would tag connection ${connection_id} as managed by Insight (cfg-hash ${secret_cfg_hash})"
      else
        # WORKAROUND: Airbyte masks a secret on read, so classify_change cannot
        # see a rotated one. The cfg-hash tag is the rotation signal.
        # INVARIANT: ab_update_source runs only when the tags of the connection
        # drift. Each update retires the previous secret version, and a sync
        # that still reads it fails.
        if [[ "${rotated}" -eq 0 ]]; then
          if ! ab_update_source "${source_id}" "${source_cfg_json}" "${source_name}" >/dev/null; then
            reconcile__log ERROR "${connector_name}" \
              "ab_update_source failed during rotation for ${source_id}. The cfg-hash tag stays as it is."
            return 1
          fi
          reconcile__log INFO "${connector_name}" "rotated source ${source_id} credentials (cfg-hash drift)"
          rotated=1
        fi
        adopt_tag_connection "${connection_id}" "${secret_cfg_hash}" "${existing_tags_json}"
        reconcile__log CHANGE "${connector_name}" \
          "connection ${connection_id} tags updated"
        _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
      fi
      # Caller's `tail -1 | cut -f1` reads this to decide whether to fire
      # a sync trigger. Emit the action so cfg-hash rotations are seen.
      # The third field is the catalog tag (see reconcile_catalog_tag);
      # adopt_tag_connection keeps it.
      printf 'patch_tags\t%s\t%s\n' "${connection_id}" "$(reconcile__catalog_tag_of "${existing_tags_json}")"
    else
      _RECONCILE_NOOP=$((_RECONCILE_NOOP + 1))
      printf 'noop\t%s\t%s\n' "${connection_id}" "$(reconcile__catalog_tag_of "${existing_tags_json}")"
    fi
    # @cpt-end:cpt-insightspec-algo-reconcile-diff-connection-tags:p2:inst-dct-if-drift
  done <<<"${filtered}"
}

# ---------------------------------------------------------------------------
# reconcile_converge_connection_name <connector_name> <connection_id>
#                                    <current_name> <expected_name>
# The schedule finds its connection by name, so a connection with another
# name is renamed in place. Its id and sync state stay.
# ---------------------------------------------------------------------------
reconcile_converge_connection_name() {
  local connector_name="$1" connection_id="$2" current_name="$3" expected_name="$4"
  [[ "${current_name}" != "${expected_name}" ]] || return 0
  if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    reconcile__log CHANGE "${connector_name}" "would rename connection ${current_name} to ${expected_name}" >&2
    return 0
  fi
  if ! ab_rename_connection "${connection_id}" "${expected_name}" >/dev/null; then
    reconcile__log ERROR "${connector_name}" "failed to rename connection ${connection_id} to ${expected_name}" >&2
    return 1
  fi
  reconcile__log CHANGE "${connector_name}" "renamed connection ${current_name} to ${expected_name}" >&2
  _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
}

# ---------------------------------------------------------------------------
# reconcile_catalog_tag <type> <version> <cdk_image>
# The connection tag that says its sync_catalog was discovered from this
# definition: `catalog:` + 12 hex of what reconcile_definitions compares
# (the version for nocode, the image for cdk). Airbyte caps a tag at 30
# characters. A connection without it has a catalog of unknown age.
# ---------------------------------------------------------------------------
reconcile_catalog_tag() {
  local key="$1|$2"
  [[ "$1" == "cdk" ]] && key="$1|$3"
  [[ -n "${4:-}" ]] && key+="|$4"
  python3 -c 'import hashlib, sys
print("catalog:" + hashlib.sha256(sys.argv[1].encode()).hexdigest()[:12])' "${key}"
}

# reconcile__catalog_tag_of <tags_json> — the `catalog:` tag among them, or "".
reconcile__catalog_tag_of() {
  python3 -c 'import json, sys
for t in json.loads(sys.argv[1] or "[]"):
    n = t.get("name") if isinstance(t, dict) else t
    if isinstance(n, str) and n.startswith("catalog:"):
        print(n)
        break' "$1"
}

# ---------------------------------------------------------------------------
# reconcile_record_catalog <connector_name> <connection_id> <catalog_tag>
# Replaces the connection's `catalog:` tag with <catalog_tag>, keeping every
# other tag. Written last, once the catalog is refreshed and the schedule
# released, so a pass cut off before then is redone by the next one.
# ---------------------------------------------------------------------------
reconcile_record_catalog() {
  local connector_name="$1" connection_id="$2" catalog_tag="$3"
  local conn_json names_json tags_json
  if ! conn_json="$(ab_get_connection "${connection_id}")" \
      || ! names_json="$(python3 -c 'import json, sys
names = []
for t in json.load(sys.stdin).get("tags") or []:
    n = t.get("name") if isinstance(t, dict) else t
    if isinstance(n, str) and not n.startswith("catalog:") and n not in names:
        names.append(n)
print(json.dumps(names + [sys.argv[1]]))' "${catalog_tag}" <<<"${conn_json}")" \
      || ! tags_json="$(ab_resolve_tags "$(ab_workspace_id)" "${names_json}")" \
      || ! ab_patch_connection_tags "${connection_id}" "${tags_json}" >/dev/null; then
    reconcile__log ERROR "${connector_name}" \
      "failed to tag connection ${connection_id} with ${catalog_tag}; the next pass refreshes its catalog again"
    return 1
  fi
}

# ---------------------------------------------------------------------------
# reconcile_refresh_catalog <connector_name> <source_id> <connection_id>
# Per ADR-0015 / cpt-insightspec-algo-reconcile-refresh-catalog-on-republish:
# called whenever the definition was republished, or the connection's
# catalog tag does not name the current definition, and a connection already
# exists. Re-discovers the source schema, normalizes to append_dedup with
# every stream and field selected, then POSTs /connections/update to PATCH
# the sync_catalog in place. State (per-stream cursors) survives the
# update because Airbyte keys state on (connectionId, streamName), not on
# catalog shape.
# Returns 0 on success or noop (dry-run / connection_id empty), 1 on
# discover or update failure.
# ---------------------------------------------------------------------------
reconcile_refresh_catalog() {
  local connector_name="$1" source_id="$2" connection_id="$3"
  if [[ -z "${connection_id}" ]]; then
    # Bootstrap path: caller will have already created the connection with
    # a freshly-discovered catalog. Nothing to refresh.
    return 0
  fi
  if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    reconcile__log CHANGE "${connector_name}" \
      "would refresh sync_catalog on connection ${connection_id} (re-discover; new streams/fields auto-enabled)"
    return 0
  fi
  local discover_json sync_catalog source_catalog_id
  # disable_cache=true: this refresh runs on republish (definition/image
  # changed). Airbyte's discover cache is keyed by source config — unchanged
  # on an image-only bump — so a cached discover would return the OLD schema
  # and new fields would never reach the sync_catalog. Force a fresh discover.
  if ! discover_json="$(ab_discover_schema "${source_id}" true)"; then
    reconcile__log ERROR "${connector_name}" \
      "ab_discover_schema failed during catalog refresh for source ${source_id}"
    return 1
  fi
  if ! sync_catalog="$(printf '%s' "${discover_json}" \
        | python3 "${_RECONCILE_PY_DIR}/normalize_catalog.py")"; then
    reconcile__log ERROR "${connector_name}" \
      "normalize_catalog failed during catalog refresh for source ${source_id}"
    return 1
  fi
  # catalogId anchors the connection's sourceCatalogId to the catalog we just
  # applied — without it Airbyte keeps comparing new discovers against the
  # bootstrap-era catalog and shows "Schema changes detected" forever.
  # Missing catalogId (older Airbyte) degrades to the previous behaviour.
  source_catalog_id="$(printf '%s' "${discover_json}" \
    | python3 -c 'import sys,json;print(json.load(sys.stdin).get("catalogId") or "")')"
  if [[ -z "${source_catalog_id}" ]]; then
    reconcile__log WARN "${connector_name}" \
      "discover_schema returned no catalogId — sourceCatalogId not updated (schema-change banner may persist)"
  fi
  if ! ab_update_connection_sync_catalog "${connection_id}" "${sync_catalog}" \
        "${source_catalog_id}" >/dev/null; then
    reconcile__log ERROR "${connector_name}" \
      "ab_update_connection_sync_catalog failed for connection ${connection_id}"
    return 1
  fi
  reconcile__log CHANGE "${connector_name}" \
    "sync_catalog refreshed on connection ${connection_id} (new streams/fields auto-enabled)"
  return 0
}

# ---------------------------------------------------------------------------
# reconcile_recreate_with_state <connection_id> <source_id> <definition_id> \
#                               <source_name> <target_cfg_json> <cfg_hash> \
#                               <connector_name>
# Decision #5: state_export → delete → create_source → create_connection
# → state_import. If <connection_id> empty, the function looks up the
# connection bound to <source_id> first. <connector_name> is the
# descriptor slug (e.g. `bitbucket-cloud`) and drives the connection's
# bronze_<connector> namespace; passed explicitly because parsing it
# out of source_name breaks for slugs containing `-`.
# ---------------------------------------------------------------------------
reconcile_recreate_with_state() {
  local connection_id="$1" source_id="$2" definition_id="$3"
  local source_name="$4" target_cfg_json="$5" cfg_hash="$6"
  local connector_name="${7:?reconcile_recreate_with_state: connector_name (arg 7) is required}"
  local namespace_format="${8:?reconcile_recreate_with_state: namespace_format (arg 8) required — from descriptor.connection.namespace, no fallback}"
  local workspace_id

  workspace_id="$(ab_workspace_id)"

  # Defensive dry-run guard: callers (reconcile_sources) already short-circuit
  # before calling us, but enforce here too per dod-reconcile-dry-run-non-destructive.
  if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    reconcile__log CHANGE "${source_name}" \
      "would recreate source ${source_id} (config change is breaking — state preserved across recreate)"
    return 0
  fi

  # If caller didn't supply, find the (single) connection for this source.
  if [[ -z "${connection_id}" ]]; then
    if ! connection_id="$(ab_list_connections "${workspace_id}" \
          | python3 "${_RECONCILE_PY_DIR}/select_connection_by_source.py" "${source_id}")"; then
      reconcile__log ERROR "${source_name}" "Connection listing failed. The recreate stops before a delete."
      return 1
    fi
  fi

  # @cpt-begin:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-try
  # INVARIANT: the state goes to the backup Secret before the delete. A pass
  # that stops after the delete leaves no source, and the next pass restores
  # the state onto the connection it creates.
  local state_json="" state_backed_up=0
  if [[ -n "${connection_id}" ]]; then
    if ! state_json="$(ab_get_state "${connection_id}")"; then
      reconcile__log ERROR "${source_name}" "State export for connection ${connection_id} failed. The recreate stops before a delete."
      return 1
    fi
  fi
  if [[ -n "${connection_id}" ]] && reconcile_state_is_set "${state_json}"; then
    if ! printf '%s' "${state_json}" | state_backup_put "${source_name}"; then
      reconcile__log ERROR "${source_name}" \
        "State backup to Secret ${RECONCILE_STATE_BACKUP_SECRET:-} failed. The recreate stops before a delete."
      return 1
    fi
    reconcile__log INFO "${source_name}" "State of ${source_name} is in Secret ${RECONCILE_STATE_BACKUP_SECRET:-}."
    state_backed_up=1
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-try

  local destination_id
  destination_id="$(reconcile_resolve_destination_id "${connector_name}")" || return

  # @cpt-begin:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-delete
  # RECONCILE_DRY_RUN guarded at top of reconcile_recreate_with_state.
  if ! ab_delete_source "${source_id}" >/dev/null; then
    reconcile__log ERROR "${source_name}" "Delete of source ${source_id} failed. The recreate stops before a create."
    return 1
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-delete

  # @cpt-begin:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-create
  local new_source_json new_source_id
  # RECONCILE_DRY_RUN guarded at top of reconcile_recreate_with_state.
  if ! new_source_json="$(ab_create_source "${workspace_id}" "${definition_id}" \
                      "${source_name}" "${target_cfg_json}")" \
      || ! new_source_id="$(reconcile__json_field sourceId <<<"${new_source_json}")"; then
    reconcile__log ERROR "${source_name}" \
      "Source create failed after the delete. The state stays in Secret ${RECONCILE_STATE_BACKUP_SECRET:-}; the next pass restores it."
    return 1
  fi

  # Airbyte connection re-created with scheduleType=manual; Argo
  # CronWorkflow is the sole scheduler (see bootstrap branch of
  # reconcile_connections for rationale).
  local schedule_json='{"scheduleType":"manual"}'
  local tag_names_json tags_json
  # cfg-hash truncated to 12 hex (Airbyte tag-name max is 30; 'cfg-hash:'+12 = 21).
  tag_names_json="$(python3 -c 'import sys, json; print(json.dumps(["insight", f"cfg-hash:{sys.argv[1][:12]}"]))' "${cfg_hash}")"
  # Airbyte v1 schemas require Tag objects on connection create/patch.
  tags_json="$(ab_resolve_tags "${workspace_id}" "${tag_names_json}")"
  local new_conn_json new_connection_id
  # RECONCILE_DRY_RUN guarded at top of reconcile_recreate_with_state.
  if ! new_conn_json="$(ab_create_connection "${workspace_id}" "${new_source_id}" \
                    "${destination_id}" "${source_name}-conn" "${schedule_json}" \
                    "${tags_json}" "" "${namespace_format}")" \
      || ! new_connection_id="$(reconcile__json_field connectionId <<<"${new_conn_json}")"; then
    reconcile__log ERROR "${source_name}" \
      "Connection create for source ${new_source_id} failed. The state stays in Secret ${RECONCILE_STATE_BACKUP_SECRET:-}; the next pass restores it."
    return 1
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-create

  # @cpt-begin:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-import
  # RECONCILE_DRY_RUN guarded at top of reconcile_recreate_with_state.
  if [[ "${state_backed_up}" -eq 1 ]] \
      && ! reconcile_restore_state_backup "${connector_name}" "${source_name}" "${new_connection_id}"; then
    return 1
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-import

  # @cpt-begin:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-tag
  if [[ -n "${new_connection_id}" ]]; then
    # RECONCILE_DRY_RUN guarded at top of reconcile_recreate_with_state.
    ab_patch_connection_tags "${new_connection_id}" "${tags_json}" >/dev/null
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-tag

  # @cpt-begin:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-return
  reconcile__log CHANGE "${source_name}" \
    "recreated: new source ${new_source_id}, new connection ${new_connection_id} (state preserved)"
  printf '%s\t%s\n' "${new_source_id}" "${new_connection_id}"
  # @cpt-end:cpt-insightspec-algo-reconcile-export-import-state-on-recreate:p1:inst-eisor-return
}

# ---------------------------------------------------------------------------
# reconcile_gc_orphans
# Delete connections + sources tagged `insight` whose connector descriptor
# no longer exists on disk. Skipped entirely when --no-gc was passed by
# the caller (reconcile_run sets RECONCILE_NO_GC=1 in that case). DoD:
# cpt-insightspec-dod-reconcile-gc-protected-by-no-gc-flag
# ---------------------------------------------------------------------------
reconcile_gc_orphans() {
  # @cpt-begin:cpt-insightspec-algo-reconcile-gc-orphans:p2:inst-gc-conn-loop
  if [[ "${RECONCILE_NO_GC:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    reconcile__log INFO "gc" "skipped (--no-gc set)"
    return 0
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-gc-orphans:p2:inst-gc-conn-loop

  local workspace_id descriptors_tsv known_names tenant
  tenant="$(reconcile_compute_tenant gc)" || return 1
  workspace_id="$(ab_workspace_id)"
  descriptors_tsv="$(disc_load_descriptors)"
  known_names="$(printf '%s\n' "${descriptors_tsv}" \
    | python3 "${_RECONCILE_PY_DIR}/extract_descriptor_names.py")"

  local connections_json sources_json
  connections_json="$(ab_list_connections "${workspace_id}")"
  sources_json="$(ab_list_sources "${workspace_id}")"

  # @cpt-begin:cpt-insightspec-algo-reconcile-gc-orphans:p2:inst-gc-conn-orphan
  # Hand the payloads over as file descriptors, never as argv: Linux caps a
  # single argv string at MAX_ARG_STRLEN (128 KiB) and `connections/list`
  # carries a full syncCatalog per connection, so an inline blob fails
  # execve with E2BIG (`Argument list too long`) once enough streams exist.
  local orphan_lines
  if ! orphan_lines="$(python3 "${_RECONCILE_PY_DIR}/find_orphan_connections.py" \
        <(printf '%s' "${known_names}") \
        <(printf '%s' "${sources_json}") \
        <(printf '%s' "${connections_json}") \
        "${tenant}")"; then
    reconcile__log ERROR "gc" "orphan selection refused the Airbyte listing. The GC deleted nothing."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 1
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-gc-orphans:p2:inst-gc-conn-orphan

  # @cpt-begin:cpt-insightspec-algo-reconcile-gc-orphans:p2:inst-gc-src-loop
  # Re-delimit on US (\037) before reading: `IFS=$'\t' read` would coalesce empty
  # fields (TAB is IFS-whitespace), so an orphan row with an empty conn_name (or
  # any empty middle field) would shift columns and mis-target the deletion.
  while IFS=$'\037' read -r conn_id src_id conn_name; do
    [[ -n "${conn_id}" ]] || continue
    if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
      reconcile__log CHANGE "${conn_name}" \
        "would garbage-collect orphan connection ${conn_id} and source ${src_id}"
    else
      # connection deletes cascade in newer Airbyte but we delete source
      # explicitly to be safe (Airbyte private API).
      ab_delete_source "${src_id}" >/dev/null
      reconcile__log CHANGE "${conn_name}" \
        "garbage-collected orphan connection ${conn_id} and source ${src_id}"
      _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
    fi
  done < <(printf '%s\n' "${orphan_lines}" | tr '\t' '\037')
  # @cpt-end:cpt-insightspec-algo-reconcile-gc-orphans:p2:inst-gc-src-loop
}

# ---------------------------------------------------------------------------
# reconcile_instance_settings <name> <connector_dir> <source_id> <secret_data_json>
# Prints the fields of the instance's settings ConfigMap as a JSON object, or
# `{}` when the descriptor declares no settings.fields or no ConfigMap names
# the instance in the tenant INSIGHT_TENANT_ID. Returns 1 when the ConfigMap is
# unreadable or unusable.
# ---------------------------------------------------------------------------
reconcile_instance_settings() {
  local name="$1" connector_dir="$2" source_id="$3" secret_data_json="$4"
  local fields listing secret_keys
  fields="$(python3 "${_RECONCILE_PY_DIR}/parse_descriptor.py" \
    --descriptor "${connector_dir}/descriptor.yaml" --field settings.fields 2>/dev/null)"
  if [[ -z "${fields}" ]]; then
    printf '{}'
    return 0
  fi

  if ! listing="$(kubectl -n "${INSIGHT_NAMESPACE}" get configmap \
      -l "${SECRET_LABEL_SELECTOR:-app.kubernetes.io/part-of=insight}" -o json)"; then
    reconcile__log ERROR "${name}" "settings ConfigMap read failed — the source stays as it is"
    return 1
  fi
  fields="$(printf '%s\n' "${fields}" | python3 -c 'import json, re, sys; print(json.dumps([f for f in sys.stdin.read().split() if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", f)]))')"
  secret_keys="$(printf '%s' "${secret_data_json}" | python3 -c 'import json, sys; print(json.dumps(sorted(json.load(sys.stdin))))')"

  if ! printf '%s' "${listing}" | python3 "${_RECONCILE_PY_DIR}/connector_settings.py" \
      --connector "${name}" --source-id "${source_id}" --tenant "${INSIGHT_TENANT_ID}" \
      --install-tenant "${RECONCILE_INSTALL_TENANT_ID:-${INSIGHT_TENANT_ID}}" \
      --fields "${fields}" --secret-keys "${secret_keys}"; then
    reconcile__log ERROR "${name}" "settings ConfigMap of source ${source_id} is unusable — the source stays as it is"
    return 2
  fi
}

# ---------------------------------------------------------------------------
# reconcile_dry_run [args...]
# Read-only diff: sets RECONCILE_DRY_RUN=1 and delegates to reconcile_run.
# ---------------------------------------------------------------------------
reconcile_dry_run() {
  RECONCILE_DRY_RUN=1 reconcile_run "$@"
}

# ---------------------------------------------------------------------------
# reconcile_run [opt_dry_run [opt_no_sync_trigger [opt_no_gc [opt_connector \
#               [opt_source_id [opt_tenant]]]]]]
# Top-level orchestrator. Runs one pass for each tenant of the connector
# Secrets (_reconcile_tenant). Each pass iterates descriptors, validates secrets, calls
# layered reconcilers (definition, source, connection), applies Argo
# CronWorkflow (idempotent), submits sync-trigger on data-affecting changes,
# then runs optional GC. Returns 0 on success, 2 if any layer logged ERROR.
# ---------------------------------------------------------------------------
# ---------------------------------------------------------------------------
# _reconcile_one_connector <name> <connector_dir> <version> <type> <cdk_image> \
#                          <dbt_select> <namespace> <source_id> \
#                          <secret_name> <opt_dry_run> \
#                          <opt_no_sync_trigger> <opt_connector> <opt_source_id> \
#                          <workspace_id>
# One INSTANCE of one connector — a descriptor and the Secret that configures
# it. Extracted from the main loop so a single instance's failure can't kill the
# whole reconcile run. We deliberately do NOT enable `set -e` here — failures
# bubble up through explicit `if ! ...; then` branches and are reported via
# return codes.
#
# An empty <secret_name> is a descriptor no Secret names: not installed here.
# Returns 0 on success, non-zero on any per-layer failure.
# ---------------------------------------------------------------------------
_reconcile_one_connector() {
  local name="$1" connector_dir="$2" version="$3" type="$4" cdk_image="$5" dbt_select="$6"
  local ns_format="$7" source_id_label="$8" secret_name="$9"
  local opt_dry_run="${10}" opt_no_sync_trigger="${11}" opt_connector="${12}" opt_source_id="${13}"
  local workspace_id="${14}"
  set +e  # explicit per-call error handling below

  if [[ -n "${opt_connector}" && "${name}" != "${opt_connector}" ]]; then
    _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
    return 0
  fi
  # Narrowing to one instance never widens: `--source-id` is only accepted
  # beside `--connector`, so the connector has already matched here.
  if [[ -n "${opt_source_id}" && "${source_id_label}" != "${opt_source_id}" ]]; then
    _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
    return 0
  fi

  # No Secret names this descriptor -> cascade-delete chain (per ADR-0007 /
  # KEY DECISION #7). One read of the Secrets decided it for every connector at
  # once, so this cannot be the connector the API happened not to answer about
  # — a failed read stopped the tick before the loop began.
  if [[ -z "${secret_name}" ]]; then
    if [[ "${_RECONCILE_HELD:-}" == *"|${name}|"* ]]; then
      _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
      return 0
    fi
    if ! reconcile_cascade_delete "${name}"; then
      return 1
    fi
    # Only an actual removal is a change; an uninstalled descriptor (no
    # Secret, no Airbyte/Argo resources) is a skip — otherwise every
    # not-configured connector inflates the changed-count each tick.
    if [[ "${_RECONCILE_CASCADE_REMOVED:-0}" -eq 1 ]]; then
      _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
    else
      _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
    fi
    return 0
  fi

  local secret_json secret_revision="" cfg_hash="" secret_data_json="" managed_by=""
  if ! secret_json="$(disc_get_secret "${secret_name}" --ignore-not-found -o json 2>/dev/null)"; then
    reconcile__log ERROR "${name}" "The read of the Secret of instance ${source_id_label} failed. Nothing changed."
    return 1
  fi
  if [[ -z "${secret_json}" ]]; then
    reconcile__log INFO "${name}" "The Secret of instance ${source_id_label} is gone. Nothing changed."
    return 0
  fi
  secret_revision="$(jq -r '.metadata.resourceVersion // ""' <<<"${secret_json}" 2>/dev/null)"
  managed_by="$(jq -r --arg label "${ARGO_MANAGED_BY_LABEL}" '.metadata.labels[$label] // ""' <<<"${secret_json}" 2>/dev/null)"
  cfg_hash="$(jq -c '.data // {}' <<<"${secret_json}" 2>/dev/null | python3 "${_RECONCILE_PY_DIR}/compute_cfg_hash.py")"
  secret_data_json="$(python3 "${_RECONCILE_PY_DIR}/extract_secret_data.py" <<<"${secret_json}")"
  if [[ -z "${secret_revision}" || -z "${cfg_hash}" || -z "${secret_data_json}" ]]; then
    reconcile__log ERROR "${name}" "The Secret of instance ${source_id_label} has no revision or no readable data. Nothing changed."
    return 1
  fi

  local instance=("${name}" "${source_id_label}" "${secret_name}" "${secret_revision}" "${opt_source_id}")
  local cannot_build="Insight cannot prepare the settings of this connector. Ask your operator."

  # Invalid Secret -> WARN + skip (per ADR-0007 / KEY DECISION #7).
  local missing_field="" valid=0
  missing_field="$(valsec_check_secret "${connector_dir}" "${secret_data_json}" 2>/dev/null)" || valid=$?
  if [[ "${valid}" -eq 2 ]]; then
    log_line WARN "${name}/${source_id_label}: required field \"${missing_field:-unknown}\" missing in Secret — skipping"
    _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
    _reconcile_refuse_instance "${instance[@]}" "The required field ${missing_field:-unknown} has no value."
    return
  elif [[ "${valid}" -ne 0 ]]; then
    reconcile__log ERROR "${name}" "The validation of the Secret of instance ${source_id_label} failed. Nothing changed."
    return 1
  fi

  local data_changed=0
  local rc=0

  # Layer 1 — definition
  local def_result def_id def_action def_bump_kind def_rc=0
  def_result="$(reconcile_definitions "${workspace_id}" "${name}" "${version}" "${type}" "${connector_dir}" "${cdk_image}")" \
    || def_rc=$?
  if [[ "${def_rc}" -ne 0 ]]; then
    log_line ERROR "${name}: failed to reconcile connector definition"
    [[ "${def_rc}" -ne 2 ]] || _reconcile_refuse_instance "${instance[@]}" "This version of Insight cannot run this connector. Ask your operator."
    return 1
  fi
  # TSV `action\tbump_kind\tdef_id` per ADR-0015. `awk -F'\t'` (not `cut`)
  # so a missing-tab line collapses to empty in the trailing fields rather
  # than mirroring field 1 into 2 and 3 (defeats the empty-def_id guard
  # below).
  def_action="$(printf '%s' "${def_result}" | tail -1 | awk -F'\t' '{print $1}')"
  def_bump_kind="$(printf '%s' "${def_result}" | tail -1 | awk -F'\t' '{print $2}')"
  def_id="$(printf '%s' "${def_result}" | tail -1 | awk -F'\t' '{print $3}')"
  [[ -n "${def_bump_kind}" ]] || def_bump_kind="none"
  if [[ -z "${def_id}" ]]; then
    reconcile__log WARN "${name}" "definition not ready — skipping source and connection setup"
    _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
    _reconcile_refuse_instance "${instance[@]}" "The connector is not ready yet. Insight checks it again within 15 minutes."
    return
  fi
  if [[ "${def_action}" == "migrate" ]]; then
    reconcile__log WARN "${name}" "The definition needs a migration to ${cdk_image}. The next full tick migrates it. This run skips ${name}."
    _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
    _reconcile_refuse_instance "${instance[@]}" "The connector is being updated. Insight checks it again within 15 minutes."
    return
  fi
  [[ "${def_action}" == "republish" ]] && data_changed=1

  # Layer 2 — source
  local tenant_id="${INSIGHT_TENANT_ID:-}"
  local expected_source_name="${name}-${source_id_label}-${tenant_id}"

  # Fields the platform owns rather than the tenant. The K8s Secret carries
  # connector-specific credentials only; identity (`insight_tenant_id`,
  # `insight_source_id`) and the git-cli-proxy address and source token are added here so
  # the operator never has to duplicate them into the secret payload.
  local injected_json="{}" uses_git_proxy
  # Lowercased: parse_descriptor prints the YAML boolean as Python renders it
  # (`True`), its no-PyYAML fallback prints the raw token (`true`).
  uses_git_proxy="$(python3 "${_RECONCILE_PY_DIR}/parse_descriptor.py" \
    --descriptor "${connector_dir}/descriptor.yaml" --field platform_config.git_proxy 2>/dev/null \
    | tr '[:upper:]' '[:lower:]')"
  if [[ "${uses_git_proxy}" == "true" ]]; then
    if [[ -z "${GIT_PROXY_URL:-}" || -z "${GIT_PROXY_TOKEN:-}" ]]; then
      reconcile__log WARN "${name}" "descriptor sets platform_config.git_proxy but GIT_PROXY_URL/GIT_PROXY_TOKEN are absent from this environment — skipping connector (deploy the proxy with gitCliProxy.deploy=true, which publishes both into this CronJob)."
      _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
      _reconcile_refuse_instance "${instance[@]}" "This connector needs a setting that your operator has not configured. Ask your operator."
      return
    fi
    if ! injected_json="$(python3 "${_RECONCILE_PY_DIR}/git_proxy_injection.py" "${tenant_id}" "${source_id_label}")"; then
      reconcile__log ERROR "${name}" "cannot mint the git-cli-proxy token for this source"
      _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
      _reconcile_refuse_instance "${instance[@]}" "${cannot_build}"
      return 1
    fi
  fi

  local settings_json settings_rc=0
  settings_json="$(reconcile_instance_settings "${name}" "${connector_dir}" "${source_id_label}" "${secret_data_json}")" \
    || settings_rc=$?
  if [[ "${settings_rc}" -ne 0 ]]; then
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    [[ "${settings_rc}" -ne 2 ]] || _reconcile_refuse_instance "${instance[@]}" "The settings of this connector are not valid."
    return 1
  fi
  # INVARIANT: a settings value can exceed the size of one exec argument, so
  # config JSON reaches a helper through stdin or a file, never through argv.
  if ! injected_json="$(python3 -c 'import json, sys; print(json.dumps({**json.load(open(sys.argv[1])), **json.load(open(sys.argv[2]))}, sort_keys=True))' \
      <(printf '%s' "${injected_json}") <(printf '%s' "${settings_json}"))" || [[ -z "${injected_json}" ]]; then
    reconcile__log ERROR "${name}" "cannot merge the settings into the injected platform fields — the source stays as it is"
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    _reconcile_refuse_instance "${instance[@]}" "${cannot_build}"
    return 1
  fi

  if [[ "${injected_json}" != "{}" ]]; then
    if ! cfg_hash="$(printf '%s' "${injected_json}" | python3 "${_RECONCILE_PY_DIR}/platform_cfg_hash.py" "${cfg_hash}")" \
        || [[ -z "${cfg_hash}" ]]; then
      reconcile__log ERROR "${name}" "cannot fold the injected platform fields into the cfg-hash"
      _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
      _reconcile_refuse_instance "${instance[@]}" "${cannot_build}"
      return 1
    fi
  fi

  local spec_json=""
  if [[ "${RECONCILE_DRY_RUN:-0}" -eq 0 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    spec_json="$(ab_source_definition_spec "${workspace_id}" "${def_id}")" || return 1
  fi

  local source_cfg_json compose_rc=0
  source_cfg_json="$(python3 "${_RECONCILE_PY_DIR}/compose_source_config.py" \
      --tenant-id "${tenant_id}" --source-id "${source_id_label}" \
      --injected-file <(printf '%s' "${injected_json}") --spec-file <(printf '%s' "${spec_json}") \
      <<<"${secret_data_json}")" || compose_rc=$?
  if [[ "${compose_rc}" -eq 3 ]]; then
    reconcile__log WARN "${name}" "A value in the Secret of instance ${source_id_label} does not have the type of the spec."
    _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
    _reconcile_refuse_instance "${instance[@]}" "${source_cfg_json}"
    return
  fi
  if [[ "${compose_rc}" -ne 0 || -z "${source_cfg_json}" ]]; then
    reconcile__log ERROR "${name}" "cannot compose the source config — the source stays as it is"
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    _reconcile_refuse_instance "${instance[@]}" "${cannot_build}"
    return 1
  fi

  # Destination ClickHouse schema (bronze namespace) comes ONLY from
  # descriptor.connection.namespace — no bronze_<slug> fallback. Missing/empty
  # → WARN + skip (a hyphenated slug would otherwise create a mismatched DB,
  # e.g. bronze_bitbucket-cloud vs the descriptor's bronze_bitbucket_cloud).
  if [[ -z "${ns_format}" ]]; then
    reconcile__log WARN "${name}" "descriptor connection.namespace is missing/empty — skipping connector (no bronze_<slug> fallback). Set connection.namespace in ${connector_dir}/descriptor.yaml."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    _reconcile_refuse_instance "${instance[@]}" "${cannot_build}"
    return 1
  fi

  : "${opt_dry_run}"
  if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    _reconcile_provision_instance "${name}" "${version}" "${type}" "${cdk_image}" "${dbt_select}" "${ns_format}" \
    "${source_id_label}" "${secret_name}" "${cfg_hash}" "${def_id}" "${def_action}" "${def_bump_kind}" \
    "${data_changed}" "${opt_no_sync_trigger}" "${expected_source_name}" "${source_cfg_json}"
    return
  fi

  local check=passed needed=0
  reconcile__check_needed "${expected_source_name}" "${cfg_hash}" || needed=$?
  if [[ "${needed}" -eq 2 ]]; then
    reconcile__log ERROR "${name}" "The Airbyte read before the check of instance ${source_id_label} failed. Nothing changed."
    return 1
  fi
  if [[ "${needed}" -eq 0 ]]; then
    if [[ -z "${opt_source_id}" ]] && (( _RECONCILE_CHECK_SECS >= RECONCILE_TICK_CHECK_BUDGET_SECS )); then
      reconcile__log INFO "${name}" "The check budget of this tick is used up. The next tick checks instance ${source_id_label}."
      _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
      return 0
    fi
    local started="${SECONDS}"
    check="$(reconcile_check_instance "${workspace_id}" "${def_id}" "${source_cfg_json}" "${spec_json}")" || return 1
    _RECONCILE_CHECK_SECS=$(( _RECONCILE_CHECK_SECS + SECONDS - started ))
    if [[ -z "${opt_source_id}" ]] && (( _RECONCILE_CHECK_SECS >= RECONCILE_TICK_CHECK_BUDGET_SECS )); then
      reconcile__log WARN "${name}" "The check of instance ${source_id_label} used up the check budget of this tick. The next tick does the later checks."
    fi
  fi

  local held=0
  _reconcile_lock_revision "${name}" "${source_id_label}" "${secret_name}" "${secret_revision}" || held=$?
  case "${held}" in
    0) ;;
    3) return 0 ;;
    *) return 1 ;;
  esac

  if [[ "${check}" != passed ]]; then
    reconcile__check_needed "${expected_source_name}" "${cfg_hash}" || needed=$?
  fi
  if [[ "${needed}" -eq 2 ]]; then
    reconcile_unlock_instance
    reconcile__log ERROR "${name}" "The Airbyte read after the check of instance ${source_id_label} failed. Nothing changed."
    return 1
  fi
  if [[ "${check}" != passed && "${needed}" -eq 0 ]]; then
    printf '%s' "${check#failed$'\t'}" \
      | _reconcile_end_instance "${name}" "${source_id_label}" "${secret_revision}" check_failed "${opt_source_id}"
    reconcile_unlock_instance
    reconcile__log WARN "${name}" "The connection check of instance ${source_id_label} failed."
    _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
    return 0
  fi
  if ! argo_lift_unapplied_settings "${name}" "${tenant_id}" "${source_id_label}" >/dev/null; then
    reconcile_unlock_instance
    reconcile__log ERROR "${name}" "The removal of the settings_unapplied mark of instance ${source_id_label} failed. Nothing changed."
    return 1
  fi

  local outcome=configured
  _reconcile_provision_instance "${name}" "${version}" "${type}" "${cdk_image}" "${dbt_select}" "${ns_format}" \
    "${source_id_label}" "${secret_name}" "${cfg_hash}" "${def_id}" "${def_action}" "${def_bump_kind}" \
    "${data_changed}" "${opt_no_sync_trigger}" "${expected_source_name}" "${source_cfg_json}" || rc=$?
  if [[ "${rc}" -eq 3 ]]; then
    reconcile_unlock_instance
    return 0
  fi
  [[ "${rc}" -eq 0 ]] || outcome=provisioning_failed
  _reconcile_end_instance "${name}" "${source_id_label}" "${secret_revision}" "${outcome}" "${opt_source_id}" "${managed_by}" </dev/null
  reconcile_unlock_instance
  return "${rc}"
}

# ---------------------------------------------------------------------------
# _reconcile_provision_instance <name> <version> <type> <cdk_image> \
#     <dbt_select> <namespace> <source_id> <secret_name> <cfg_hash> \
#     <definition_id> <definition_action> <bump_kind> <data_changed> \
#     <opt_no_sync_trigger> <source_name> <source_cfg_json>
# The writes for one instance: source, connection, catalog, sync CronWorkflow
# and the first sync. Returns non-zero when one of them failed.
# ---------------------------------------------------------------------------
_reconcile_provision_instance() {
  local name="$1" version="$2" type="$3" cdk_image="$4" dbt_select="$5" ns_format="$6"
  local source_id_label="$7" secret_name="$8" cfg_hash="$9" def_id="${10}" def_action="${11}"
  local def_bump_kind="${12}" data_changed="${13}" opt_no_sync_trigger="${14}"
  local expected_source_name="${15}" source_cfg_json="${16}"
  local rc=0

  local src_result src_id src_action src_rc=0
  src_result="$(reconcile_sources "${name}" "${source_cfg_json}" "${cfg_hash}" \
                "${def_id}" "${expected_source_name}" "${ns_format}")" || src_rc=$?
  if [[ "${src_rc}" -eq 3 ]]; then
    return 3
  elif [[ "${src_rc}" -ne 0 ]]; then
    log_line ERROR "${name}: failed to reconcile source"
    return 1
  fi
  # `awk -F'\t'` (not `cut -f2`) for the same reason as the def_* parsing
  # above — a single-field fallback line (e.g. `fail\n` from a missing
  # TSV row) would otherwise propagate as both src_action AND src_id and
  # bypass the emptiness guard below.
  src_action="$(printf '%s' "${src_result}" | tail -1 | awk -F'\t' '{print $1}')"
  src_id="$(printf '%s' "${src_result}" | tail -1 | awk -F'\t' '{print $2}')"
  if [[ -z "${src_id}" ]]; then
    reconcile__log WARN "${name}" "source not yet created (will be on real run) — skipping connection setup"
    return 0
  fi
  # Source create/update/recreate is data-affecting per ADR-0008.
  [[ "${src_action}" != "noop" ]] && data_changed=1

  # Layer 3 — connection tags. Two outcomes are data-affecting and trigger
  # a sync afterwards:
  #   1. `created` — first-time bootstrap of the connection.
  #   2. `patch_tags` — cfg-hash drift detected: the K8s Secret or an
  #      injected platform field rotated. Per ADR-0008 the layer is
  #      "tag-only" in the sense that we do not recreate the connection, but
  #      a credential rotation is still a genuine reason to re-sync (the new
  #      credentials may scope to a different account / dataset).
  local conn_result conn_action conn_id conn_rc=0
  conn_result="$(reconcile_connections "${name}" "${src_id}" "${cfg_hash}" "${ns_format}" "${expected_source_name}" \
                        "${source_cfg_json}")" || conn_rc=$?
  if [[ "${conn_rc}" -eq 3 ]]; then
    return 3
  elif [[ "${conn_rc}" -ne 0 ]]; then
    log_line ERROR "${name}: failed to reconcile connection"
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 1
  fi
  conn_action="$(printf '%s' "${conn_result}" | tail -1 | awk -F'\t' '{print $1}')"
  conn_id="$(printf '%s' "${conn_result}" | tail -1 | awk -F'\t' '{print $2}')"
  case "${conn_action}" in
    created)
      data_changed=1
      ;;
    patch_tags)
      data_changed=1
      ;;
  esac

  # Per ADR-0015 the sync_catalog is refreshed whenever the definition
  # changed: the ClickHouse destination drops every column a sync's catalog
  # does not list, so a sync on a catalog older than the definition can wipe
  # columns the new definition renamed. "Changed" is read from the
  # connection's catalog tag, not from this pass's republish alone, so a
  # refresh that fails is retried every pass until it succeeds. Until then
  # the schedule is left as it is (a schedule the cutover suspended stays
  # suspended, one not yet created is not created) and no sync is triggered.
  # A connection created this pass was created from a fresh discover.
  local catalog_tag catalog_have cutover_generation catalog="current"
  catalog_have="$(printf '%s' "${conn_result}" | tail -1 | awk -F'\t' '{print $3}')"
  if ! cutover_generation="$(argo_cutover_generation)"; then
    log_line ERROR "${name}: could not read tenant cutover state; schedule and sync left unchanged"
    return 1
  fi
  catalog_tag="$(reconcile_catalog_tag "${type}" "${version}" "${cdk_image}" "${cutover_generation}")"
  if [[ -z "${conn_id}" ]]; then
    cutover_generation=""
  elif [[ "${conn_action}" == "created" && -z "${cutover_generation}" ]]; then
    catalog="refreshed"
  elif [[ -n "${conn_id}" && ( "${def_action}" == "republish" || "${catalog_have}" != "${catalog_tag}" ) ]]; then
    if reconcile_refresh_catalog "${name}" "${src_id}" "${conn_id}"; then
      catalog="refreshed"
      data_changed=1
    else
      catalog="stale"
      log_line ERROR "${name}: catalog refresh failed; schedule left as it is and no sync triggered until a later pass refreshes it"
      rc=1
    fi
  fi

  # CronWorkflow apply (idempotent — kubectl apply no-op when YAML unchanged).
  local conn_name schedule tenant schedule_details schedule_origin
  conn_name="$(reconcile_compute_connection_name "${name}" "${source_id_label}")"
  tenant="$(reconcile_compute_tenant "${name}")" || return 1
  if [[ "${catalog}" != "stale" ]] && connector_schedules_writable; then
    local deployment
    if ! deployment="$(reconcile_resolve_deployment_schedule "${name}" "${secret_name}")" \
        || ! schedule_details="$(reconcile_resolve_schedule "${name}" "${secret_name}" "${source_id_label}" "${deployment}")"; then
      log_line ERROR "${name}: failed to resolve schedule; CronWorkflow was left unchanged"
      rc=1
    else
      schedule_origin="${schedule_details%%$'\n'*}"
      schedule="${schedule_details#*$'\n'}"
      if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
        log_line INFO "${name}: would create/update Argo CronWorkflow (origin=${schedule_origin})"
      else
        local apply_rc=0 apply_error
        apply_error="$(argo_apply_cronworkflow "${name}" "${conn_name}" "${schedule}" "${tenant}" \
                                "${source_id_label}" "${dbt_select}" "${schedule_origin}" "${deployment}" "${conn_id}" "${cutover_generation}" 2>&1 >/dev/null)" \
          || apply_rc=$?
        apply_error="$(argo_error_reason "${apply_error}")"
        argo_log_schedule_release_failure "${name}" "${apply_rc}" "${apply_error}"
        if [[ "${apply_rc}" -eq 2 ]]; then
          log_line ERROR "${name}: applied Argo CronWorkflow but failed to remove legacy CronWorkflow${apply_error:+: ${apply_error}}"
          rc=1
        elif [[ "${apply_rc}" -ne 0 ]]; then
          log_line ERROR "${name}: failed to create/update Argo CronWorkflow${apply_error:+: ${apply_error}}"
          rc=1
        elif [[ "${catalog}" == "refreshed" ]]; then
          if [[ -z "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}" ]] \
              && ! argo_resume_cronworkflow "${name}" "${tenant}" "${source_id_label}" >/dev/null; then
            log_line ERROR "${name}: refreshed the catalog but failed to unsuspend its CronWorkflow"
            rc=1
          elif [[ -n "${conn_id}" ]] && ! reconcile_record_catalog "${name}" "${conn_id}" "${catalog_tag}"; then
            rc=1
          fi
        fi
      fi
    fi
  fi

  # Sync-trigger only on data-affecting changes (per ADR-0008 / KEY DECISION #2).
  # Per ADR-0015: bump_kind=major dispatches a one-shot dbt --full-refresh
  # on the auto-triggered sync only. Scoped to this connector's
  # descriptor.dbt_select — no cross-connector cascade.
  if [[ "${data_changed}" -eq 1 && "${catalog}" != "stale" && "${opt_no_sync_trigger}" -ne 1 ]]; then
    if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
      if [[ "${def_bump_kind}" == "major" ]]; then
        log_line INFO "${name}: would trigger a one-shot sync with dbt --full-refresh (bump_kind=major)"
      else
        log_line INFO "${name}: would trigger a one-shot sync (bump_kind=${def_bump_kind})"
      fi
    else
      local trigger_rc=0
      argo_submit_sync_trigger "${name}" "${conn_name}" "${tenant}" \
        "${source_id_label}" "${dbt_select}" "${def_bump_kind}" >/dev/null 2>&1 || trigger_rc=$?
      if [[ "${trigger_rc}" -eq 3 ]]; then
        log_line INFO "${name}: one-shot sync blocked by tenant cutover"
      elif [[ "${trigger_rc}" -ne 0 ]]; then
        log_line ERROR "${name}: failed to trigger sync"
        rc=1
      elif [[ "${def_bump_kind}" == "major" ]]; then
        log_line INFO "${name}: triggered a one-shot sync with dbt --full-refresh (bump_kind=major)"
      else
        log_line INFO "${name}: triggered a one-shot sync"
      fi
    fi
  fi
  return "${rc}"
}

# ---------------------------------------------------------------------------
# reconcile_check_instance <workspace_id> <definition_id> <source_cfg_json> <spec_json>
# Asks Airbyte to check the config. Prints `passed`, or `failed<TAB><reason>`.
# Returns non-zero when Airbyte gave no verdict.
# ---------------------------------------------------------------------------
RECONCILE_TICK_CHECK_BUDGET_SECS=270
reconcile_check_instance() {
  local workspace_id="$1" definition_id="$2" config="$3" spec="$4" config_file verdict rc=0
  config_file="$(mktemp -t insight-check.XXXXXX)" || return 1
  printf '%s' "${config}" > "${config_file}"
  verdict="$(ab_check_source "${workspace_id}" "${definition_id}" "${config_file}" <(printf '%s' "${spec}"))" || rc=$?
  rm -f "${config_file}"
  [[ "${rc}" -eq 0 ]] || return 1
  [[ "${verdict}" == passed || "${verdict}" == failed$'\t'* ]] || verdict=$'failed\tThe connection check failed.'
  printf '%s\n' "${verdict}"
}

# reconcile__check_needed <source_name> <cfg_hash>
# Returns 0 when the source has no connection or its cfg-hash tag differs,
# 1 when the connection holds this config, 2 when a read or the comparison failed.
reconcile__check_needed() {
  local source_name="$1" cfg_hash="$2" workspace_id sources source_id connections connection drift
  workspace_id="$(ab_workspace_id)" || return 2
  sources="$(ab_list_sources "${workspace_id}")" || return 2
  source_id="$(jq -r --arg name "${source_name}" 'first(.[] | select(.name == $name) | .sourceId) // ""' \
    <<<"${sources}")" || return 2
  [[ -n "${source_id}" ]] || return 0
  connections="$(ab_list_connections "${workspace_id}")" || return 2
  connection="$(python3 "${_RECONCILE_PY_DIR}/select_connections_by_source.py" "${source_id}" \
    <<<"${connections}")" || return 2
  [[ -n "${connection}" ]] || return 0
  drift="$(python3 "${_RECONCILE_PY_DIR}/tag_drift_check.py" \
    "$(jq -c '.tags // []' <<<"${connection%%$'\n'*}")" "${cfg_hash}")" || return 2
  case "${drift}" in
    patch_tags) return 0 ;;
    noop) return 1 ;;
    *) return 2 ;;
  esac
}

# ---------------------------------------------------------------------------
# reconcile_lock_instance <connector> <source_id>
# Takes the instance lock of INSIGHT_TENANT_ID that the schedules and the sync
# actions use (python/schedule_lock.py hold). A child process holds it until
# reconcile_unlock_instance closes its stdin. Returns 0 when the run holds it or
# no schedule database is configured, 3 when it stayed busy for 60 s, 1 on an
# error.
# ---------------------------------------------------------------------------
RECONCILE_LOCK_REPLY_SECS=90
reconcile_lock_instance() {
  _reconcile_lock --connector "$1" --source-id "$2" || return
  [[ -z "${_RECONCILE_LOCK_SESSION:-}" ]] || export RECONCILE_INSTANCE_LOCK_SESSION="${_RECONCILE_LOCK_SESSION}"
}

# reconcile_with_object_lock <object> <command> [args...]
# Runs <command> under the lock of <object>, which every tenant shares, for
# example `definition/<connector>`. Returns 3 when the lock stayed busy, 1 when
# it failed, else the status of <command>. The body runs in a subshell, so the
# lease does not replace a held instance lock.
# INVARIANT: lock order. A run takes an object lock only under no lock or under
# the instance lock, and takes no other lock while it holds an object lock.
reconcile_with_object_lock() (
  local object="$1" rc=0
  shift
  _reconcile_lock --object "${object}" || return
  "$@" || rc=$?
  reconcile_unlock_instance
  return "${rc}"
)

_reconcile_lock() {
  _RECONCILE_LOCK_SESSION=""
  [[ -n "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}" ]] || return 0
  local fifos reply_fd reply=""
  fifos="$(mktemp -d -t insight-lock.XXXXXX)" || return 1
  if ! mkfifo "${fifos}/in" "${fifos}/out"; then
    rm -rf "${fifos}"
    return 1
  fi
  python3 "${_RECONCILE_PY_DIR}/schedule_lock.py" hold "$@" <"${fifos}/in" >"${fifos}/out" &
  _RECONCILE_LOCK_PID=$!
  # INVARIANT: open "in" first, as the child does. A FIFO open waits until the
  # other end opens, so another order blocks both processes.
  exec {_RECONCILE_LOCK_FD}>"${fifos}/in" {reply_fd}<"${fifos}/out"
  rm -rf "${fifos}"

  IFS= read -r -t "${RECONCILE_LOCK_REPLY_SECS}" reply <&"${reply_fd}" || true
  exec {reply_fd}<&-
  if [[ "${reply}" == "held "* ]]; then
    _RECONCILE_LOCK_SESSION="${reply#held }"
    return 0
  fi
  if [[ -z "${reply}" ]]; then
    kill "${_RECONCILE_LOCK_PID}" 2>/dev/null || true
  fi
  reconcile_unlock_instance
  [[ "${reply}" != busy ]] || return 3
  return 1
}

reconcile_unlock_instance() {
  unset RECONCILE_INSTANCE_LOCK_SESSION
  [[ -n "${_RECONCILE_LOCK_PID:-}" ]] || return 0
  exec {_RECONCILE_LOCK_FD}>&-
  wait "${_RECONCILE_LOCK_PID}" 2>/dev/null || true
  unset _RECONCILE_LOCK_PID _RECONCILE_LOCK_FD
}

# ---------------------------------------------------------------------------
# _reconcile_lock_revision <connector> <source_id> <secret> <revision>
# Takes the instance lock and reads the Secret again. Returns 0 with the lock
# held when the Secret still has <revision>. Else the lock is free: returns 3
# when the lock was busy or the Secret changed, 1 when the lock failed.
# ---------------------------------------------------------------------------
_reconcile_lock_revision() {
  local connector="$1" source_id="$2" secret="$3" revision="$4" lock_rc=0 revision_now
  reconcile_lock_instance "${connector}" "${source_id}" || lock_rc=$?
  if [[ "${lock_rc}" -eq 3 ]]; then
    reconcile__log INFO "${connector}" "The lock of instance ${source_id} is busy. The next tick reconciles it."
    return 3
  elif [[ "${lock_rc}" -ne 0 ]]; then
    reconcile__log ERROR "${connector}" "The lock of instance ${source_id} failed. Nothing changed."
    return 1
  fi

  revision_now="$(disc_get_secret "${secret}" --ignore-not-found -o json 2>/dev/null \
    | jq -r '.metadata.resourceVersion // ""' 2>/dev/null)"
  if [[ "${revision_now}" != "${revision}" ]]; then
    reconcile_unlock_instance
    reconcile__log INFO "${connector}" "The Secret of instance ${source_id} changed during the run. The run of the later write or the next tick reconciles it."
    return 3
  fi
}

# ---------------------------------------------------------------------------
# _reconcile_refuse_instance <connector> <source_id> <secret> <revision> <opt_source_id> <reason>
# Ends a run that stops before the check, with the outcome `refused` of
# _reconcile_end_instance and <reason>. Returns 1 when the lock failed.
# ---------------------------------------------------------------------------
_reconcile_refuse_instance() {
  local connector="$1" source_id="$2" secret="$3" revision="$4" opt_source_id="$5" reason="$6" held=0
  [[ "${RECONCILE_DRY_RUN:-0}" -eq 0 ]] || return 0  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
  _reconcile_lock_revision "${connector}" "${source_id}" "${secret}" "${revision}" || held=$?
  case "${held}" in
    0) ;;
    3) return 0 ;;
    *) return 1 ;;
  esac
  printf '%s' "${reason}" | _reconcile_end_instance "${connector}" "${source_id}" "${revision}" refused "${opt_source_id}"
  reconcile_unlock_instance
}

# ---------------------------------------------------------------------------
# _reconcile_end_instance <connector> <source_id> <secret_revision> <outcome> <opt_source_id> [managed_by]
# Records the result of a run that holds the instance lock, when the instance
# owes one: in a run for one instance always, in a tick when its sync
# CronWorkflow does not carry <secret_revision> or the run failed. <outcome>
# `refused` is a run that stopped before the check, and a tick owes no result
# for it while the CronWorkflow carries <secret_revision>. It is recorded as
# check_failed. Each failure suspends the sync schedule before its result. The
# reason of a failure is on stdin. A configured instance gets the managed-by
# label of its Secret with the revision.
# ---------------------------------------------------------------------------
_reconcile_end_instance() {
  local connector="$1" source_id="$2" revision="$3" outcome="$4" opt_source_id="$5" managed_by="${6:-}"
  local tenant="${INSIGHT_TENANT_ID:-}" reason applied present=0 carried=0 owed=1
  reason="$(cat)"
  applied="$(argo_applied_revision "${connector}" "${tenant}" "${source_id}")" || present=$?
  [[ "${present}" -ne 0 || "${applied}" != "${revision}" ]] || carried=1
  [[ "${outcome}" != configured || "${present}" -ne 1 ]] || outcome=provisioning_failed
  if [[ -z "${opt_source_id}" && "${carried}" -eq 1 ]]; then
    case "${outcome}" in
      refused) return 0 ;;
      configured) owed=0 ;;
    esac
  fi
  [[ "${outcome}" != refused ]] || outcome=check_failed

  if [[ "${outcome}" != configured && "${present}" -eq 2 ]]; then
    reconcile__log ERROR "${connector}" "The read of the sync CronWorkflow of instance ${source_id} failed. The next tick records the result."
    return 0
  fi
  if [[ "${outcome}" != configured ]] \
      && ! argo_suspend_unapplied_settings "${connector}" "${tenant}" "${source_id}" >/dev/null; then
    reconcile__log ERROR "${connector}" "The suspension of the sync CronWorkflow of instance ${source_id} failed. The next tick records the result."
    return 0
  fi
  if [[ "${outcome}" != configured && "${carried}" -eq 1 ]] \
      && ! argo_label_revision "${connector}" "${tenant}" "${source_id}" >/dev/null; then
    reconcile__log ERROR "${connector}" "The removal of the secret-revision label of instance ${source_id} failed. The next tick records the result."
    return 0
  fi

  if [[ "${owed}" -eq 1 ]] && ! printf '%s' "${reason}" | sweep_record_result "${connector}" "${source_id}" "${revision}" "${outcome}"; then
    reconcile__log WARN "${connector}" "The result of instance ${source_id} is not in the ledger. The next tick records it."
    return 0
  fi
  if [[ "${outcome}" == configured ]] && [[ "${carried}" -eq 0 || -n "${managed_by}" ]]; then
    argo_label_revision "${connector}" "${tenant}" "${source_id}" "${revision}" "${managed_by}" >/dev/null \
      || reconcile__log ERROR "${connector}" "The secret-revision label of instance ${source_id} was not written."
  fi
}

# ---------------------------------------------------------------------------
# reconcile_prune_removed_instances <plan_tsv> [opt_connector] [opt_source_id]
# One connector configured twice loses one Secret: that instance's source and
# schedule go, and its sibling keeps running. Neither of the existing removal
# paths covers it — the cascade fires only when a connector has NO Secret, and
# the orphan GC only when the connector itself is unknown.
# ---------------------------------------------------------------------------
reconcile_prune_removed_instances() {
  local plan_tsv="$1" opt_connector="${2:-}" opt_source_id="${3:-}"

  if [[ "${RECONCILE_NO_GC:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    reconcile__log INFO "prune" "skipped (--no-gc set)"
    return 0
  fi
  # INVARIANT: never against a plan narrowed to one instance. This pass asks
  # which of a connector's sources the plan no longer holds, and a plan holding
  # one instance answers that every sibling has been removed.
  if [[ -n "${opt_source_id}" ]]; then
    reconcile__log INFO "prune" "skipped (--source-id narrows the plan to one instance)"
    return 0
  fi

  local tenant="${INSIGHT_TENANT_ID:-}"
  local workspace_id sources_json plan_file definitions_file
  workspace_id="$(ab_workspace_id)" || return 0
  sources_json="$(ab_list_sources "${workspace_id}")" || return 0
  plan_file="$(mktemp -t insight-plan.XXXXXX)" || return 0
  printf '%s\n' "${plan_tsv}" > "${plan_file}"
  # Whose a source is — same rule, and the same refusal, as the cascade's.
  if ! definitions_file="$(_reconcile_definitions_file "${workspace_id}")"; then
    rm -f "${plan_file}"
    reconcile__log WARN "prune" \
      "skipped: cannot read the Airbyte definition listing, so which instance a source belongs to cannot be established"
    return 0
  fi

  local removed
  if ! removed="$(printf '%s' "${sources_json}" \
        | python3 "${_RECONCILE_PY_DIR}/find_removed_instances.py" \
            "${plan_file}" "${tenant}" "${definitions_file}" "${opt_connector}")"; then
    rm -f "${plan_file}" "${definitions_file}"
    reconcile__log ERROR "prune" "instance selection refused the Airbyte listing. The prune deleted nothing."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 1
  fi
  rm -f "${plan_file}" "${definitions_file}"   # explicit cleanup; sourced libs MUST NOT install RETURN traps

  local airbyte_source_id connector instance
  # Re-delimited on US for the same reason the cascade does it: an empty column
  # read under TAB coalesces, and the columns after it shift into its place.
  while IFS=$'\037' read -r airbyte_source_id connector instance; do
    [[ -n "${airbyte_source_id}" && -n "${instance}" ]] || continue
    [[ "${_RECONCILE_HELD:-}" != *"|${connector}|"* ]] || continue
    if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
      reconcile__log CHANGE "${connector}" \
        "would remove instance ${instance}: no Secret names it and its siblings are still configured"
      continue
    fi
    _reconcile_lock_if_removed "${connector}" "${instance}" || continue
    ab_delete_source "${airbyte_source_id}" >/dev/null 2>&1 || true
    argo_delete_instance_cronworkflow "${connector}" "${tenant}" "${instance}" >/dev/null 2>&1 || true
    reconcile_unlock_instance
    reconcile__log CHANGE "${connector}" \
      "removed instance ${instance}: no Secret names it and its siblings are still configured"
    _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
  done < <(printf '%s\n' "${removed}" | tr '\t' '\037')
}

# ---------------------------------------------------------------------------
# reconcile_remove_instance <plan_tsv> <connector> <source_id>
# The run for one instance after the API deleted its Secret (spec 7.2). When no
# Secret of the tenant names the instance, deletes its sources, with their
# connections, and its sync CronWorkflow. The instance <source_id> of each
# connector that runs on the Secret of <connector> goes with it (spec 4).
# Nothing else.
# ---------------------------------------------------------------------------
reconcile_remove_instance() {
  local plan_tsv="$1" connector="$2" source_id="$3"
  local borrowers pair
  if ! borrowers="$(disc_secret_borrowers)"; then
    reconcile__log ERROR "${connector}/${source_id}" "The read of the connectors that use the Secret of ${connector} failed. The instance stays."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 0
  fi

  _reconcile_remove_one_instance "${plan_tsv}" "${connector}" "${source_id}" || return 1
  while IFS= read -r pair; do
    [[ -n "${pair}" && "${pair#*=}" == "${connector}" ]] || continue
    _reconcile_remove_one_instance "${plan_tsv}" "${pair%%=*}" "${source_id}" || return 1
  done <<<"${borrowers}"
}

_reconcile_remove_one_instance() {
  local plan_tsv="$1" connector="$2" source_id="$3"
  local subject="${connector}/${source_id}"

  # INVARIANT: `($8 "")` compares as text. awk compares two numeric strings as
  # numbers, and then source id 07 names the instance 7.
  if printf '%s\n' "${plan_tsv}" | awk -F'\t' -v connector="${connector}" -v source_id="${source_id}" \
      '$1 == connector && ($8 "") == source_id && $9 != "" { found = 1 } END { exit !found }'; then
    return 0
  fi
  if [[ "${RECONCILE_NO_GC:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    reconcile__log INFO "${subject}" "kept: no Secret names it, and --no-gc is set"
    return 0
  fi
  if [[ "${_RECONCILE_HELD:-}" == *"|${connector}|"* ]]; then
    reconcile__log WARN "${subject}" "kept: no Secret names it, but a Secret of ${connector} has no valid tenant label"
    _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
    return 0
  fi
  if [[ "${RECONCILE_DRY_RUN:-0}" -eq 1 ]]; then  # RULE-DEFAULTS-OK: feature flag — OFF when caller doesn't opt in
    reconcile__log CHANGE "${subject}" "would remove the instance: no Secret names it"
    return 0
  fi

  _reconcile_lock_if_removed "${connector}" "${source_id}" || return 0
  local rc=0
  _reconcile_delete_instance "${connector}" "${source_id}" || rc=$?
  reconcile_unlock_instance
  return "${rc}"
}

_reconcile_delete_instance() {
  local connector="$1" source_id="$2"
  local subject="${connector}/${source_id}"
  local tenant selected
  tenant="$(reconcile_compute_tenant "${connector}")" || return 1
  if ! selected="$(_reconcile_connector_sources "${connector}" "${tenant}")"; then
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 0
  fi

  # INVARIANT: the schedule goes first, so no sync starts on a source that is
  # about to go. A source that stays is deleted by the next run for the instance.
  local cron_out
  if ! cron_out="$(argo_delete_instance_cronworkflow "${connector}" "${tenant}" "${source_id}" 2>&1)"; then
    reconcile__log ERROR "${subject}" "Delete of the sync CronWorkflow failed: ${cron_out//$'\n'/ }. The instance stays."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 0
  fi

  local airbyte_source_id instance removed=0 kept=()
  while IFS=$'\037' read -r airbyte_source_id instance; do
    [[ -n "${airbyte_source_id}" && "${instance}" == "${source_id}" ]] || continue
    if ab_delete_source "${airbyte_source_id}" >/dev/null 2>&1; then
      removed=$((removed + 1))
    else
      kept+=("${airbyte_source_id}")
    fi
  done < <(printf '%s\n' "${selected}" | tr '\t' '\037')

  if (( ${#kept[@]} > 0 )); then
    reconcile__log ERROR "${subject}" "The sync CronWorkflow is deleted, and source ${kept[*]} stays because its delete failed. The next run for this instance deletes it."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
  elif (( removed > 0 )) || [[ -n "${cron_out}" ]]; then
    reconcile__log CHANGE "${subject}" "removed the instance: ${removed} source(s) and its sync CronWorkflow. No Secret names it."
    _RECONCILE_CHANGED=$((_RECONCILE_CHANGED + 1))
  else
    reconcile__log INFO "${subject}" "no Secret, source or sync CronWorkflow names the instance"
  fi
}

# _reconcile_lock_if_removed <connector> <source_id>
# Takes the instance lock and reads the Secrets again. Returns 0 with the lock
# held when no Secret names the instance of INSIGHT_TENANT_ID. Else returns 1
# with the lock free, and the instance stays.
_reconcile_lock_if_removed() {
  local connector="$1" source_id="$2" plan lock_rc=0
  reconcile_lock_instance "${connector}" "${source_id}" || lock_rc=$?
  if [[ "${lock_rc}" -ne 0 ]]; then
    reconcile__log WARN "${connector}/${source_id}" "kept: the lock of the instance is busy or failed. The next tick removes it."
    [[ "${lock_rc}" -eq 3 ]] || _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 1
  fi
  if ! plan="$(disc_load_instances)"; then
    reconcile_unlock_instance
    reconcile__log ERROR "${connector}/${source_id}" "kept: the read of the connector Secrets under the lock failed."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 1
  fi
  if printf '%s\n' "${plan}" | awk -F'\t' -v connector="${connector}" -v source_id="${source_id}" \
      -v tenant="${INSIGHT_TENANT_ID:-}" \
      '$1 == connector && ($8 "") == source_id && $9 != "" && $11 == tenant { found = 1 } END { exit !found }'; then
    reconcile_unlock_instance
    reconcile__log INFO "${connector}/${source_id}" "kept: a Secret names the instance now."
    return 1
  fi
}

reconcile_sweep_orphan_schedules() {
  local opt_connector="${1:-}" opt_source_id="${2:-}"
  if [[ "${RECONCILE_NO_GC:-0}" -eq 1 || "${RECONCILE_DRY_RUN:-0}" -eq 1 || -n "${opt_source_id}" ]]; then
    return 0
  fi
  local secrets_file errors_file failures reason
  secrets_file="$(mktemp -t insight-schedule-secrets.XXXXXX)" || { _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1)); return 0; }
  errors_file="$(mktemp -t insight-schedule-errors.XXXXXX)" || { rm -f "${secrets_file}"; _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1)); return 0; }
  if ! disc_load_secrets > "${secrets_file}"; then
    rm -f "${secrets_file}" "${errors_file}"
    log_line ERROR "schedule orphan sweep skipped: cannot read connector Secrets"
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 0
  fi
  # SAFETY: a tenant pass runs only when the listing of the tick held a Secret,
  # so an empty listing here is a failed read, not the removal of every instance.
  if ! awk -F'\t' '$3 != "" { found = 1 } END { exit !found }' "${secrets_file}"; then
    rm -f "${secrets_file}" "${errors_file}"
    log_line ERROR "The connector Secret listing is empty, but it held a Secret at the start of this tick. This pass deletes no schedule."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 0
  fi
  if ! failures="$(python3 "${_RECONCILE_PY_DIR}/sweep_connector_schedules.py" "${secrets_file}" --connector "${opt_connector}" 2>"${errors_file}")" \
      || [[ ! "${failures}" =~ ^[0-9]+$ ]]; then
    failures=1
  fi
  while IFS= read -r reason; do
    [[ -n "${reason}" ]] || continue
    if [[ "${reason}" == *"schedule lock release failed:"* ]]; then
      log_line WARN "${reason}"
    else
      log_line ERROR "${reason}"
    fi
  done < "${errors_file}"
  rm -f "${secrets_file}" "${errors_file}"
  _RECONCILE_FAILED=$((_RECONCILE_FAILED + failures))
}

# ---------------------------------------------------------------------------
# _reconcile_mark_colliding_connectors <plan_tsv>
# Connectors whose instances do not render distinct CronWorkflow names, refused
# before any of them is applied.
#
# INVARIANT: checked across a connector's whole instance set, and independently
# of any narrowing. A row cannot see its siblings, so per-row applies would each
# succeed and the later one would replace the earlier one's schedule under the
# same object — the connector reading as scheduled while one instance silently
# stopped syncing.
#
# Membership is carried as `|name|` in a string rather than an array so the read
# loop below stays free of one more thing to keep in step.
# ---------------------------------------------------------------------------
_reconcile_mark_colliding_connectors() {
  local plan_tsv="$1"
  _RECONCILE_REFUSED=""
  local -A ids_of=()
  local name source_id tenant
  # awk splits on TAB without coalescing, which `read` cannot: the plan carries
  # empty columns by design and every later one would shift.
  while IFS=$'\t' read -r name source_id; do
    [[ -n "${name}" && -n "${source_id}" ]] || continue
    ids_of["${name}"]+="${source_id}"$'\n'
  done < <(printf '%s\n' "${plan_tsv}" | awk -F'\t' '$9 != "" { print $1 "\t" $8 }')

  local -a ids
  local why
  for name in "${!ids_of[@]}"; do
    mapfile -t ids <<<"${ids_of[${name}]%$'\n'}"
    # One instance cannot collide with itself, and an unusable name on its own
    # is reported by the apply that tries it rather than twice.
    (( ${#ids[@]} > 1 )) || continue
    tenant="$(reconcile_compute_tenant "${name}")" || return 1
    # The guard's own words: it refuses a collapsed pair and an over-cap name
    # for different reasons, and naming one of them here would mislabel the
    # other.
    why="$(argo_assert_distinct_cron_names "${name}" "${tenant}" "${ids[@]}" 2>&1)" && continue
    _RECONCILE_REFUSED+="|${name}|"
    log_line ERROR "${name}: refusing to apply any of its instances — ${why//$'\n'/ }"
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
  done
}

reconcile_run() {
  local opt_dry_run="${1:-0}"
  local opt_no_sync_trigger="${2:-0}"
  local opt_no_gc="${3:-0}"
  local opt_connector="${4:-}"
  local opt_source_id="${5:-}"
  local opt_tenant="${6:-}"

  [[ "${opt_dry_run}" -eq 1 ]] && export RECONCILE_DRY_RUN=1
  [[ "${opt_no_gc}" -eq 1 ]]   && export RECONCILE_NO_GC=1

  _RECONCILE_CHANGED=0
  _RECONCILE_NOOP=0
  _RECONCILE_FAILED=0
  _RECONCILE_SKIPPED=0
  _RECONCILE_CHECK_SECS=0

  log_init
  if [[ "${RECONCILE_DRY_RUN:-0}" -eq 0 ]]; then
    if ! ab_destination_credentials_init; then
      log_line ERROR "The ClickHouse sync credentials or destination state read failed."
      log_run_summary "${_RECONCILE_CHANGED}" 1
      log_close
      return 2
    fi
  fi

  # INVARIANT: the desired state is read once, and a read that failed stops the
  # tick. Every destructive path below is driven by "this instance is not in the
  # plan", so a plan that is short because the API blinked would delete live
  # sources.
  local plan_tsv
  if ! _reconcile_secrets_namespace_readable; then
    log_run_summary "${_RECONCILE_CHANGED}" 1
    log_close
    ab_destination_credentials_close
    return 2
  fi
  if ! plan_tsv="$(disc_load_instances)"; then
    log_line ERROR "cannot read the connector Secrets; reconciling nothing this tick"
    log_run_summary "${_RECONCILE_CHANGED}" 1
    log_close
    ab_destination_credentials_close
    return 2
  fi
  if [[ -z "${opt_tenant}${opt_connector}${opt_source_id}" ]] \
      && ! printf '%s\n' "${plan_tsv}" | awk -F'\t' '$9 != "" { found = 1 } END { exit !found }' \
      && ! _reconcile_no_owned_sources "${plan_tsv}" "$(ab_workspace_id)"; then
    log_run_summary "${_RECONCILE_CHANGED}" 1
    log_close
    ab_destination_credentials_close
    return 2
  fi

  # INVARIANT: a Secret without a valid tenant label or source id can be of any tenant. No
  # tenant removes an instance of its connector in this tick. Else the tenant
  # of the Secret removes the instance that the Secret configures.
  _RECONCILE_HELD=""
  local held_connector held_secret
  while IFS=$'\t' read -r held_connector held_secret; do
    [[ -n "${held_connector}" ]] || continue
    _RECONCILE_HELD+="|${held_connector}|"
    INSIGHT_TENANT_ID="" log_line WARN "Secret ${held_secret} has no valid tenant label or source-id annotation. No tenant removes an instance of ${held_connector} in this tick."
  done < <(printf '%s\n' "${plan_tsv}" | awk -F'\t' '$1 != "" && $11 == "" { print $1 "\t" $9 }')

  if [[ -z "${opt_tenant}" && -n "${opt_source_id}" ]]; then
    opt_tenant="${INSIGHT_TENANT_ID:-}"
  fi
  local -a tenants
  mapfile -t tenants < <(printf '%s\n' "${plan_tsv}" | awk -F'\t' '$11 != "" { print $11 }' | sort -u)

  # INVARIANT: a tenant with two Secrets that claim one instance gets no pass in
  # this tick, so it removes nothing. Its other tenants do not wait for it.
  local held_tenants=" " claim_tenant claim_connector claim_source_id claim_secrets
  while IFS=$'\t' read -r claim_tenant claim_connector claim_source_id claim_secrets; do
    [[ -n "${claim_tenant}" ]] || continue
    held_tenants+="${claim_tenant} "
    [[ -z "${opt_tenant}" || "${claim_tenant}" == "${opt_tenant}" ]] || continue
    INSIGHT_TENANT_ID="${claim_tenant}" log_line ERROR "Secrets ${claim_secrets//,/, } claim instance ${claim_connector}/${claim_source_id} of tenant ${claim_tenant}. Reconcile changes nothing for this tenant in this tick."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
  done < <(printf '%s\n' "${plan_tsv}" | awk -F'\t' '$9 != "" && $10 == "" && $11 != "" { print $11 "\t" $1 "\t" $8 "\t" $9 }')
  if [[ -n "${opt_tenant}" && " ${tenants[*]} " != *" ${opt_tenant} "* ]]; then
    if [[ -n "${opt_source_id}" ]]; then
      tenants+=("${opt_tenant}")
    else
      INSIGHT_TENANT_ID="${opt_tenant}" log_line ERROR "tenant ${opt_tenant}: no connector Secret names this tenant; reconciled nothing"
      _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    fi
  fi
  if [[ -z "${opt_tenant}${opt_connector}${opt_source_id}" ]]; then
    reconcile_migrate_definitions "${plan_tsv}" "${held_tenants}"
  fi

  local walk_tsv
  walk_tsv="$(printf '%s\n' "${plan_tsv}" | python3 "${_RECONCILE_PY_DIR}/walk_order.py" "$(date +%s)")" \
    || walk_tsv="${plan_tsv}"
  local -a walk_tenants
  mapfile -t walk_tenants < <({ printf '%s\n' "${walk_tsv}" | cut -f11; printf '%s\n' "${tenants[@]}"; } \
    | awk 'NF && !seen[$0]++')
  local tenant
  for tenant in "${walk_tenants[@]}"; do
    [[ -z "${opt_tenant}" || "${tenant}" == "${opt_tenant}" ]] || continue
    [[ "${held_tenants}" != *" ${tenant} "* ]] || continue
    _reconcile_isolated_tenant "${tenant}" \
      "$(printf '%s\n' "${walk_tsv}" | awk -F'\t' -v tenant="${tenant}" '$11 == tenant' | cut -f1-10)" \
      "${opt_dry_run}" "${opt_no_sync_trigger}" "${opt_connector}" "${opt_source_id}"
  done

  if [[ -z "${opt_tenant}${opt_connector}${opt_source_id}" ]]; then
    _reconcile_remove_api_instances_without_secrets "${plan_tsv}" "${opt_dry_run}" "${opt_no_sync_trigger}" "${tenants[@]}"
  fi
  argo_warn_foreign_tenant_cronworkflows "${tenants[@]}"

  # Layer 5 — record what the mover says about every sync. Deliberately last
  # and deliberately unable to fail the tick: `sweep_run` always returns 0, so
  # a broken recorder costs the page its freshness and costs reconciliation
  # nothing.
  sweep_run

  log_run_summary "${_RECONCILE_CHANGED}" "${_RECONCILE_FAILED}"
  log_close
  ab_destination_credentials_close
  return $(( _RECONCILE_FAILED > 0 ? 2 : 0 ))
}

# SAFETY: a list of the Secrets of a namespace that does not exist answers with
# no Secret, so a run stops before it lists them in such a namespace. A missing
# namespace can answer 403, because its Role went with it.
_reconcile_secrets_namespace_readable() {
  local namespace="${CONNECTOR_SECRETS_NAMESPACE:-}"
  [[ -n "${namespace}" && "${namespace}" != "${INSIGHT_NAMESPACE}" ]] || return 0
  kubectl get namespace "${namespace}" -o name >/dev/null 2>&1 && return 0
  _log_json ERROR "" "The connector Secrets namespace is missing or not readable. This run changes nothing." \
    "$(jq -cn --arg namespace "${namespace}" '{namespace: $namespace}')"
  return 1
}

# _reconcile_no_owned_sources <plan_tsv> <workspace_id>
# SAFETY: a plan with no Secret while Airbyte can hold a source of its
# connectors is a misconfiguration, not the removal of every instance.
_reconcile_no_owned_sources() {
  local plan_tsv="$1" workspace_id="$2" namespace="${CONNECTOR_SECRETS_NAMESPACE:-${INSIGHT_NAMESPACE}}"
  local sources_json plan_file definitions_file owned="" fields

  if [[ -n "${workspace_id}" ]] && sources_json="$(ab_list_sources "${workspace_id}")" \
      && plan_file="$(mktemp -t insight-plan.XXXXXX)"; then
    printf '%s\n' "${plan_tsv}" > "${plan_file}"
    if [[ "${sources_json}" == "[]" ]]; then
      owned="[]"
    elif definitions_file="$(_reconcile_definitions_file "${workspace_id}")"; then
      owned="$(printf '%s' "${sources_json}" \
        | python3 "${_RECONCILE_PY_DIR}/owned_sources.py" "${plan_file}" "${definitions_file}")" || owned=""
      rm -f "${definitions_file}"
    fi
    rm -f "${plan_file}"
  fi
  [[ "${owned}" != "[]" ]] || return 0

  fields="$(jq -cn --arg namespace "${namespace}" --arg sources "${owned}" \
    '{namespace: $namespace, owned_sources: ($sources | fromjson? // null)}')"
  _log_json ERROR "" "The listing of the connector Secrets holds no Secret, but Airbyte can hold sources of its connectors. This tick removes nothing." "${fields}"
  return 1
}

# _reconcile_remove_api_instances_without_secrets <plan_tsv> <opt_dry_run> <opt_no_sync_trigger> <tenant>...
# Removes each instance that the connectors API made and whose tenant is not in
# <tenant>..., as the run for that instance after the delete of its Secret.
# Other objects of such a tenant stay.
_reconcile_remove_api_instances_without_secrets() {
  local plan_tsv="$1" opt_dry_run="$2" opt_no_sync_trigger="$3"
  shift 3
  local secret_tenants=" $* " listed tenant connector source_id without_instances
  if ! listed="$(argo_list_api_instances 2>/dev/null)"; then
    log_line WARN "The listing of the CronWorkflows of the connectors API failed. This run removes no instance of a tenant without a Secret."
    return 0
  fi
  without_instances="$(printf '%s\n' "${plan_tsv}" \
    | awk -F'\t' -v OFS='\t' '$1 != "" && !seen[$1]++ { print $1, $2, $3, $4, $5, $6, $7, "", "", "" }')"

  while IFS=$'\t' read -r tenant connector source_id; do
    [[ -n "${connector}" && -n "${source_id}" && "${secret_tenants}" != *" ${tenant} "* ]] || continue
    [[ "${tenant}" =~ ^[[:xdigit:]]{8}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{12}$ ]] || continue
    _reconcile_isolated_tenant "${tenant}" "${without_instances}" \
      "${opt_dry_run}" "${opt_no_sync_trigger}" "${connector}" "${source_id}"
  done <<<"${listed}"
}

# ---------------------------------------------------------------------------
# _reconcile_isolated_tenant <tenant> <plan_tsv> <opt_dry_run> \
#                            <opt_no_sync_trigger> <opt_connector> <opt_source_id>
# Runs _reconcile_tenant in a subshell with INSIGHT_TENANT_ID set to <tenant>
# and RECONCILE_INSTALL_TENANT_ID set to the install tenant, and adds its counts
# to this tick.
#
# INVARIANT: an abort in one tenant stops only that tenant, and no global of one
# tenant reaches the next. The subshell keeps the errexit of the caller: a
# subshell in an `if` or `||` context ignores `set -e`.
# ---------------------------------------------------------------------------
_reconcile_isolated_tenant() {
  local tenant="$1"
  shift
  local counts errexit="" rc=0
  if ! counts="$(mktemp -t insight-tenant-counts.XXXXXX)"; then
    log_line ERROR "tenant ${tenant}: cannot create a temporary file; reconciled nothing"
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 0
  fi
  [[ "$-" != *e* ]] || errexit=1

  set +e
  (
    [[ -z "${errexit}" ]] || set -e
    trap 'printf "%s %s %s %s %s\n" "${_RECONCILE_CHANGED}" "${_RECONCILE_NOOP}" "${_RECONCILE_FAILED}" "${_RECONCILE_SKIPPED}" "${_RECONCILE_CHECK_SECS}" > "${counts}"' EXIT
    export RECONCILE_INSTALL_TENANT_ID="${INSIGHT_TENANT_ID:-}" INSIGHT_TENANT_ID="${tenant}"
    _reconcile_tenant "$@"
  )
  rc=$?
  [[ -z "${errexit}" ]] || set -e

  local changed noop failed skipped check_secs
  if read -r changed noop failed skipped check_secs < "${counts}"; then
    _RECONCILE_CHANGED="${changed}"
    _RECONCILE_NOOP="${noop}"
    _RECONCILE_FAILED="${failed}"
    _RECONCILE_SKIPPED="${skipped}"
    _RECONCILE_CHECK_SECS="${check_secs}"
  fi
  rm -f "${counts}"
  if (( rc != 0 )); then
    log_line ERROR "tenant ${tenant}: reconcile stopped with exit code ${rc}. The other tenants continue."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
  fi
}

# _reconcile_retry_unapplied_last <plan_tsv>
# Puts the instances with the settings_unapplied mark last, in an order that
# changes each tick, so that they cannot use up the check budget of a new one.
_reconcile_retry_unapplied_last() {
  local plan_tsv="$1" unapplied ordered
  if ! unapplied="$(argo_unapplied_instances)"; then
    log_line WARN "The read of the settings_unapplied marks failed. This tenant pass checks in the order of the walk."
    printf '%s' "${plan_tsv}"
    return 0
  fi
  if ! ordered="$(printf '%s\n' "${plan_tsv}" \
        | python3 "${_RECONCILE_PY_DIR}/walk_order.py" "$(date +%s)" --retry-last <(printf '%s\n' "${unapplied}"))"; then
    log_line WARN "The order of the retries failed. This tenant pass checks in the order of the walk."
    printf '%s' "${plan_tsv}"
    return 0
  fi
  printf '%s' "${ordered}"
}

# ---------------------------------------------------------------------------
# _reconcile_tenant <plan_tsv> <opt_dry_run> <opt_no_sync_trigger> \
#                   <opt_connector> <opt_source_id>
# One tenant: INSIGHT_TENANT_ID. <plan_tsv> holds only the rows of this tenant,
# without the tenant column.
# ---------------------------------------------------------------------------
_reconcile_tenant() {
  local plan_tsv="$1" opt_dry_run="$2" opt_no_sync_trigger="$3"
  local opt_connector="$4" opt_source_id="$5" workspace_id

  if ! workspace_id="$(ab_workspace_id)"; then
    log_line ERROR "The read of the Airbyte workspace failed. This tenant pass changes nothing."
    _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    return 0
  fi
  connector_schedules_read
  connector_schedules_writable || _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
  [[ -n "${opt_source_id}" ]] || plan_tsv="$(_reconcile_retry_unapplied_last "${plan_tsv}")"

  _reconcile_mark_colliding_connectors "${plan_tsv}"

  # NOTE: `IFS=$'\t' read` is WRONG for this TSV. TAB is IFS-whitespace, so bash
  # COALESCES runs of tabs into a single delimiter and trims leading/trailing ones
  # — i.e. empty fields silently disappear and every later column shifts left.
  # The plan has empty fields by design (cdk_image is empty for every nocode
  # connector; the three instance columns are empty for a connector no Secret
  # names), so TAB parsing would shift the dbt selector and namespace left.
  # Re-delimit on US (\037, non-whitespace → no
  # coalescing) so empty fields are preserved. Process substitution (not a pipe)
  # keeps the loop in the current shell so _RECONCILE_* counters persist.
  local name connector_dir version type cdk_image dbt_select ns_format
  local source_id secret_name
  while IFS=$'\037' read -r name connector_dir version type cdk_image dbt_select \
        ns_format source_id secret_name _; do
    [[ -n "${name}" ]] || continue
    if [[ "${_RECONCILE_REFUSED}" == *"|${name}|"* ]]; then
      _RECONCILE_SKIPPED=$((_RECONCILE_SKIPPED + 1))
      continue
    fi
    if ! _reconcile_one_connector "${name}" "${connector_dir}" "${version}" "${type}" "${cdk_image}" "${dbt_select}" \
         "${ns_format}" "${source_id}" "${secret_name}" \
         "${opt_dry_run}" "${opt_no_sync_trigger}" "${opt_connector}" "${opt_source_id}" "${workspace_id}"; then
      log_line ERROR "${name}: reconcile failed (continuing with next)"
      _RECONCILE_FAILED=$((_RECONCILE_FAILED + 1))
    fi
  done < <(printf '%s\n' "${plan_tsv}" | tr '\t' '\037')
  # shellcheck disable=SC2034
  : "${connector_dir:=}"  # silence unused-variable warning when no descriptors

  # Layer 4a — instances whose Secret is gone while their siblings' remain.
  if [[ -n "${opt_source_id}" ]]; then
    reconcile_remove_instance "${plan_tsv}" "${opt_connector}" "${opt_source_id}"
    return 0
  fi
  reconcile_prune_removed_instances "${plan_tsv}" "${opt_connector}" "${opt_source_id}"
  reconcile_sweep_orphan_schedules "${opt_connector}" "${opt_source_id}"

  # Layer 4b — GC (skipped when --no-gc).
  reconcile_gc_orphans
}
