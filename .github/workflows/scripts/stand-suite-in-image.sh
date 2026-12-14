#!/usr/bin/env bash
set -euo pipefail

: "${UI_TESTS_IMAGE:?is required}"
: "${GITHUB_WORKSPACE:?is required}"
: "${INSIGHT_STAND_BASE_URL:?is required}"
: "${INSIGHT_STAND_PERSONA_PASSWORD:?is required}"
: "${INSIGHT_STAND_MANIFEST:?is required}"
: "${INSIGHT_STAND_ARTIFACT_DIR:?is required}"
: "${STAND_RELEASE:?is required}"
: "${STAND_NAMESPACE:?is required}"
: "${REDACT:?is required}"
if [[ ! -f "$INSIGHT_STAND_MANIFEST" ]]; then
  echo '::error::stand manifest was not found; check INSIGHT_STAND_MANIFEST' >&2
  exit 1
fi

mkdir -p "$INSIGHT_STAND_ARTIFACT_DIR" "$GITHUB_WORKSPACE/test-results"

# The suite gets a copy of the manifest whose sql_api says what the deployed
# release serves; the published manifest stays as the seed wrote it.
if ! platform="$(kubectl get configmap "$STAND_RELEASE-platform" -n "$STAND_NAMESPACE" \
  -o json 2> >(python3 "$REDACT" >&2))"; then
  echo "::error::could not read configmap/$STAND_RELEASE-platform, so the suite cannot tell whether the SQL API is on." >&2
  exit 1
fi
suite_manifest="$(mktemp)"
trap 'rm -f "$suite_manifest"' EXIT
jq --argjson sql_api "$(jq '.data.SQL_API_ENABLED == "true"' <<<"$platform")" \
  '.capabilities.sql_api = $sql_api' "$INSIGHT_STAND_MANIFEST" > "$suite_manifest"

unset INSIGHT_SQL_API_TOKEN
if jq -e '.capabilities.sql_api == true' "$suite_manifest" >/dev/null; then
  if ! analytics="$(kubectl get deployment "$STAND_RELEASE-analytics" -n "$STAND_NAMESPACE" \
    -o json 2> >(python3 "$REDACT" >&2))"; then
    echo "::error::the stand serves the SQL API, and deployment/$STAND_RELEASE-analytics could not be read." >&2
    exit 1
  fi
  ref="$(jq -c '[.spec.template.spec.containers[].env[]? | select(.name == "APP__gears__analytics__config__sql_api__token") | .valueFrom.secretKeyRef] | first // empty' <<<"$analytics")"
  if [[ -z "$ref" ]]; then
    echo "::error::the stand serves the SQL API, and deployment/$STAND_RELEASE-analytics reads its token from no Secret." >&2
    exit 1
  fi
  secret_name="$(jq -r '.name' <<<"$ref")"
  secret_key="$(jq -r '.key' <<<"$ref")"
  if ! secret="$(kubectl get secret "$secret_name" -n "$STAND_NAMESPACE" \
    -o json 2> >(python3 "$REDACT" >&2))"; then
    echo "::error::the stand serves the SQL API, and secret/$secret_name could not be read." >&2
    exit 1
  fi
  token="$(jq -r --arg key "$secret_key" '.data[$key] // empty' <<<"$secret" | base64 --decode)"
  if [[ -z "$token" ]]; then
    echo "::error::the stand serves the SQL API, and secret/$secret_name has no value under $secret_key." >&2
    exit 1
  fi
  if [[ "$token" == *$'\n'* || "$token" == *$'\r'* ]]; then
    echo '::error::The SQL API token must be a single line.' >&2
    exit 1
  fi
  printf '::add-mask::%s\n' "${token//%/%25}"
  export INSIGHT_SQL_API_TOKEN="$token"
fi

run_args=(
  --pull never
  --rm
  --init
  --ipc=host
  --network host
  --user "$(id -u):$(id -g)"
  -e INSIGHT_STAND_BASE_URL
  -e INSIGHT_STAND_PERSONA_PASSWORD
  -e INSIGHT_SQL_API_TOKEN
  -v "$suite_manifest:/stand/manifest.json:ro"
  -e INSIGHT_STAND_MANIFEST=/stand/manifest.json
  -v "$GITHUB_WORKSPACE/tests:/workspace/tests:ro"
  -v "$INSIGHT_STAND_ARTIFACT_DIR:/stand/artifacts"
  -e INSIGHT_STAND_ARTIFACT_DIR=/stand/artifacts
  -v "$GITHUB_WORKSPACE/test-results:/workspace/test-results"
  -w /workspace
  -e HOME=/tmp
  -e XDG_CACHE_HOME=/tmp/.cache
  -e UV_PYTHON_INSTALL_DIR=/tmp/uv-python
  -e UV_PROJECT_ENVIRONMENT=/tmp/stand-tests
  -e PLAYWRIGHT_BROWSERS_PATH=/ms-playwright
)

realm=deploy/compose/keycloak/realm-insight.generated.json
if [[ -f "$GITHUB_WORKSPACE/$realm" ]]; then
  run_args+=(-v "$GITHUB_WORKSPACE/$realm:/workspace/$realm:ro")
fi

docker run "${run_args[@]}" "$UI_TESTS_IMAGE" sh -ceu '
  python -m pip install --user --no-cache-dir "uv==0.12.0"
  export PATH="$HOME/.local/bin:$PATH"
  uv sync --project /workspace/tests --frozen --no-dev --no-install-project
  export PYTHONPATH="/workspace/tests/lib${PYTHONPATH:+:$PYTHONPATH}"
  uv run --project /workspace/tests --no-sync pytest "$@"
' sh "$@" 2>&1 | python3 "$REDACT"
