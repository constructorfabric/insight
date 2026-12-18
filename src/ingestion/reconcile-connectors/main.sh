#!/usr/bin/env bash
# ---------------------------------------------------------------------------
# @cpt:cpt-insightspec-featstatus-reconcile — single declarative entrypoint
# @cpt-flow:cpt-insightspec-flow-reconcile-run-reconcile-v2:p1
# @cpt-flow:cpt-insightspec-flow-reconcile-run-adopt-v2:p1
# @cpt-flow:cpt-insightspec-flow-reconcile-dry-run:p2
#
# Replaces the legacy fan of scripts (connect.sh, register.sh, cleanup.sh,
# sync-state.sh, reset-connector.sh, update-connectors.sh,
# update-connections.sh) with one CLI:
#
#   reconcile-connectors.sh [adopt|reconcile] [--dry-run]
#                           [--tenant <id>] [--connector <name>] [--no-gc]
#
# Default subcommand is `reconcile`. `adopt` performs a one-shot
# annotation pass on existing legacy resources (no creates / deletes).
# ---------------------------------------------------------------------------

if (( BASH_VERSINFO[0] < 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] < 1) )); then
  printf 'Reconcile needs bash 4.1 or later. This bash is %s.\n' "${BASH_VERSION}" >&2
  exit 2
fi

set -euo pipefail

SCRIPT_DIR="$( cd "$(dirname "${BASH_SOURCE[0]}")" && pwd )"

# shellcheck source=lib/env.sh
source "${SCRIPT_DIR}/lib/env.sh"
# shellcheck source=lib/secrets.sh
source "${SCRIPT_DIR}/lib/secrets.sh"
# shellcheck source=lib/log.sh
source "${SCRIPT_DIR}/lib/log.sh"
# shellcheck source=lib/airbyte.sh
source "${SCRIPT_DIR}/lib/airbyte.sh"
# shellcheck source=lib/argo.sh
source "${SCRIPT_DIR}/lib/argo.sh"
# shellcheck source=lib/discover.sh
source "${SCRIPT_DIR}/lib/discover.sh"
# shellcheck source=lib/validate.sh
source "${SCRIPT_DIR}/lib/validate.sh"
# shellcheck source=lib/reconcile.sh
source "${SCRIPT_DIR}/lib/reconcile.sh"
# shellcheck source=lib/adopt.sh
source "${SCRIPT_DIR}/lib/adopt.sh"
# shellcheck source=lib/sweep.sh
source "${SCRIPT_DIR}/lib/sweep.sh"

