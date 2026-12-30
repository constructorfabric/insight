#!/usr/bin/env bash
# Depends on: lib/env.sh (env_load), lib/airbyte.sh (ab_workspace_id,
# ab_list_connections), python/render_cronworkflow.py,
# python/render_sync_trigger.py, python/filter_connection_by_name.py.

# NOTE: this file is sourced; no top-level `set -euo pipefail` (leaks into
# interactive shells and breaks PROMPT_COMMAND on unset vars).

ARGO_SCRIPT_DIR="$( cd "$(dirname "${BASH_SOURCE[0]}")" && pwd )"
ARGO_PY_DIR="$( cd "${ARGO_SCRIPT_DIR}/../python" && pwd )"
ARGO_TPL_DIR="$( cd "${ARGO_SCRIPT_DIR}/../templates" && pwd )"

# WORKAROUND: Argo rejects a CronWorkflow whose name exceeds 52 characters — it
# appends `-<10-digit unix timestamp>` per scheduled Workflow, which must fit a
# 63-character DNS label. The controller rejects it only after a successful
# apply, so the object exists, carries a SpecError condition and never
# schedules. A tenant UUID has 36 characters, so the name holds a hash of the
# instance.
ARGO_CRON_NAME_MAX_CHARS=52
ARGO_INSTANCE_KEY_CHARS=20
ARGO_LEGACY_TENANT_CHARS=8
ARGO_REVISION_LABEL="insight.cyberfabric.com/secret-revision"
ARGO_MANAGED_BY_LABEL="insight.cyberfabric.com/managed-by"
ARGO_MANAGED_BY_API="connectors-api"

# INVARIANT: the connectors service computes the same key
# (`connector_schedules/instance.rs`). Both copies read the vectors in
# `testdata/object-names.json`.
argo_instance_key() {
  local connector="$1" tenant="$2" source_id="$3"
  python3 -c 'import hashlib, sys
print(hashlib.sha256(sys.argv[1].encode()).hexdigest()[:int(sys.argv[2])])' \
    "${tenant}/${connector}/${source_id}" "${ARGO_INSTANCE_KEY_CHARS}"
}

