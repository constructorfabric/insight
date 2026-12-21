#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT_DIR="$(cd "$HERE/../../../../.." && pwd)"
cd "$HERE/../../.."

export E2E_COVERAGE_LEDGER="${E2E_COVERAGE_LEDGER:-$HERE/.artifacts/observed_authenticator_endpoints.json}"
rm -f "$E2E_COVERAGE_LEDGER"

AUTH_PORT="${AUTH_PORT:-8083}"
TOKEN_PORT="${TOKEN_PORT:-8093}"
AUTH2_PORT="${AUTH2_PORT:-8085}"
TOKEN2_PORT="${TOKEN2_PORT:-8095}"
AUTH3_PORT="${AUTH3_PORT:-8087}"
TOKEN3_PORT="${TOKEN3_PORT:-8097}"
AUTH4_PORT="${AUTH4_PORT:-8089}"
TOKEN4_PORT="${TOKEN4_PORT:-8099}"
KC_PORT="${KC_PORT:-8084}"
IDENTITY_PORT="${IDENTITY_PORT:-8092}"
REDIS_CT=authenticator-e2e-redis
MARIADB_CT=authenticator-e2e-mariadb
MARIADB_PORT="${MARIADB_PORT:-3399}"
DATABASE_URL="mysql://root@127.0.0.1:$MARIADB_PORT/authenticator"
KC_CT=authenticator-e2e-keycloak
KC_IMAGE=quay.io/keycloak/keycloak:26.8.3
KC_REALM=insight
KC_REALM_B=insight-b
KC_REALM_BROKERED=insight-brokered
KC_REALM_UPSTREAM=upstream
KC_ADMIN_USER=admin
KC_ADMIN_PASSWORD=admin
E2E_USER=dev@company.nonpresent
SEED_DIR="$ROOT_DIR/src/ingestion/tools/seed"
KC_TENANT_ID=00000000-df51-5b42-9538-d2b56b7ee953
KC_TENANT_B_ID=00000000-0000-4000-8000-00000000000b
LOCAL_LOGIN_SOURCE='{"source_type": "faketest", "external_id_claim": "email"}'
LOCAL_LOGIN_A="{\"$KC_TENANT_ID\": $LOCAL_LOGIN_SOURCE}"
LOCAL_LOGIN_A_AND_B="{\"$KC_TENANT_ID\": $LOCAL_LOGIN_SOURCE, \"$KC_TENANT_B_ID\": $LOCAL_LOGIN_SOURCE}"
pids=()

cleanup() {
  set +e
  for p in "${pids[@]:-}"; do kill "$p" 2>/dev/null; done
  docker unpause "$KC_CT" >/dev/null 2>&1
  docker rm -f "$KC_CT" "$REDIS_CT" "$MARIADB_CT" >/dev/null 2>&1
  [[ -n "${KEYS_DIR:-}" ]] && rm -rf "$KEYS_DIR"
  [[ -n "${SVC_KEYS_DIR:-}" ]] && rm -rf "$SVC_KEYS_DIR"
  [[ -n "${AUTH_CONFIG:-}" ]] && rm -f "$AUTH_CONFIG"
  [[ -n "${AUTH2_CONFIG:-}" ]] && rm -f "$AUTH2_CONFIG"
  [[ -n "${AUTH3_CONFIG:-}" ]] && rm -f "$AUTH3_CONFIG"
  [[ -n "${AUTH4_CONFIG:-}" ]] && rm -f "$AUTH4_CONFIG"
}
trap cleanup EXIT

echo "==> dev ES256 signing key"
# ec_param_enc:named_curve: LibreSSL (macOS) otherwise emits explicit EC params
# the authenticator's p256 loader rejects.
KEYS_DIR="$(mktemp -d)"
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -pkeyopt ec_param_enc:named_curve -out "$KEYS_DIR/current.pem"

echo "==> dev service-token keypair (testclient) — generated, never committed"
SVC_KEYS_DIR="$(mktemp -d)"
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -pkeyopt ec_param_enc:named_curve -out "$SVC_KEYS_DIR/testclient.key.pem"
openssl pkey -in "$SVC_KEYS_DIR/testclient.key.pem" -pubout -out "$SVC_KEYS_DIR/testclient.pub.pem"

