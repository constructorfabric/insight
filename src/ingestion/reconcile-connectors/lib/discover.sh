#!/usr/bin/env bash
# ---------------------------------------------------------------------------
# @cpt:cpt-insightspec-featstatus-reconcile — desired-state discovery
# @cpt-algo:cpt-insightspec-algo-reconcile-discover-secrets-v2:p1
# @cpt-algo:cpt-insightspec-algo-reconcile-compute-cfg-hash:p1
#
# Reads connectors/*/descriptor.yaml and K8s Secrets in namespace `data`
# (label app.kubernetes.io/part-of=insight) to build the "desired state"
# the reconcile engine drives Airbyte toward. Sourced — never executed
# directly. All values are streamed as TSV on stdout so callers can pipe
# through `while IFS=$'\t' read ...`.
#
# Function naming: `disc_*` prefix; lowercase.
# ---------------------------------------------------------------------------

# NOTE: this file is sourced; no top-level `set -euo pipefail` (leaks into
# interactive shells and breaks PROMPT_COMMAND on unset vars).

: "${INSIGHT_NAMESPACE:?INSIGHT_NAMESPACE must be set, e.g. insight}"
: "${CONNECTORS_DIR:?CONNECTORS_DIR must be set, typically src/ingestion/connectors}"

# Resolve project layout relative to this file.
_DISC_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
: "${INGESTION_DIR:=$(cd "${_DISC_LIB_DIR}/../.." && pwd)}"  # RULE-DEFAULTS-OK: derived path, not a config input
: "${SECRET_LABEL_SELECTOR:=app.kubernetes.io/part-of=insight}"  # RULE-DEFAULTS-OK: project-fixed label selector, not operator-tunable

# ---------------------------------------------------------------------------
# disc_load_descriptors
# Walks ${CONNECTORS_DIR}/*/*/descriptor.yaml and emits TSV per descriptor:
#   name<TAB>connector_dir<TAB>version<TAB>type<TAB>cdk_image<TAB>dbt_select<TAB>namespace
#     (type = nocode|cdk; cdk_image is the full Docker reference sourced from
#      `descriptor.images.cdk.image` per ADR-0016, empty for nocode or absent;
#      dbt_select is the dbt selector passed to the ingestion-pipeline.)
# cdk_image goes through RECONCILE_IMAGE_MIRRORS (JSON {"<registry>": "<mirror>"},
# chart value ingestion.reconcile.imageMirrors) before it is emitted, so an
# install that may only pull from its own registry registers the mirrored
# reference in Airbyte (python/mirror_image_ref.py). Airbyte's own JOB_KUBE_CONNECTOR_IMAGE_REGISTRY leaves
# a reference that already names a registry untouched, so it cannot do this.
# This is the single bash-side reader of descriptor.yaml — every other lib /
# python helper consumes values via this TSV rather than re-reading the file.
# Skips files missing `name` or `version`; logs a WARN to stderr per skip.
# ---------------------------------------------------------------------------
disc_load_descriptors() {
  # @cpt-begin:cpt-insightspec-algo-reconcile-discover-secrets-v2:p1:inst-ds-descriptor
  local desc
  while IFS= read -r -d '' desc; do
    local connector_dir
    connector_dir="$(dirname "${desc}")"
    python3 - "${desc}" "${connector_dir}" "${_DISC_LIB_DIR}/../python" <<'PY'
import sys, yaml
path, connector_dir = sys.argv[1], sys.argv[2]
sys.path.insert(0, sys.argv[3])
from mirror_image_ref import mirror, mirrors_from_env
try:
    with open(path) as f:
        d = yaml.safe_load(f) or {}
except Exception as exc:  # noqa: BLE001
    sys.stderr.write(f"WARN: cannot parse {path}: {exc}\n"); sys.exit(0)
name = d.get("name")
version = d.get("version")
ctype = d.get("type", "nocode")
# Image refs are sourced from the map-style images: block per ADR-0016;
# legacy top-level cdk_image fields no longer exist.
images = d.get("images") or {}
cdk_entry = images.get("cdk") or {}
cdk_image = (cdk_entry.get("image") or "") if isinstance(cdk_entry, dict) else ""
cdk_image = mirror(cdk_image, mirrors_from_env())
dbt_select = d.get("dbt_select", "") or ""
# The connector's ClickHouse namespace, read here because the file is already
# open. No `bronze_<slug>` fallback: a hyphenated slug would name a database
# that is not the one the connector writes to.
namespace = ((d.get("connection") or {}).get("namespace") or "") if isinstance(d.get("connection"), dict) else ""
if not name:
    sys.stderr.write(f"WARN: descriptor missing name, skip: {path}\n"); sys.exit(0)
if version is None:
    sys.stderr.write(f"WARN: descriptor missing version, skip: {path}\n"); sys.exit(0)
print(f"{name}\t{connector_dir}\t{version}\t{ctype}\t{cdk_image}\t{dbt_select}\t{namespace}")
PY
  done < <(find "${CONNECTORS_DIR}" -name 'descriptor.yaml' -print0 2>/dev/null)
  # @cpt-end:cpt-insightspec-algo-reconcile-discover-secrets-v2:p1:inst-ds-descriptor
}

