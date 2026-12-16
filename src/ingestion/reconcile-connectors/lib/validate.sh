#!/usr/bin/env bash
# valsec_* — connector secret validation (sourceable; NO top-level CLI)
# NOTE: this file is sourced; no top-level `set -euo pipefail`.

VALSEC_SCRIPT_DIR="$( cd "$(dirname "${BASH_SOURCE[0]}")" && pwd )"
VALSEC_PY_DIR="$( cd "${VALSEC_SCRIPT_DIR}/../python" && pwd )"

# valsec_check_secret <connector_dir> <secret_data_json>
# <secret_data_json> is the decoded data of the Secret that the run read
# (extract_secret_data.py). Returns 0 when it has a value for each required
# field of the descriptor, 2 when it has not, with the first missing field on
# stdout. Any other code is a failure of the validation itself.
valsec_check_secret() {
  # connector_dir is the FULL path emitted by disc_load_descriptors
  # (e.g. "src/ingestion/connectors/collaboration/m365"); the bare
  # connector slug as a fallback would silently look up
  # `${connector}/descriptor.yaml` relative to the cron pod's cwd and
  # always miss. Require the caller to pass the resolved path.
  local connector_dir="${1:-}" secret_data_json="${2:-}"
  : "${connector_dir:?valsec_check_secret: connector_dir (arg 1) is required — pass the full path from disc_load_descriptors}"
  python3 "${VALSEC_PY_DIR}/validate_secret.py" \
    --descriptor "${connector_dir}/descriptor.yaml" \
    --secret-stringdata <(printf '%s' "${secret_data_json}")
}