echo "==> Redis"
docker rm -f "$REDIS_CT" >/dev/null 2>&1 || true
docker run -d --name "$REDIS_CT" -p 6399:6379 redis:7-alpine >/dev/null

echo "==> MariaDB (personal API tokens)"
docker rm -f "$MARIADB_CT" >/dev/null 2>&1 || true
docker run -d --name "$MARIADB_CT" -p "$MARIADB_PORT:3306" \
  -e MARIADB_ALLOW_EMPTY_ROOT_PASSWORD=1 -e MARIADB_DATABASE=authenticator \
  mariadb:11 >/dev/null

echo "==> generate the Keycloak import set (roster realm + e2e overlay)"
KC_IMPORT_DIR="$HERE/.artifacts/keycloak-import"
rm -rf "$KC_IMPORT_DIR" && mkdir -p "$KC_IMPORT_DIR"
command -v uv >/dev/null 2>&1 || {
  echo "uv is required to generate the realm — https://docs.astral.sh/uv/getting-started/installation/" >&2
  exit 1
}
TENANT_DEFAULT_ID="$KC_TENANT_ID" \
uv run --project "$SEED_DIR" insight-seed-realm \
  --dev-email "$E2E_USER" \
  --authenticator-redirect "http://localhost:$AUTH_PORT/auth/callback" \
  --authenticator-redirect "http://localhost:$AUTH2_PORT/auth/callback" \
  --authenticator-redirect "http://localhost:$AUTH3_PORT/auth/callback" \
  --out "$KC_IMPORT_DIR/realm-insight.generated.json"
python3 "$HERE/kc-realm-overlay.py" \
  --realm "$KC_IMPORT_DIR/realm-insight.generated.json" \
  --out-dir "$KC_IMPORT_DIR" \
  --second-realm "$KC_REALM_B" \
  --backchannel-url "http://host.docker.internal:$AUTH_PORT/auth/oidc/back-channel-logout" \
  --access-token-lifespan 15 \
  --brokered-realm "$KC_REALM_BROKERED" \
  --upstream-realm "$KC_REALM_UPSTREAM" \
  --brokered-redirect "http://localhost:$AUTH4_PORT/auth/callback" \
  --kc-base "http://localhost:$KC_PORT" \
  --other-tenant-id "$KC_TENANT_B_ID"
rm -f "$KC_IMPORT_DIR/realm-insight.generated.json"

echo "==> Keycloak :$KC_PORT (realms $KC_REALM, $KC_REALM_B, $KC_REALM_BROKERED, $KC_REALM_UPSTREAM; --import-realm)"
docker rm -f "$KC_CT" >/dev/null 2>&1 || true
# KC_HOSTNAME pins the advertised issuer (and the `iss` of back-channel
# logout tokens) to the host-published origin, so what the authenticator
# discovers is also what admin-triggered logout tokens carry.
docker run -d --name "$KC_CT" -p "$KC_PORT:8080" \
  --add-host=host.docker.internal:host-gateway \
  -e KC_BOOTSTRAP_ADMIN_USERNAME="$KC_ADMIN_USER" \
  -e KC_BOOTSTRAP_ADMIN_PASSWORD="$KC_ADMIN_PASSWORD" \
  -e KC_HOSTNAME="http://localhost:$KC_PORT" \
  -e JAVA_OPTS_APPEND="-Xms256m -Xmx512m" \
  -v "$KC_IMPORT_DIR:/opt/keycloak/data/import:ro" \
  "$KC_IMAGE" start-dev --import-realm >/dev/null

KC_BASE="http://localhost:$KC_PORT"
ISSUER="$KC_BASE/realms/$KC_REALM"
ISSUER_B="$KC_BASE/realms/$KC_REALM_B"
ISSUER_BROKERED="$KC_BASE/realms/$KC_REALM_BROKERED"

echo "==> compile the authenticator and E2E tests"
cargo build --release -p authenticator --bin authenticator --tests