# ---------------------------------------------------------------------------
# usage — print CLI help and exit. Called for -h/--help and on bad args.
# ---------------------------------------------------------------------------
usage() {
  cat <<'EOF'
Usage: reconcile-connectors.sh [adopt|reconcile] [OPTIONS]

Subcommands:
  reconcile (default)    Apply descriptor-driven reconcile across all connectors
  adopt                  One-shot annotation pass for legacy resources
                         (no creates / deletes)

Options:
  --dry-run              Print diff report without applying changes
  --tenant <uuid>        Limit reconcile to one tenant (reconcile only). Two
                         tenants can have the same connector and source id.
  --connector <name>     Limit reconcile to one connector — every instance of it
  --source-id <id>       Narrow further to one instance. Only accepted beside
                         --connector, and only for `reconcile`: a source id
                         names an instance WITHIN a connector and is not
                         guaranteed unique across them, and `adopt` refuses a
                         connector that has more than one instance at all.
                         Without --tenant, the instance of INSIGHT_TENANT_ID.
  --no-gc                Skip orphan garbage collection (reconcile only)
  --no-sync-trigger      Suppress one-shot sync-trigger after data-affecting changes
  -h, --help             Show this usage and exit 0

Environment:
  INSIGHT_TENANT_ID      Override the cluster ConfigMap tenant_id. The tenant
                         of a connector Secret in the app namespace that has
                         no insight.cyberfabric.com/tenant label
  AIRBYTE_URL            Airbyte server base URL
                         (e.g., http://airbyte-server.airbyte.svc:8001)
  AIRBYTE_TOKEN_FILE     Path to bearer token file
                         (default: /var/run/secrets/airbyte/token)
EOF
}

# ---------------------------------------------------------------------------
# resolve_tenant_id — resolve insight tenant id with env-wins policy.
# @cpt-begin:cpt-insightspec-flow-reconcile-run-reconcile-v2:p1:inst-rr-resolve-tenant
# (also covers inst-ad-resolve-tenant for the adopt flow)
# ---------------------------------------------------------------------------
resolve_tenant_id() {
  local val="${INSIGHT_TENANT_ID:-}" tenant
  if [[ -z "${val}" ]]; then
    val="$(kubectl -n data get cm insight-config \
            -o jsonpath='{.data.tenant_id}' 2>/dev/null || true)"
  fi
  if [[ -z "${val}" ]]; then
    printf 'resolve_tenant_id: no INSIGHT_TENANT_ID env and no ConfigMap insight-config in ns data\n' >&2
    return 1
  fi
  if ! tenant="$(python3 "${SCRIPT_DIR}/python/tenant_id.py" "${val}")"; then
    printf 'resolve_tenant_id: the tenant id %s is not a UUID. Reconcile stops.\n' "${val}" >&2
    return 1
  fi
  printf '%s' "${tenant}"
}
# @cpt-end:cpt-insightspec-flow-reconcile-run-reconcile-v2:p1:inst-rr-resolve-tenant

main() {
  # Arguments before the endpoint is probed: a misspelled flag is the caller's
  # own mistake, and making them wait on a network timeout to be told so — or
  # to be shown `--help` — is a poor trade.
  local subcmd="reconcile"
  local dry_run=0
  local connector=""
  local source_id=""
  local tenant=""
  local no_gc=0
  local no_sync_trigger=0

  while [[ $# -gt 0 ]]; do
    case "$1" in
      adopt|reconcile)   subcmd="$1"; shift ;;
      --dry-run)         dry_run=1; shift ;;
      # Checked rather than `${2:?}`: that expansion ends the shell where it
      # stands, so the caller is told nothing about usage and the exit code is
      # not the one this CLI answers a bad invocation with.
      --connector)
        [[ $# -ge 2 && -n "$2" ]] || { printf -- '--connector requires NAME\n' >&2; usage >&2; return 64; }
        connector="$2"; shift 2 ;;
      --source-id)
        [[ $# -ge 2 && -n "$2" ]] || { printf -- '--source-id requires ID\n' >&2; usage >&2; return 64; }
        source_id="$2"; shift 2 ;;
      --tenant)
        [[ $# -ge 2 && -n "$2" ]] || { printf -- '--tenant requires ID\n' >&2; usage >&2; return 64; }
        tenant="$(python3 "${SCRIPT_DIR}/python/tenant_id.py" "$2")" \
          || { printf -- '--tenant requires a UUID\n' >&2; usage >&2; return 64; }
        shift 2 ;;
      --no-gc)           no_gc=1; shift ;;
      --no-sync-trigger) no_sync_trigger=1; shift ;;
      -h|--help)         usage; return 0 ;;
      *)                 printf 'unknown arg: %s\n' "$1" >&2; usage >&2; return 64 ;;
    esac
  done

  # A source id names an instance within a connector, not across the install:
  # two connectors may both have one called `main`. Searching for it on its own
  # would either pick a connector by accident or claim to have narrowed to one
  # instance while touching several.
  if [[ -n "${source_id}" && -z "${connector}" ]]; then
    printf -- '--source-id requires --connector: a source id identifies an instance within one connector\n' >&2
    usage >&2
    return 64
  fi

  # `adopt` reads which instance the existing resources belong to from the one
  # Secret the connector has, and refuses a connector that has more than one —
  # so there is never an instance for this flag to choose between. Refused
  # rather than ignored: a flag that is accepted and does nothing reads as a
  # narrowing that was applied.
  if [[ -n "${source_id}" && "${subcmd}" != "reconcile" ]]; then
    printf -- '--source-id applies to reconcile only; %s does not select between instances\n' \
      "${subcmd}" >&2
    usage >&2
    return 64
  fi
  if [[ -n "${tenant}" && "${subcmd}" != "reconcile" ]]; then
    printf -- '--tenant applies to reconcile only; %s serves INSIGHT_TENANT_ID\n' "${subcmd}" >&2
    usage >&2
    return 64
  fi

  # @cpt-begin:cpt-insightspec-flow-reconcile-run-reconcile-v2:p1:inst-rr-resolve-airbyte-env
  # AIRBYTE_URL / AIRBYTE_TOKEN_FILE are honored by lib/airbyte.sh; nothing
  # to do here besides asserting the URL is non-empty.
  : "${AIRBYTE_URL:?AIRBYTE_URL must be set (e.g. http://airbyte-server:8001)}"
  # ARGO_INSTANCE_ID is optional. When the cluster's Argo workflow controller
  # runs with `instanceID:` set, every Workflow / CronWorkflow must carry a
  # matching `workflows.argoproj.io/controller-instanceid` label or the
  # controller ignores it. When the controller has no instanceID, leave
  # ARGO_INSTANCE_ID empty and the label is omitted.
  export ARGO_INSTANCE_ID="${ARGO_INSTANCE_ID:-}"  # RULE-DEFAULTS-OK: optional gating label, empty == no filter
  : "${ARGO_SERVICE_ACCOUNT:?ARGO_SERVICE_ACCOUNT must be set -- the K8s ServiceAccount Argo workflow pods run under, needs read access to airbyte auth secrets and create/patch workflowtaskresults. The standard chart provides RELEASE-reconcile.}"
  : "${CONNECTOR_SECRETS_NAMESPACE:?CONNECTOR_SECRETS_NAMESPACE must be set -- the namespace of the connector Secrets that the connectors service writes. Without it, reconcile deletes the instances of those Secrets. The standard chart sets NAMESPACE-connector-secrets, named after the app namespace.}"

  # Preflight: probe Airbyte before touching any layer. Without this, a
  # dead port-forward / unreachable service cascades into a python
  # stacktrace per layer (every json.load on empty curl output crashes).
  # One clean error here — and a non-zero exit — is much friendlier.
  local _health_code
  _health_code="$(curl -s -o /dev/null --max-time 5 -w '%{http_code}' \
    "${AIRBYTE_URL%/}/api/v1/health" 2>/dev/null || true)"
  if [[ "${_health_code}" != "200" ]]; then
    printf 'ERROR: Airbyte API unreachable at %s (health probe returned %s).\n' \
      "${AIRBYTE_URL}" "${_health_code:-no-response}" >&2
    printf '  Check that the server pod is running and the port-forward / Service is alive.\n' >&2
    return 2
  fi
  # @cpt-end:cpt-insightspec-flow-reconcile-run-reconcile-v2:p1:inst-rr-resolve-airbyte-env

  local tenant_id
  if ! tenant_id="$(resolve_tenant_id)"; then
    return 1
  fi
  export INSIGHT_TENANT_ID="${tenant_id}"

  # Lifecycle event (stdout JSON → Loki). Replaces the old stderr header;
  # the same fields ride as structured keys so one LogQL filter finds them.
  log_event reconcile.started \
    "starting ${subcmd} (tenant=${tenant_id})" \
    "$(jq -cn \
        --arg subcommand "${subcmd}" \
        --arg connector "${connector:-}" \
        --arg source_id "${source_id:-}" \
        --arg only_tenant "${tenant:-}" \
        --argjson dry_run "$(( dry_run ))" \
        --argjson no_gc "$(( no_gc ))" \
        --argjson no_sync_trigger "$(( no_sync_trigger ))" \
        '{subcommand: $subcommand,
          connector: (if $connector == "" then "all" else $connector end),
          source_id: (if $source_id == "" then "all" else $source_id end),
          tenants: (if $only_tenant == "" then "all" else $only_tenant end),
          dry_run: ($dry_run == 1), no_gc: ($no_gc == 1),
          no_sync_trigger: ($no_sync_trigger == 1)}')"

  # @cpt-begin:cpt-insightspec-flow-reconcile-dry-run:p2:inst-dr-call-flow
  case "${subcmd}" in
    adopt)
      adopt_run "${dry_run}" "${connector}"
      ;;
    reconcile)
      reconcile_run "${dry_run}" "${no_sync_trigger}" "${no_gc}" "${connector}" "${source_id}" "${tenant}"
      ;;
    *)
      printf 'unreachable: bad subcommand %s\n' "${subcmd}" >&2
      return 70
      ;;
  esac
  # @cpt-end:cpt-insightspec-flow-reconcile-dry-run:p2:inst-dr-call-flow
}

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  # Abnormal-exit event: `set -e` aborts skip log_run_summary entirely, so
  # without this a crashed tick would leave NO terminal event in Loki and
  # look identical to "never ran". reconcile.completed still owns the
  # normal path (including errors counted by the loop).
  trap '_rc=$?; ab_destination_credentials_close; if [[ ${_rc} -ne 0 ]]; then
          log_event reconcile.failed "reconcile aborted with exit code ${_rc}" \
            "{\"status\":\"aborted\",\"exit_code\":${_rc}}" || true
        fi' EXIT
  main "$@"
fi
