#!/usr/bin/env bash
# NOTE: this file is sourced; no top-level `set -euo pipefail`.

env_load() {
  : "${AIRBYTE_URL:?must be set}"
  : "${INSIGHT_NAMESPACE:=insight}"
  : "${INSIGHT_RECONCILE_TOKEN_TTL:=600}"
  export AIRBYTE_URL INSIGHT_NAMESPACE INSIGHT_RECONCILE_TOKEN_TTL
}

env_in_cluster_p() {
  test -f /var/run/secrets/kubernetes.io/serviceaccount/token
}