wait_ready() {
  for _ in $(seq 1 "${3:-30}"); do
    curl --connect-timeout 2 --max-time 5 -fsS -o /dev/null "$2" && return 0
    sleep 1
  done
  echo "ERROR: $1 did not become ready ($2)" >&2
  return 1
}

echo "==> wait for Keycloak realm import"
if ! wait_ready keycloak "$ISSUER/.well-known/openid-configuration" 120; then
  docker logs --tail 40 "$KC_CT" >&2 || true
  exit 1
fi
wait_ready keycloak-b "$ISSUER_B/.well-known/openid-configuration" 30
wait_ready keycloak-brokered "$ISSUER_BROKERED/.well-known/openid-configuration" 30
wait_ready keycloak-upstream "$KC_BASE/realms/$KC_REALM_UPSTREAM/.well-known/openid-configuration" 30

echo "==> identity stub :$IDENTITY_PORT (resolves any email/external-id to a person)"
python3 "$HERE/identity-stub.py" "127.0.0.1:$IDENTITY_PORT" >/tmp/authenticator-e2e-identity.log 2>&1 &
pids+=($!)
wait_ready identity-stub "http://localhost:$IDENTITY_PORT/internal/persons/by-external-id?source_type=faketest&external_id=probe"

echo "==> wait for MariaDB and migrate the token schema"
for _ in $(seq 1 60); do
  if docker exec "$MARIADB_CT" healthcheck.sh --connect --innodb_initialized >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
APP__gears__authenticator__config__database_url="$DATABASE_URL" \
  ./target/release/authenticator -c services/authenticator/config/insight.yaml migrate

echo "==> authenticator :$AUTH_PORT"
AUTH_CONFIG="$(mktemp "${TMPDIR:-/tmp}/authenticator-e2e-cfg.XXXXXX")"
sed -e "s/8083/$AUTH_PORT/g" -e "s/8093/$TOKEN_PORT/g" \
    -e 's#/tmp/authenticator-grpc#/tmp/authenticator-e2e1-grpc#' \
  services/authenticator/config/insight.yaml > "$AUTH_CONFIG"
APP__gears__authenticator__config__override_enabled=true \
APP__gears__authenticator__config__redis_url=redis://localhost:6399 \
APP__gears__authenticator__config__database_url="$DATABASE_URL" \
APP__gears__authenticator__config__signing_keys_path="$KEYS_DIR" \
APP__gears__authenticator__config__identity_url="http://localhost:$IDENTITY_PORT" \
APP__gears__authenticator__config__gateway_issuer=http://localhost:8080 \
APP__gears__authenticator__config__idp__issuer_url="$ISSUER" \
APP__gears__authenticator__config__idp__client_id=insight-authenticator \
APP__gears__authenticator__config__idp__client_secret=insight-authenticator-dev-secret \
APP__gears__authenticator__config__idp__local_login="$LOCAL_LOGIN_A" \
APP__gears__authenticator__config__redirect_uri="http://localhost:$AUTH_PORT/auth/callback" \
APP__gears__authenticator__config__service_tokens__public_key_dir="$SVC_KEYS_DIR" \
APP__gears__authenticator__config__idp__refresh_safety_margin_seconds=10 \
APP__gears__authenticator__config__idp__refresh_due_jitter_seconds=1 \
APP__gears__authenticator__config__idp__refresher_tick_seconds=1 \
APP__gears__authenticator__config__mcp_oauth__enabled=true \
APP__gears__authenticator__config__mcp_oauth__public_url="http://localhost:$AUTH_PORT" \
APP__gears__authenticator__config__mcp_oauth__allow_insecure_private_network=true \
  ./target/release/authenticator -c "$AUTH_CONFIG" run \
  >/tmp/authenticator-e2e-auth.log 2>&1 &
pids+=($!)

echo "==> wait for authenticator readiness"
if ! wait_ready authenticator "http://localhost:$AUTH_PORT/.well-known/jwks.json"; then
  tail -20 /tmp/authenticator-e2e-auth.log >&2 || true
  exit 1
fi

