#!/usr/bin/env bash
# NOTE: this file is sourced; no top-level `set -euo pipefail`.

secret_list_by_label() {
  local label="$1"
  kubectl get secrets -A -l "${label}" -o json
}

secret_read_data() {
  local namespace="$1" name="$2"
  kubectl -n "$namespace" get secret "$name" -o json
}

secret_get_annotation() {
  local namespace="$1" name="$2" key="$3"
  kubectl -n "$namespace" get secret "$name" -o jsonpath="{.metadata.annotations.${key//./\\.}}"
}