# ---------------------------------------------------------------------------
# disc_load_secrets [namespace]
# `kubectl get secret -n NS -l SECRET_LABEL_SELECTOR -o json` and emits TSV:
#   connector_label<TAB>source_id<TAB>secret<TAB>cfg_hash<TAB>tenant
# Secrets without the `insight.cyberfabric.com/connector` annotation are
# skipped with a WARN to stderr (Decision #8: bad/unlabelled → WARN+skip).
# The tenant is the `insight.cyberfabric.com/tenant` label. A Secret without
# it takes the install tenant only in the app namespace (INSIGHT_NAMESPACE).
# Elsewhere, and for a bad label, the row has an empty cfg_hash and tenant, and
# stderr gets a WARN.
# When CONNECTOR_SECRETS_NAMESPACE is set, the Secrets of that namespace are
# read too. Their `secret` column is `<namespace>/<name>` (see disc_get_secret),
# and each of them replaces the app-namespace Secret of the same tenant,
# connector and source id. A failed listing of either namespace fails this
# function.
# A connector whose descriptor sets `secret.from_connector` gets one row per
# Secret of that connector (see disc_secret_borrowers).
# ---------------------------------------------------------------------------
disc_load_secrets() {
  # @cpt-begin:cpt-insightspec-algo-reconcile-discover-secrets-v2:p1:inst-ds-list-secrets
  local namespace="${1:-${INSIGHT_NAMESPACE}}"
  local json
  if ! json="$(kubectl -n "${namespace}" get secret \
        -l "${SECRET_LABEL_SELECTOR}" -o json 2>/dev/null)"; then
    printf 'disc_load_secrets: kubectl get secret failed in ns %s\n' "${namespace}" >&2
    return 1
  fi
  local secrets_namespace="${CONNECTOR_SECRETS_NAMESPACE:-}" preferred=() preferred_json=""
  if [[ -n "${secrets_namespace}" && "${secrets_namespace}" != "${namespace}" ]]; then
    if ! preferred_json="$(kubectl -n "${secrets_namespace}" get secret \
          -l "${SECRET_LABEL_SELECTOR}" -o json 2>/dev/null)"; then
      printf 'disc_load_secrets: kubectl get secret failed in ns %s\n' "${secrets_namespace}" >&2
      return 1
    fi
    preferred=(--preferred "${secrets_namespace}")
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-discover-secrets-v2:p1:inst-ds-list-secrets
  # @cpt-begin:cpt-insightspec-algo-reconcile-discover-secrets-v2:p1:inst-ds-loop
  # Canonical hash routine lives in python/extract_secret_loop.py and reuses
  # the same SHA-256 policy as compute_cfg_hash.py — keep them in lockstep.
  local borrowers legacy_tenant=()
  borrowers="$(disc_secret_borrowers)" || return 1
  local install_tenant="${RECONCILE_INSTALL_TENANT_ID:-${INSIGHT_TENANT_ID:-}}"
  if [[ "${namespace}" == "${INSIGHT_NAMESPACE}" && -n "${install_tenant}" ]]; then
    legacy_tenant=(--legacy-tenant "${install_tenant}")
  fi
  # shellcheck disable=SC2086 # one CONNECTOR=OWNER word per borrower
  printf '%s' "${json}" | python3 "${_DISC_LIB_DIR}/../python/extract_secret_loop.py" \
    "${legacy_tenant[@]}" "${preferred[@]}" ${borrowers} 3<<<"${preferred_json}"
  # @cpt-end:cpt-insightspec-algo-reconcile-discover-secrets-v2:p1:inst-ds-loop
}