echo "==> authenticator #2 :$AUTH2_PORT (override_enabled at its default: false)"
AUTH2_CONFIG="$(mktemp "${TMPDIR:-/tmp}/authenticator-e2e-cfg2.XXXXXX")"
sed -e "s/8083/$AUTH2_PORT/g" -e "s/8093/$TOKEN2_PORT/g" \
    -e 's#/tmp/authenticator-grpc#/tmp/authenticator-e2e2-grpc#' \
  services/authenticator/config/insight.yaml > "$AUTH2_CONFIG"
APP__gears__authenticator__config__redis_url=redis://localhost:6399 \
APP__gears__authenticator__config__database_url="$DATABASE_URL" \
APP__gears__authenticator__config__signing_keys_path="$KEYS_DIR" \
APP__gears__authenticator__config__identity_url="http://localhost:$IDENTITY_PORT" \
APP__gears__authenticator__config__gateway_issuer=http://localhost:8080 \
APP__gears__authenticator__config__idp__issuer_url="$ISSUER" \
APP__gears__authenticator__config__idp__client_id=insight-authenticator \
APP__gears__authenticator__config__idp__client_secret=insight-authenticator-dev-secret \
APP__gears__authenticator__config__idp__local_login="$LOCAL_LOGIN_A" \
APP__gears__authenticator__config__redirect_uri="http://localhost:$AUTH2_PORT/auth/callback" \
APP__gears__authenticator__config__service_tokens__public_key_dir="$SVC_KEYS_DIR" \
  ./target/release/authenticator -c "$AUTH2_CONFIG" run \
  >/tmp/authenticator-e2e-auth2.log 2>&1 &
pids+=($!)

echo "==> wait for authenticator #2 readiness"
if ! wait_ready authenticator2 "http://localhost:$AUTH2_PORT/.well-known/jwks.json"; then
  tail -20 /tmp/authenticator-e2e-auth2.log >&2 || true
  exit 1
fi

echo "==> authenticator #3 :$AUTH3_PORT (host-keyed issuer map, ADR-0003; token sign-in on)"
AUTH3_CONFIG="$(mktemp "${TMPDIR:-/tmp}/authenticator-e2e-cfg3.XXXXXX")"
sed -e "s/8083/$AUTH3_PORT/g" -e "s/8093/$TOKEN3_PORT/g" \
    -e 's#/tmp/authenticator-grpc#/tmp/authenticator-e2e3-grpc#' \
  services/authenticator/config/insight.yaml > "$AUTH3_CONFIG"
APP__gears__authenticator__config__redis_url=redis://localhost:6399 \
APP__gears__authenticator__config__database_url="$DATABASE_URL" \
APP__gears__authenticator__config__signing_keys_path="$KEYS_DIR" \
APP__gears__authenticator__config__identity_url="http://localhost:$IDENTITY_PORT" \
APP__gears__authenticator__config__gateway_issuer=http://localhost:8080 \
APP__gears__authenticator__config__idp__local_login="$LOCAL_LOGIN_A_AND_B" \
APP__gears__authenticator__config__idp__hosts="{\"tenant-a.example\": {\"issuer_url\": \"$ISSUER\", \"client_id\": \"insight-authenticator\", \"client_secret\": \"insight-authenticator-dev-secret\", \"tenant_id\": \"$KC_TENANT_ID\"}, \"tenant-b.example\": {\"issuer_url\": \"$ISSUER_B\", \"client_id\": \"insight-authenticator\", \"client_secret\": \"insight-authenticator-dev-secret\", \"tenant_id\": \"$KC_TENANT_B_ID\"}}" \
APP__gears__authenticator__config__redirect_uri="http://localhost:$AUTH3_PORT/auth/callback" \
APP__gears__authenticator__config__service_tokens__public_key_dir="$SVC_KEYS_DIR" \
APP__gears__authenticator__config__token_login_enabled=true \
APP__gears__authenticator__config__mcp_oauth__enabled=true \
APP__gears__authenticator__config__mcp_oauth__public_url="http://localhost:$AUTH3_PORT" \
  ./target/release/authenticator -c "$AUTH3_CONFIG" run \
  >/tmp/authenticator-e2e-auth3.log 2>&1 &
pids+=($!)