argo_cron_workflow_name() {
  local connector="$1" tenant="$2" source_id="$3"
  if [[ -z "${source_id}" ]]; then
    printf '%s: a CronWorkflow name needs the instance it schedules; got an empty source id.\n' \
      "$connector" >&2
    return 1
  fi
  local key
  key="$(argo_instance_key "$connector" "$tenant" "$source_id")" || return 1

  local name="${connector}-${key}-sync"
  if (( ${#name} > ARGO_CRON_NAME_MAX_CHARS )); then
    printf 'CronWorkflow name %s is %s characters; Argo accepts at most %s. Shorten the connector slug.\n' \
      "$name" "${#name}" "${ARGO_CRON_NAME_MAX_CHARS}" >&2
    return 1
  fi
  printf '%s' "$name"
}

# INVARIANT: two instances of one tenant must never render one name. The key is
# a prefix of a hash, so a collision is possible. The second instance would
# replace the schedule of the first, and the first would stop its syncs.
argo_assert_distinct_cron_names() {
  local connector="$1" tenant="$2"
  shift 2
  local source_id name
  local -A claimed_by=()
  for source_id in "$@"; do
    name="$(argo_cron_workflow_name "$connector" "$tenant" "$source_id")" || return 1
    if [[ -n "${claimed_by[$name]:-}" ]]; then
      printf '%s: source ids %s and %s both name their CronWorkflow %s; one would replace the other. Give one of them a different source id.\n' \
        "$connector" "${claimed_by[$name]}" "$source_id" "$name" >&2
      return 1
    fi
    claimed_by[$name]="$source_id"
  done
}

# INVARIANT: reconcile deletes each name that an earlier release used. An old
# object schedules on its own, so the instance syncs twice while it exists.
_argo_legacy_tenant_prefix() {
  local tenant_prefix="${1:0:${ARGO_LEGACY_TENANT_CHARS}}"
  while [[ "$tenant_prefix" == *[-.] ]]; do
    tenant_prefix="${tenant_prefix%?}"
  done
  printf '%s' "$tenant_prefix"
}

_argo_legacy_name_full_tenant() {
  printf '%s-%s-sync' "$1" "$2"
}

_argo_legacy_name_tenant_prefix() {
  printf '%s-%s-sync' "$1" "$(_argo_legacy_tenant_prefix "$2")"
}

_argo_legacy_name_instance_label() {
  local connector="$1" tenant="$2" source_id="$3"
  printf '%s-%s-%s-sync' "$connector" "${source_id#"${connector}-"}" "$(_argo_legacy_tenant_prefix "$tenant")"
}

_argo_superseded_names() {
  local connector="$1" tenant="$2" source_id="$3" current="$4"
  local candidate
  local -A emitted=()
  local candidates=(
    "$(_argo_legacy_name_full_tenant "$connector" "$tenant")"
    "$(_argo_legacy_name_tenant_prefix "$connector" "$tenant")"
  )
  [[ -z "${source_id}" ]] \
    || candidates+=("$(_argo_legacy_name_instance_label "$connector" "$tenant" "$source_id")")
  for candidate in "${candidates[@]}"; do
    [[ "${candidate}" != "${current}" ]] || continue
    [[ -z "${emitted[$candidate]:-}" ]] || continue
    emitted[$candidate]=1
    printf '%s\n' "${candidate}"
  done
}

_argo_cronworkflow_tenant() {
  local name="$1" owner
  if ! owner="$(kubectl -n "${INSIGHT_NAMESPACE}" get cronworkflow.argoproj.io/"${name}" --ignore-not-found \
        -o jsonpath='{.metadata.labels.insight\.cyberfabric\.com/tenant}' 2>&1)"; then
    printf '%s: kubectl get failed: %s\n' "$name" "$owner" >&2
    return 1
  fi
  printf '%s' "${owner}"
}

# INVARIANT: the same rule as predecessors() and paused_by_operator() in
# apply_connector_schedule.py.
_argo_paused_predecessor() {
  local connector="$1" tenant="$2" source_id="$3" current_name="$4" listed
  if ! listed="$(kubectl -n "${INSIGHT_NAMESPACE}" get cronworkflows.argoproj.io \
        -l "app.kubernetes.io/component=connector-sync,insight.cyberfabric.com/tenant=${tenant},insight.cyberfabric.com/connector=${connector}" \
        -o json 2>&1)"; then
    printf '%s: kubectl get of its earlier CronWorkflows failed: %s\n' "${current_name}" "${listed}" >&2
    return 1
  fi
  printf '%s' "${listed}" | jq -r --arg name "${current_name}" --arg source_id "${source_id}" '
    any((.items // [])[];
      .metadata.name != $name
      and .spec.suspend == true
      and .metadata.annotations["insight.cyberfabric.com/retired"] != "true"
      and any(.spec.workflowSpec.arguments.parameters[]?; .name == "insight_source_id" and .value == $source_id))'
}

# SAFETY: deletes only a CronWorkflow whose tenant label is <tenant>. An
# earlier name holds 8 characters of the tenant, so another tenant can have it.
# WORKAROUND: a delete cascades to the Workflows of <name> and stops a running
# sync. `retire` deletes <name> only on the first apply after its last sync ends.
_argo_delete_cronworkflow_named() {
  local tenant="$1" name="$2" mode="${3:-}"
  local owner del_out running
  owner="$(_argo_cronworkflow_tenant "${name}")" || return 1
  # INVARIANT: a skip prints nothing, because callers read any output as a
  # delete. argo_warn_foreign_tenant_cronworkflows reports the object each tick.
  [[ -n "${owner}" && "${owner}" == "${tenant}" ]] || return 0
  if [[ "${mode}" == retire ]]; then
    # SAFETY: suspend before the read of its running Workflows, so that no
    # sync starts between that read and the delete.
    if ! del_out="$(kubectl -n "${INSIGHT_NAMESPACE}" patch cronworkflow.argoproj.io/"${name}" --type merge \
          -p '{"metadata":{"annotations":{"insight.cyberfabric.com/retired":"true"}},"spec":{"suspend":true}}' 2>&1)"; then
      printf '%s: kubectl patch failed: %s\n' "$name" "$del_out" >&2
      return 1
    fi
    if ! running="$(kubectl -n "${INSIGHT_NAMESPACE}" get workflows.argoproj.io \
          -l "workflows.argoproj.io/cron-workflow=${name},workflows.argoproj.io/completed!=true" -o name 2>&1)"; then
      printf '%s: kubectl get of its running Workflows failed: %s\n' "$name" "$running" >&2
      return 1
    fi
    [[ -z "${running}" ]] || return 0
  fi
  # Pin the namespace explicitly. The rendered CronWorkflow lives in
  # `metadata.namespace: ${INSIGHT_NAMESPACE}`; kubectl without `-n`
  # falls back to the current context's default, and `--ignore-not-found`
  # then silently no-ops when contexts disagree — leaving the orphan in
  # place while the reconcile cascade believes it cleaned up.
  if ! del_out="$(kubectl -n "${INSIGHT_NAMESPACE}" \
        delete cronworkflow.argoproj.io/"${name}" --ignore-not-found 2>&1)"; then
    printf '%s: kubectl delete failed: %s\n' \
      "$name" "$del_out" >&2
    return 1
  fi
  printf '%s\n' "$del_out"
}

# @cpt-begin:cpt-insightspec-algo-reconcile-render-cron-workflow:p1
argo_render_cronworkflow() {
  local schedule_origin="${7:?schedule origin must be supplied as argument 7 (api, annotation, descriptor or default)}"
  local connector="$1" connection_name="$2" schedule="$3" tenant="$4"
  local insight_source_id="$5" dbt_select="$6"
  local deployment_origin="$schedule_origin" deployment_schedule="$schedule"
  if [[ "$#" -ge 8 && -n "$8" ]]; then
    deployment_origin="${8%%$'\n'*}"
    deployment_schedule="${8#*$'\n'}"
  fi
  local cron_name
  cron_name="$(argo_cron_workflow_name "$connector" "$tenant" "$insight_source_id")" || return 1
  python3 "${ARGO_PY_DIR}/render_cronworkflow.py" \
    --connector "$connector" \
    --connection-name "$connection_name" \
    --schedule "$schedule" \
    --schedule-origin "$schedule_origin" \
    --deployment-schedule "$deployment_schedule" \
    --deployment-schedule-origin "$deployment_origin" \
    --tenant "$tenant" \
    --cron-name "$cron_name" \
    --insight-source-id "$insight_source_id" \
    --dbt-select "$dbt_select" \
    --tpl "${ARGO_TPL_DIR}/cron-workflow.yaml.tpl"
}
# @cpt-end:cpt-insightspec-algo-reconcile-render-cron-workflow:p1

argo_error_reason() {
  printf '%s' "$1" | awk 'BEGIN { RS = "[[:space:]]+" } NF { printf "%s%s", separator, $0; separator = " " }'
}

argo_log_schedule_release_failure() {
  local connector="$1" apply_rc="$2" reason="$3"
  if [[ "${apply_rc}" -eq 0 && "${reason}" == *"schedule lock release failed:"* ]]; then
    log_line WARN "${connector}: ${reason}"
  fi
}

argo_cutover_generation() {
  if [[ -n "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}" ]]; then
    python3 "${ARGO_PY_DIR}/connector_suspension.py" generation
  fi
}

# argo_suspend_unapplied_settings <connector> <tenant> <source_id>
# Marks settings_unapplied and suspends each sync CronWorkflow of the instance,
# under its current name and every earlier name. Does nothing without the
# schedule database.
argo_suspend_unapplied_settings() {
  [[ -n "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}" ]] || return 0
  python3 "${ARGO_PY_DIR}/connector_suspension.py" settings-unapplied --namespace "${INSIGHT_NAMESPACE}" \
    --tenant "$2" --connector "$1" --source-id "$3"
}

# argo_lift_unapplied_settings <connector> <tenant> <source_id>
# Leaves the CronWorkflow suspended: the next apply resumes it. Does nothing
# without the schedule database.
argo_lift_unapplied_settings() {
  [[ -n "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}" ]] || return 0
  python3 "${ARGO_PY_DIR}/connector_suspension.py" settings-applied --connector "$1" --source-id "$3"
}

# argo_unapplied_instances
# Prints `<connector>\t<source_id>` for each instance of INSIGHT_TENANT_ID
# with the settings_unapplied mark. Prints nothing without the schedule database.
argo_unapplied_instances() {
  [[ -n "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}" ]] || return 0
  python3 "${ARGO_PY_DIR}/connector_suspension.py" unapplied
}

# argo_settle_bundles <tenant>
# Reads `<connector>\t<source_id>\t<secret>` lines on stdin. Suspends each part
# while another part on its Secret has the settings_unapplied mark, and resumes
# it when none has. Does nothing without the schedule database.
argo_settle_bundles() {
  [[ -n "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}" ]] || return 0
  python3 "${ARGO_PY_DIR}/connector_suspension.py" settle-bundles --namespace "${INSIGHT_NAMESPACE}" --tenant "$1"
}

argo_apply_cronworkflow() {
  local schedule_origin="${7:?schedule origin must be supplied as argument 7 (api, annotation, descriptor or default)}"
  local connector="$1" connection_name="$2" schedule="$3" tenant="$4"
  local insight_source_id="$5" dbt_select="$6"

  # INVARIANT: resolved before anything is rendered or applied. Argo rejects an
  # over-cap name only AFTER a successful apply, leaving an object that carries
  # a SpecError and never schedules — so the length has to stop the apply, not
  # merely the render.
  local current_name
  current_name="$(argo_cron_workflow_name "$connector" "$tenant" "$insight_source_id")" || return 1

  local rendered apply_out
  if [[ -n "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}" ]]; then
    schedule_origin="${8%%$'\n'*}"
    schedule="${8#*$'\n'}"
  fi
  rendered="$(argo_render_cronworkflow "$connector" "$connection_name" \
                "$schedule" "$tenant" "$insight_source_id" \
                "$dbt_select" "$schedule_origin" "${@:8:1}")" || return 1

  # SAFETY: the key is a prefix of a hash, so two tenants can render one name.
  # An apply by that name would give the schedule of one tenant to the other.
  local owner
  owner="$(_argo_cronworkflow_tenant "${current_name}")" || return 1
  if [[ -n "${owner}" && "${owner}" != "${tenant}" ]]; then
    printf '%s: CronWorkflow %s belongs to tenant %s. Reconcile does not apply the schedule of tenant %s to it.\n' \
      "$connector" "${current_name}" "${owner}" "${tenant}" >&2
    return 1
  fi
  local apply_command=(kubectl apply -f -)
  local managed_connection=""
  if [[ "${9:-}" =~ ^[[:xdigit:]]{8}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{12}$ ]]; then
    managed_connection="$9"
  fi
  if [[ -n "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}${CONNECTOR_RESOURCE_DEFAULTS:-}" || -n "$managed_connection" ]]; then
    apply_command=(python3 "${ARGO_PY_DIR}/apply_connector_schedule.py" --connector "$connector" --source-id "$insight_source_id")
    if [[ -n "$managed_connection" ]]; then
      apply_command+=(--connection-id "$managed_connection")
    fi
    if [[ -n "${10:-}" ]]; then
      apply_command+=(--catalog-generation "${10}")
    fi
  fi
  if [[ "${apply_command[0]}" == kubectl && -z "${owner}" ]]; then
    local paused
    paused="$(_argo_paused_predecessor "$connector" "$tenant" "$insight_source_id" "${current_name}")" || return 1
    if [[ "${paused}" == true ]]; then
      # INVARIANT: a create, not an apply. An apply records the suspend in the
      # last-applied configuration, and the next apply removes it.
      rendered="$(printf '%s' "$rendered" | python3 -c 'import sys, yaml
document = yaml.safe_load(sys.stdin)
document["spec"]["suspend"] = True
print(yaml.safe_dump(document, sort_keys=False), end="")')" || return 1
      apply_command=(kubectl create -f -)
    fi
  fi
  if ! apply_out="$(printf '%s' "$rendered" | "${apply_command[@]}" 2>&1)"; then
    printf '%s: kubectl apply failed: %s\n' \
      "$connector" "$apply_out" >&2
    return 1
  fi
  printf '%s\n' "$apply_out"
  if [[ "$apply_out" == *"schedule lock release failed:"* ]]; then
    printf '%s\n' "$apply_out" | awk '/schedule lock release failed:/' >&2
  fi

  # INVARIANT: exit 2 means the apply succeeded but a superseded CronWorkflow
  # was not removed — both schedule the sync until it is gone. The apply reads
  # the superseded CronWorkflows (apply_connector_schedule.py), so they go after it.
  local superseded
  while IFS= read -r superseded; do
    [[ -n "${superseded}" ]] || continue
    _argo_delete_cronworkflow_named "$tenant" "${superseded}" retire >/dev/null || return 2
  done < <(_argo_superseded_names "$connector" "$tenant" "$insight_source_id" "${current_name}")
}

argo_delete_cronworkflow() {
  local connector="$1" tenant="$2" source_id="$3"
  local current_name superseded rc=0

  # A name over the cap was never applied, so there is nothing to remove under
  # it — removal still has to clear the superseded objects below.
  current_name="$(argo_cron_workflow_name "$connector" "$tenant" "$source_id")" || current_name=""

  while IFS= read -r superseded; do
    [[ -n "${superseded}" ]] || continue
    _argo_delete_cronworkflow_named "$tenant" "${superseded}" || rc=1
  done < <(_argo_superseded_names "$connector" "$tenant" "$source_id" "${current_name}")

  [[ -n "${current_name}" ]] || return "$rc"
  _argo_delete_cronworkflow_named "$tenant" "${current_name}" || rc=1
  return "$rc"
}

argo_warn_foreign_tenant_cronworkflows() {
  local tenants=" $* " listed name other
  if ! listed="$(kubectl -n "${INSIGHT_NAMESPACE}" get cronworkflows.argoproj.io \
        -l app.kubernetes.io/component=connector-sync \
        -o jsonpath='{range .items[*]}{.metadata.name}{"\t"}{.metadata.labels.insight\.cyberfabric\.com/tenant}{"\n"}{end}' 2>&1)"; then
    log_line WARN "CronWorkflow listing for the tenant check failed: ${listed}"
    return 0
  fi
  while IFS=$'\t' read -r name other; do
    [[ -n "${name}" && "${tenants}" != *" ${other} "* ]] || continue
    INSIGHT_TENANT_ID="${other}" log_line WARN "CronWorkflow ${name} has tenant '${other}', and no connector Secret names this tenant. It continues to sync. This run does not change it; see README \"Tenants\"."
  done <<<"${listed}"
}

# Unsuspends this instance's schedule. A merge patch, so the apply's
# last-applied configuration never carries `suspend` and a later apply keeps
# whatever an operator sets.
argo_resume_cronworkflow() {
  local connector="$1" tenant="$2" source_id="$3"
  local name out
  name="$(argo_cron_workflow_name "$connector" "$tenant" "$source_id")" || return 1
  if ! out="$(kubectl -n "${INSIGHT_NAMESPACE}" patch cronworkflow.argoproj.io/"${name}" \
        --type merge -p '{"spec":{"suspend":false}}' 2>&1)"; then
    printf '%s: kubectl patch failed: %s\n' "$name" "$out" >&2
    return 1
  fi
  printf '%s\n' "$out"
}

# Only this instance's own schedule. Its siblings keep theirs, and the shapes
# that name no instance are left where they are: they are shared, and removing
# one instance is not a reason to touch what the others may still be using.
argo_delete_instance_cronworkflow() {
  local connector="$1" tenant="$2" source_id="$3"
  local name rc=0
  name="$(argo_cron_workflow_name "$connector" "$tenant" "$source_id")" || return 1
  _argo_delete_cronworkflow_named "$tenant" "$(_argo_legacy_name_instance_label "$connector" "$tenant" "$source_id")" || rc=1
  _argo_delete_cronworkflow_named "$tenant" "${name}" || rc=1
  return "$rc"
}

# argo_applied_revision <connector> <tenant> <source_id>
# Prints the Secret revision that the sync CronWorkflow of the instance carries.
# Returns 1 when the instance has no CronWorkflow of <tenant>, 2 when the read
# failed.
argo_applied_revision() {
  local connector="$1" tenant="$2" source_id="$3" name listed
  name="$(argo_cron_workflow_name "$connector" "$tenant" "$source_id")" || return 2
  listed="$(kubectl -n "${INSIGHT_NAMESPACE}" get cronworkflow.argoproj.io/"${name}" --ignore-not-found -o json)" \
    || return 2
  [[ -n "${listed}" ]] || return 1
  printf '%s' "${listed}" | jq -er --arg tenant "$tenant" --arg label "${ARGO_REVISION_LABEL}" \
    '.metadata.labels // {} | select(.["insight.cyberfabric.com/tenant"] == $tenant) | .[$label] // ""' \
    || return 1
}

# argo_label_revision <connector> <tenant> <source_id> [revision]
# Writes <revision> to the secret-revision label of the sync CronWorkflow of the
# instance. Removes the label when <revision> is empty.
argo_label_revision() {
  local connector="$1" tenant="$2" source_id="$3" revision="${4:-}" name
  name="$(argo_cron_workflow_name "$connector" "$tenant" "$source_id")" || return 1
  if [[ -n "${revision}" ]]; then
    kubectl -n "${INSIGHT_NAMESPACE}" label --overwrite cronworkflow.argoproj.io/"${name}" "${ARGO_REVISION_LABEL}=${revision}"
  else
    kubectl -n "${INSIGHT_NAMESPACE}" label cronworkflow.argoproj.io/"${name}" "${ARGO_REVISION_LABEL}-"
  fi
}

# argo_label_managed_by <connector> <tenant> <source_id> [managed_by]
# Writes <managed_by> to the managed-by label of the sync CronWorkflow of the
# instance. Removes the label when <managed_by> is empty.
argo_label_managed_by() {
  local connector="$1" tenant="$2" source_id="$3" managed_by="${4:-}" name label
  name="$(argo_cron_workflow_name "$connector" "$tenant" "$source_id")" || return 1
  label="${ARGO_MANAGED_BY_LABEL}-"
  [[ -z "${managed_by}" ]] || label="${ARGO_MANAGED_BY_LABEL}=${managed_by}"
  kubectl -n "${INSIGHT_NAMESPACE}" label --overwrite cronworkflow.argoproj.io/"${name}" "${label}"
}

# argo_list_api_instances
# Prints `<tenant> <connector> <source_id>`, tab-separated, for each sync
# CronWorkflow that the connectors API made.
argo_list_api_instances() {
  kubectl -n "${INSIGHT_NAMESPACE}" get cronworkflows.argoproj.io \
    -l "app.kubernetes.io/component=connector-sync,${ARGO_MANAGED_BY_LABEL}=${ARGO_MANAGED_BY_API}" \
    -o jsonpath='{range .items[*]}{.metadata.labels.insight\.cyberfabric\.com/tenant}{"\t"}{.metadata.labels.insight\.cyberfabric\.com/connector}{"\t"}{.metadata.labels.insight\.cyberfabric\.com/source-id}{"\n"}{end}'
}

# Only the shapes that name no instance — for a connector with no source left to
# read an instance id out of, which is every connector that was never installed
# here and every one whose last instance has just gone.
argo_delete_superseded_cronworkflows() {
  local connector="$1" tenant="$2"
  local name rc=0
  while IFS= read -r name; do
    [[ -n "${name}" ]] || continue
    _argo_delete_cronworkflow_named "$tenant" "${name}" || rc=1
  done < <(_argo_superseded_names "$connector" "$tenant" "" "")
  return "$rc"
}

# WORKAROUND: Argo gives a Workflow the phase Running while its `pipeline`
# template waits for the mutex of the connection. Only that node is Pending.
# INVARIANT: a waiting run matches by each rendered parameter except dbt_full_refresh,
# because a full refresh also does the work of a plain run.
argo_waiting_sync_trigger() {
  local connector="$1" tenant="$2" rendered="$3" requested listed
  requested="$(python3 -c 'import json, sys, yaml
print(json.dumps(yaml.safe_load(sys.stdin)["spec"]["arguments"]["parameters"]))' <<<"${rendered}")" || return 1
  listed="$(kubectl -n "${INSIGHT_NAMESPACE}" get workflows.argoproj.io \
    -l "app.kubernetes.io/component=connector-sync-trigger,insight.cyberfabric.com/tenant=${tenant},insight.cyberfabric.com/connector=${connector},workflows.argoproj.io/completed!=true" \
    -o json)" || return 1
  jq -r --argjson requested "${requested}" '
    first((.items // [])[]
      | (.spec.arguments.parameters // []) as $waiting
      | select(all($requested[] | select(.name != "dbt_full_refresh");
          . as $wanted | any($waiting[]; .name == $wanted.name and (.value // "") == $wanted.value)))
      | select((.status.phase // "Pending") == "Pending"
          or any(.status.nodes[]?; .templateName == "pipeline" and .phase == "Pending"))
      | .metadata.name)' <<<"${listed}"
}

# INVARIANT: status 3 is a cutover. Status 4 is a run that waits already, and stdout names it.
# A major run never gets status 4, because no later pass submits its full refresh.
# @cpt-begin:cpt-insightspec-algo-reconcile-render-sync-trigger:p1
argo_submit_sync_trigger() {
  local connector="$1" connection_name="$2" tenant="$3"
  local insight_source_id="$4" dbt_select="$5"
  local bump_kind="${6:-none}"
  local waiting="" rendered create_out create_rc=0
  rendered="$(python3 "${ARGO_PY_DIR}/render_sync_trigger.py" \
    --connector "$connector" \
    --connection-name "$connection_name" \
    --tenant "$tenant" \
    --insight-source-id "$insight_source_id" \
    --dbt-select "$dbt_select" \
    --bump-kind "$bump_kind" \
    --tpl "${ARGO_TPL_DIR}/sync-trigger.yaml.tpl")" || return 1
  if [[ "${bump_kind}" != "major" ]]; then
    waiting="$(argo_waiting_sync_trigger "$connector" "$tenant" "$rendered")" || return 1
  fi
  if [[ -n "${waiting}" ]]; then
    printf '%s' "${waiting}"
    return 4
  fi
  local create_command=(kubectl create -f -)
  if [[ -n "${CONNECTOR_SCHEDULES_DB_NAME+x}${CONNECTOR_SCHEDULES_DB_NAME_FILE+x}${CONNECTOR_RESOURCE_DEFAULTS:-}" ]]; then
    create_command=(python3 "${ARGO_PY_DIR}/apply_connector_schedule.py" --create --connector "$connector" --source-id "$insight_source_id")
  fi
  create_out="$(printf '%s' "$rendered" | "${create_command[@]}" 2>&1)" || create_rc=$?
  if [[ "$create_rc" -ne 0 ]]; then
    if [[ "$create_rc" -eq 3 && "${create_command[0]}" == python3 ]]; then
      return 3
    fi
    printf '%s: kubectl create failed: %s\n' "$connector" "$create_out" >&2
    return 1
  fi
  printf '%s\n' "$create_out"
}
# @cpt-end:cpt-insightspec-algo-reconcile-render-sync-trigger:p1

# @cpt-begin:cpt-insightspec-algo-reconcile-resolve-connection-by-name:p1
argo_resolve_connection_id_by_name() {
  local connection_name="$1"
  local workspace_id
  workspace_id="$(ab_workspace_id)"
  local list_json
  list_json="$(ab_list_connections "$workspace_id")"
  local matches
  matches="$(printf '%s' "$list_json" \
    | python3 "${ARGO_PY_DIR}/filter_connection_by_name.py" --name "$connection_name")"
  local count
  count="$(printf '%s' "$matches" | grep -c . || true)"
  if [[ "$count" -eq 0 ]]; then
    printf 'ERROR: connection name not found\n' >&2
    return 1
  fi
  if [[ "$count" -gt 1 ]]; then
    printf 'ERROR: ambiguous connection name (%s matches)\n' "$count" >&2
    return 1
  fi
  printf '%s' "$matches"
}
# @cpt-end:cpt-insightspec-algo-reconcile-resolve-connection-by-name:p1