# ---------------------------------------------------------------------------
# disc_get_secret <secret> [kubectl get args...]
# `kubectl get secret` for one `secret` column of disc_load_secrets:
# `<namespace>/<name>`, or a bare name in INSIGHT_NAMESPACE.
# ---------------------------------------------------------------------------
disc_get_secret() {
  local secret="$1" namespace="${INSIGHT_NAMESPACE}"
  shift
  if [[ "${secret}" == */* ]]; then
    namespace="${secret%%/*}"
    secret="${secret#*/}"
  fi
  kubectl -n "${namespace}" get secret "${secret}" "$@"
}

# ---------------------------------------------------------------------------
# disc_secret_borrowers
# One `CONNECTOR=OWNER` line per descriptor that sets `secret.from_connector`:
# CONNECTOR has no Secret of its own and runs on OWNER's credentials, one
# instance per OWNER instance. It lets one API account feed connections with
# different schedules (zoom-joined runs on the zoom Secret).
# ---------------------------------------------------------------------------
disc_secret_borrowers() {
  python3 - "${CONNECTORS_DIR}" <<'PY'
import sys
from pathlib import Path

import yaml

for path in sorted(Path(sys.argv[1]).glob("*/*/descriptor.yaml")):
    try:
        d = yaml.safe_load(path.read_text(encoding="utf-8")) or {}
    except Exception as exc:  # noqa: BLE001
        sys.stderr.write(f"WARN: cannot parse {path}: {exc}\n")
        continue
    owner = (d.get("secret") or {}).get("from_connector")
    if d.get("name") and owner:
        print(f"{d['name']}={owner}")
PY
}

# disc_secret_owner <connector>
# The connector whose Secrets carry <connector>'s credentials: its
# `secret.from_connector`, or itself.
disc_secret_owner() {
  local connector="$1" pair
  while IFS= read -r pair; do
    [[ "${pair%%=*}" == "${connector}" ]] && { printf '%s' "${pair#*=}"; return 0; }
  done < <(disc_secret_borrowers)
  printf '%s' "${connector}"
}

# ---------------------------------------------------------------------------
# disc_load_instances [namespace]
# The desired state as one relation: every descriptor this build ships, joined
# with every instance of it this install configures, once for each tenant.
# Emits TSV
#   name  connector_dir  version  type  cdk_image  dbt_select  namespace \
#   source_id  secret_name  cfg_hash  tenant
# with source_id, secret_name and cfg_hash empty for a descriptor no Secret of
# the tenant names. The tenants are those of the Secrets and INSIGHT_TENANT_ID.
#
# INVARIANT: one Secret listing per tick, and a failed listing fails this
# function. Asking per connector lets a transient API error answer "no Secret"
# for one of them, and "no Secret" is what drives the cascade that deletes a
# connector's sources — so the two must not be confusable. Callers MUST treat a
# non-zero return as "learned nothing this tick", never as an empty desired
# state.
# ---------------------------------------------------------------------------
disc_load_instances() {
  local namespace="${1:-${INSIGHT_NAMESPACE}}"
  local descriptors_file secrets_file rc=0
  descriptors_file="$(mktemp -t insight-descriptors.XXXXXX)" || return 1
  secrets_file="$(mktemp -t insight-secrets.XXXXXX)" || { rm -f "${descriptors_file}"; return 1; }

  if ! disc_load_descriptors > "${descriptors_file}"; then
    rm -f "${descriptors_file}" "${secrets_file}"
    return 1
  fi
  if ! disc_load_secrets "${namespace}" > "${secrets_file}"; then
    rm -f "${descriptors_file}" "${secrets_file}"
    return 1
  fi

  python3 "${_DISC_LIB_DIR}/../python/plan_instances.py" \
    "${descriptors_file}" "${secrets_file}" "${INSIGHT_TENANT_ID:-}" || rc=$?
  rm -f "${descriptors_file}" "${secrets_file}"
  return "${rc}"
}

# ---------------------------------------------------------------------------
# disc_instances_of <connector> [namespace]
# Every instance of ONE connector for INSIGHT_TENANT_ID: TSV
# `source_id  secret_name  cfg_hash`, one line each, empty when it has none.
#
# INVARIANT: returns non-zero when the Secrets could not be read, and callers
# MUST tell that from an empty list. "This connector has no instance" and "the
# API did not answer" look identical downstream and mean opposite things.
# ---------------------------------------------------------------------------
disc_instances_of() {
  local connector="$1"
  local namespace="${2:-${INSIGHT_NAMESPACE}}"
  local secrets
  secrets="$(disc_load_secrets "${namespace}")" || return 1
  printf '%s\n' "${secrets}" \
    | awk -F'\t' -v connector="${connector}" -v tenant="${INSIGHT_TENANT_ID:-}" \
        '$1 == connector && $5 == tenant { print $2 "\t" $3 "\t" $4 }'
}

# ---------------------------------------------------------------------------
# disc_compute_cfg_hash <secret_name> [namespace]
# Fetches the named secret's `.data` map and prints the canonical sha256
# hex hash. Hash policy: keys sorted lexicographically, base64 values
# verbatim, no whitespace (matches disc_load_secrets inline form so that
# a per-secret recompute is byte-identical to the bulk form).
# ---------------------------------------------------------------------------
disc_compute_cfg_hash() {
  # @cpt-begin:cpt-insightspec-algo-reconcile-compute-cfg-hash:p1:inst-cch-decode
  local secret_name="$1"
  local namespace="${2:-${INSIGHT_NAMESPACE}}"
  local data_json
  if ! data_json="$(kubectl -n "${namespace}" get secret "${secret_name}" \
        -o jsonpath='{.data}' 2>/dev/null)"; then
    printf 'disc_compute_cfg_hash: kubectl get secret %s failed in ns %s\n' \
      "${secret_name}" "${namespace}" >&2
    return 1
  fi
  # @cpt-end:cpt-insightspec-algo-reconcile-compute-cfg-hash:p1:inst-cch-decode
  # @cpt-begin:cpt-insightspec-algo-reconcile-compute-cfg-hash:p1:inst-cch-canonical
  # @cpt-begin:cpt-insightspec-algo-reconcile-compute-cfg-hash:p1:inst-cch-sha256
  # @cpt-begin:cpt-insightspec-algo-reconcile-compute-cfg-hash:p1:inst-cch-return
  [[ -n "${data_json}" && "${data_json}" != "null" ]] || data_json='{}'
  printf '%s' "${data_json}" | python3 "${_DISC_LIB_DIR}/../python/compute_cfg_hash.py"
  # @cpt-end:cpt-insightspec-algo-reconcile-compute-cfg-hash:p1:inst-cch-return
  # @cpt-end:cpt-insightspec-algo-reconcile-compute-cfg-hash:p1:inst-cch-sha256
  # @cpt-end:cpt-insightspec-algo-reconcile-compute-cfg-hash:p1:inst-cch-canonical
}

# ---------------------------------------------------------------------------
# disc_match_descriptor_to_secret <connector_name> [namespace]
# Echoes the K8s Secret name whose annotation
# `insight.cyberfabric.com/connector` == <connector_name>, or == its
# `secret.from_connector` owner.
# Exit:
#   0  match found; name on stdout.
#   1  no Secret matches (genuine "missing"; safe for cascade-delete).
#   2  kubectl/API failure (transient). Caller MUST NOT treat as
#      "missing" — destructive cascade-delete callers gate on this.
# ---------------------------------------------------------------------------
disc_match_descriptor_to_secret() {
  local connector_name="$1"
  local namespace="${2:-${INSIGHT_NAMESPACE}}"
  # Run kubectl out-of-pipe so its rc is observable. Otherwise a
  # transient API failure ($? from inside `cmd | python`) gets masked
  # and the caller's cascade-delete fires on a healthy secret.
  local list_json kubectl_rc
  list_json="$(kubectl -n "${namespace}" get secret \
                -l "${SECRET_LABEL_SELECTOR}" -o json 2>/dev/null)"
  kubectl_rc=$?
  if [[ ${kubectl_rc} -ne 0 ]]; then
    printf 'disc_match_descriptor_to_secret: kubectl failed listing secrets in ns %s (rc=%d)\n' \
      "${namespace}" "${kubectl_rc}" >&2
    return 2
  fi
  local match target
  target="$(disc_secret_owner "${connector_name}")"
  match="$(printf '%s' "${list_json}" | python3 -c '
import sys, json
target = sys.argv[1]
data = json.load(sys.stdin)
for it in data.get("items", []):
    md = it.get("metadata", {})
    annos = md.get("annotations", {}) or {}
    if annos.get("insight.cyberfabric.com/connector") == target:
        print(md.get("name", "")); sys.exit(0)
sys.exit(1)
' "${target}")" || { printf '' ; return 1; }
  printf '%s' "${match}"
}

# ---------------------------------------------------------------------------
# disc_required_fields_for_connector <connector_name>
# Reads `secret.required_fields` from the connector's descriptor.yaml via
# python/parse_descriptor.py. Prints one field name per line on stdout.
# Exit: 0 found, 1 not found (field absent in descriptor).
# ---------------------------------------------------------------------------
disc_required_fields_for_connector() {
  local connector="$1"
  # Resolve descriptor by glob — connectors live under an area directory
  # (e.g. ${CONNECTORS_DIR}/collaboration/m365/), so the slug alone doesn't
  # uniquely locate the descriptor.
  local desc_glob desc_path
  # shellcheck disable=SC2206
  desc_glob=("${CONNECTORS_DIR}"/*/"${connector}"/descriptor.yaml)
  desc_path="${desc_glob[0]}"
  [[ -f "${desc_path}" ]] || return 1
  python3 "${_DISC_LIB_DIR}/../python/parse_descriptor.py" \
    --descriptor "${desc_path}" \
    --field secret.required_fields
}

# ---------------------------------------------------------------------------
# disc_skip_unlabelled <secret_name> [namespace]
# Returns 0 if the named secret carries the `connector` annotation;
# 1 otherwise. Caller WARNs and skips per Decision #8.
# ---------------------------------------------------------------------------
disc_skip_unlabelled() {
  local secret_name="$1"
  local namespace="${2:-${INSIGHT_NAMESPACE}}"
  local val
  val="$(kubectl -n "${namespace}" get secret "${secret_name}" \
          -o jsonpath='{.metadata.annotations.insight\.cyberfabric\.com/connector}' \
          2>/dev/null || true)"
  [[ -n "${val}" ]]
}