echo "==> wait for authenticator #3 readiness"
if ! wait_ready authenticator3 "http://localhost:$AUTH3_PORT/.well-known/jwks.json"; then
  tail -20 /tmp/authenticator-e2e-auth3.log >&2 || true
  exit 1
fi

echo "==> authenticator #4 :$AUTH4_PORT (one source type per brokered IdP)"
AUTH4_CONFIG="$(mktemp "${TMPDIR:-/tmp}/authenticator-e2e-cfg4.XXXXXX")"
sed -e "s/8083/$AUTH4_PORT/g" -e "s/8093/$TOKEN4_PORT/g" \
    -e 's#/tmp/authenticator-grpc#/tmp/authenticator-e2e4-grpc#' \
  services/authenticator/config/insight.yaml > "$AUTH4_CONFIG"
APP__gears__authenticator__config__redis_url=redis://localhost:6399 \
APP__gears__authenticator__config__database_url="$DATABASE_URL" \
APP__gears__authenticator__config__signing_keys_path="$KEYS_DIR" \
APP__gears__authenticator__config__identity_url="http://localhost:$IDENTITY_PORT" \
APP__gears__authenticator__config__gateway_issuer=http://localhost:8080 \
APP__gears__authenticator__config__idp__issuer_url="$ISSUER_BROKERED" \
APP__gears__authenticator__config__idp__client_id=insight-authenticator \
APP__gears__authenticator__config__idp__client_secret=insight-authenticator-dev-secret \
APP__gears__authenticator__config__idp__brokered_idps="{\"$KC_TENANT_ID\": {\"corp\": {\"source_type\": \"corp-directory\", \"external_id_claim\": \"idp_sub\"}, \"social\": {\"source_type\": \"social-directory\", \"external_id_claim\": \"idp_sub\"}}}" \
APP__gears__authenticator__config__redirect_uri="http://localhost:$AUTH4_PORT/auth/callback" \
APP__gears__authenticator__config__service_tokens__public_key_dir="$SVC_KEYS_DIR" \
  ./target/release/authenticator -c "$AUTH4_CONFIG" run \
  >/tmp/authenticator-e2e-auth4.log 2>&1 &
pids+=($!)

echo "==> wait for authenticator #4 readiness"
if ! wait_ready authenticator4 "http://localhost:$AUTH4_PORT/.well-known/jwks.json"; then
  tail -20 /tmp/authenticator-e2e-auth4.log >&2 || true
  exit 1
fi

export E2E_KC_BASE="$KC_BASE"
export E2E_KC_REALM="$KC_REALM"
export E2E_KC_CONTAINER="$KC_CT"
export E2E_KC_ADMIN_USER="$KC_ADMIN_USER"
export E2E_KC_ADMIN_PASSWORD="$KC_ADMIN_PASSWORD"
export E2E_USER_PASSWORD=insight-dev

echo "==> run the login loop"
AUTH_BASE="http://localhost:$AUTH_PORT" E2E_USER="$E2E_USER" \
E2E_REDIS_URL=redis://localhost:6399 AUTH_LOG=/tmp/authenticator-e2e-auth.log \
  cargo test --release -p authenticator --test e2e_login_loop -- --ignored --nocapture

echo "==> run the MCP OAuth lifecycle"
AUTH_BASE="http://localhost:$AUTH_PORT" E2E_USER="$E2E_USER" \
E2E_REDIS_URL=redis://localhost:6399 \
  cargo test --release -p authenticator --test e2e_mcp_oauth -- --ignored --nocapture

echo "==> run the refresh rotation-with-grace loop (step 10.1)"
AUTH_BASE="http://localhost:$AUTH_PORT" E2E_USER="$E2E_USER" \
IDENTITY_BASE="http://localhost:$IDENTITY_PORT" \
  cargo test --release -p authenticator --test e2e_refresh -- --ignored --nocapture

echo "==> run the session-management loop (step 10.2)"
AUTH_BASE="http://localhost:$AUTH_PORT" E2E_USER="$E2E_USER" \
  cargo test --release -p authenticator --test e2e_sessions -- --ignored --nocapture

echo "==> run the 401 contract for the session-cookie surface"
AUTH_BASE="http://localhost:$AUTH_PORT" \
  cargo test --release -p authenticator --test e2e_unauthorized -- --ignored --nocapture

echo "==> run the __override view-as loop (#1941)"
AUTH_BASE="http://localhost:$AUTH_PORT" AUTH_BASE_DISABLED="http://localhost:$AUTH2_PORT" \
  IDENTITY_BASE="http://localhost:$IDENTITY_PORT" AUTH_LOG=/tmp/authenticator-e2e-auth.log \
  cargo test --release -p authenticator --test e2e_override -- --ignored --nocapture

echo "==> run the host-keyed issuer map loop (ADR-0003)"
AUTH_BASE="http://localhost:$AUTH3_PORT" AUTH_FLAT_BASE="http://localhost:$AUTH_PORT" \
  AUTH3_LOG=/tmp/authenticator-e2e-auth3.log \
  E2E_IDP_ISSUER="$ISSUER" E2E_IDP2_ISSUER="$ISSUER_B" \
  E2E_USER="$E2E_USER" \
  cargo test --release -p authenticator --test e2e_hostmap -- --ignored --nocapture

echo "==> run the token sign-in loop (stand smoke on tenant realms)"
AUTH_BASE="http://localhost:$AUTH3_PORT" AUTH_FLAT_BASE="http://localhost:$AUTH_PORT" \
  IDENTITY_BASE="http://localhost:$IDENTITY_PORT" DATABASE_URL="$DATABASE_URL" \
  E2E_TENANT_A="$KC_TENANT_ID" E2E_TENANT_B="$KC_TENANT_B_ID" \
  cargo test --release -p authenticator --test e2e_token_login -- --ignored --nocapture

echo "==> run the cross-host loop (a session or token of one tenant on the host of another)"
AUTH_BASE="http://localhost:$AUTH3_PORT" \
  IDENTITY_BASE="http://localhost:$IDENTITY_PORT" DATABASE_URL="$DATABASE_URL" \
  E2E_TENANT_A="$KC_TENANT_ID" E2E_TENANT_B="$KC_TENANT_B_ID" \
  cargo test --release -p authenticator --test e2e_cross_host -- --ignored --nocapture

echo "==> run the brokered login loop (one source type per brokered IdP)"
AUTH_BASE="http://localhost:$AUTH4_PORT" AUTH_LOG=/tmp/authenticator-e2e-auth4.log \
  IDENTITY_BASE="http://localhost:$IDENTITY_PORT" \
  E2E_KC_UPSTREAM_REALM="$KC_REALM_UPSTREAM" E2E_TENANT_ID="$KC_TENANT_ID" \
  cargo test --release -p authenticator --test e2e_brokered_login -- --ignored --nocapture

echo "==> run the back-channel logout loop (step 10.3)"
AUTH_BASE="http://localhost:$AUTH_PORT" \
  cargo test --release -p authenticator --test e2e_backchannel -- --ignored --nocapture

echo "==> run the layer-2 rate-limit loop (step 10.6)"
AUTH_BASE="http://localhost:$AUTH_PORT" E2E_USER="$E2E_USER" \
  cargo test --release -p authenticator --test e2e_ratelimit -- --ignored --nocapture

echo "==> run the IdP background-refresher loop (step 10.4: outage + invalid_grant)"
AUTH_BASE="http://localhost:$AUTH_PORT" \
  cargo test --release -p authenticator --test e2e_refresher -- --ignored --nocapture

echo "==> run the two-tenant isolation checks against the rig Redis"
E2E_REDIS_URL=redis://localhost:6399 \
  cargo test --release -p authenticator --bin authenticator tenant_isolation_tests -- --ignored --nocapture

echo "==> run the service-token loop (step 06)"
AUTH_BASE="http://localhost:$AUTH_PORT" \
  TOKEN_ENDPOINT="http://localhost:$TOKEN_PORT/internal/token" \
  SVC_KEY="$SVC_KEYS_DIR/testclient.key.pem" \
  cargo test --release -p authenticator --test e2e_service_token -- --ignored --nocapture

echo "==> PASS (endpoint-coverage ledger: $E2E_COVERAGE_LEDGER)"
