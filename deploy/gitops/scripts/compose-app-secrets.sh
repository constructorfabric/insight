#!/usr/bin/env bash
#
# compose-app-secrets.sh — derive the insight-{analytics,authenticator,
# identity-resolution,v3-core}-config Secrets from credentials already
# materialised in the cluster's `insight-db-creds` Secret, plus the L2
# service hosts declared in environments/<env>/values.yaml.
#
# Why this exists: the chart auto-generates these "config" Secrets only
# when `credentials.autoGenerate: true`. The gitops contract forbids
# that combo (`gitops + autoGenerate=true` is blocked by the chart
# validator — rotation safety for ArgoCD reconciliation). The engineer
# is on the hook for creating the config Secrets in gitops mode.
#
# Rather than seal them as static manifests (which would need re-sealing
# every password rotation), we compose them at deploy time from the
# already-sealed `insight-db-creds`. Idempotent — each run replaces the
# whole Secret (see put_secret).
#
# Inputs (env vars):
#   ENV           required — selects environments/$ENV/values.yaml
#   NS_APP        required — namespace where the Secrets land (insight)
#   RELEASE       required — used to compute identity-resolution svc name
#
# The script reads from `environments/$ENV/values.yaml`:
#   .mariadb.host    .mariadb.port   .mariadb.username    .mariadb.database
#   .clickhouse.host .clickhouse.port .clickhouse.database
#   .redis.host      .redis.port
#   .identityResolution.databaseName (defaults to "identity")
#   .insightV3Core.existingSecret (optional; when set and
#                                  .global.insightV3Core.deploy is true, compose
#                                  that Secret and require insight-v3-core-token)
#   .authenticator.oidc.defaultTenantId (required; the install's one tenant,
#                                 a lowercase UUID — the chart's single tenant
#                                 source. The keys that used to copy it are
#                                 refused.)
#   .identityUrl                 (optional; the identity URL ANALYTICS calls.
#                                 Empty = the default
#                                 `http://<release>-identity-resolution:8082`.
#                                 The authenticator does NOT use this — see below.)
#   .identityResolution.deploy   required to be true — the authenticator's
#                                 login-bootstrap resolve
#                                 (GET /internal/persons/by-external-id /
#                                 by-email-override) only exists on
#                                 identity-resolution (constructorfabric/insight#1960).
#                                 The authenticator is ALWAYS pointed at
#                                 `http://<release>-identity-resolution:8082`,
#                                 unlike analytics (overridable via
#                                 .identityUrl above).
#   .authenticator.oidc.resolveBy        external_id (default) | email — which
#                                        question the login bootstrap asks.
#   .tenants                     required, non-empty. In external_id mode,
#                                each identity provider and each localLogin
#                                sets sourceType and externalIdClaim; they
#                                become idp.brokered_idps and idp.local_login.
#                                authenticator.oidc.sourceType, externalIdClaim,
#                                issuerUrl and redirectUri are refused.
#   .analytics.aiAssist.enabled  .adminOnly  .model
#   .analytics.aiAssist.credentialsSecret
#                                optional; the chart's defaults (false, true,
#                                "claude-sonnet-5"). With enabled=true,
#                                credentialsSecret must name a sealed Secret
#                                with token-encryption-key (required) and
#                                api-key (optional). The pod reads them by
#                                secretKeyRef. values.yaml must not carry them.
#
# Cleartext passwords live only in this shell's memory; they are never
# written to disk and never echoed.

set -euo pipefail

: "${ENV:?ENV is required}"
: "${NS_APP:?NS_APP is required}"
: "${RELEASE:?RELEASE is required}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VALUES="$ROOT/environments/$ENV/values.yaml"

[ -f "$VALUES" ] || { echo "ERROR: $VALUES not found" >&2; exit 1; }
command -v yq      >/dev/null || { echo "ERROR: yq is required" >&2; exit 1; }
command -v kubectl >/dev/null || { echo "ERROR: kubectl is required" >&2; exit 1; }

# ── L2 connection coordinates (per-env, from values.yaml) ──
MDB_HOST=$(yq -r '.mariadb.host'             "$VALUES")
MDB_PORT=$(yq -r '.mariadb.port    // 3306'  "$VALUES")
MDB_USER=$(yq -r '.mariadb.username'         "$VALUES")
MDB_DB=$(  yq -r '.mariadb.database'         "$VALUES")
CH_HOST=$( yq -r '.clickhouse.host'          "$VALUES")
CH_PORT=$( yq -r '.clickhouse.port  // 8123' "$VALUES")
CH_DB=$(   yq -r '.clickhouse.database'      "$VALUES")
# Topology of the warehouse (epic #2010). The chart renders these into the
# service Secrets under credentials.autoGenerate; in gitops mode this script is
# the only place they come from, and a service without them refuses to start
# against a Replicated database (assert_database_topology).
CH_CLUSTER_MODE=$(yq -r '.clickhouse.clusterMode // false' "$VALUES")
CH_CLUSTER_NAME=$(yq -r '.clickhouse.clusterName // ""'    "$VALUES")
CORE_CONFIG_SECRET=$(yq -r '.insightV3Core.existingSecret // ""' "$VALUES")
# A Secret name left behind after the service is turned off composes nothing.
if [ "$(yq -r '.global.insightV3Core.deploy // false' "$VALUES")" != "true" ]; then
  CORE_CONFIG_SECRET=""
fi
CORE_SERVICE_KEY_SECRET=$(yq -r '.insightV3Core.serviceKey.secret // ""' "$VALUES")
RD_HOST=$( yq -r '.redis.host'               "$VALUES")
RD_PORT=$( yq -r '.redis.port       // 6379' "$VALUES")
TENANT_ID=$(yq -r '.authenticator.oidc.defaultTenantId // ""' "$VALUES")
for removed in .global.tenantDefaultId .ingestion.reconcile.tenantId .identityResolution.seed.tenantDefaultId; do
  if [ -n "$(yq -r "${removed} // \"\"" "$VALUES")" ]; then
    echo "ERROR: ${removed#.} is removed in $VALUES — the tenant is set once, in authenticator.oidc.defaultTenantId, as a lowercase UUID" >&2
    exit 1
  fi
done
if ! [[ "$TENANT_ID" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]]; then
  echo "ERROR: authenticator.oidc.defaultTenantId in $VALUES must be the install's tenant as a lowercase UUID (got '$TENANT_ID')" >&2
  exit 1
fi
if [ "$(yq -r '.identityResolution.bootstrapAdminPersonId | type' "$VALUES")" != "!!null" ]; then
  echo "ERROR: identityResolution.bootstrapAdminPersonId is removed in $VALUES: list the first admins in tenants[].admins (#4384)" >&2
  exit 1
fi
IDENTITY_RESOLUTION_DB=$(yq -r '.identityResolution.databaseName // "identity"' "$VALUES")
CORE_DB=$(yq -r '.insightV3Core.databaseName // "insight_v3"' "$VALUES")
AUTHENTICATOR_DB=$(yq -r '.authenticator.databaseName // "authenticator"' "$VALUES")
CORE_CH_READER=$(yq -r '.insightV3Core.clickhouseReaderUsername // "insight_v3_reader"' "$VALUES")
# The identity URL ANALYTICS calls. Empty = the identity-resolution Service
# (constructorfabric/insight#1602). The AUTHENTICATOR does NOT use this —
# see AUTHENTICATOR_IDENTITY_URL below.
IDENTITY_URL=$(yq -r '.identityUrl // ""' "$VALUES")
AUDIT_BROKERS=$(yq -r '.redpanda.brokers // ""' "$VALUES")
AUDIT_RETENTION_MS=$(yq -r '.audit.topicRetentionMs // 86400000' "$VALUES")
AUDIT_REPLICATION_FACTOR=$(yq -r '.audit.topicReplicationFactor // 1' "$VALUES")
[ -n "$IDENTITY_URL" ] && [ "$IDENTITY_URL" != "null" ] || IDENTITY_URL="http://${RELEASE}-identity-resolution:8082"
ANALYTICS_URL="http://${RELEASE}-analytics:8081"

# The authenticator's login-bootstrap resolve
# (GET /internal/persons/by-external-id / by-email-override) only exists on
# identity-resolution (constructorfabric/insight#1960) — so, unlike analytics
# above, the authenticator is ALWAYS pointed at identity-resolution,
# regardless of .identityUrl. Refuse to compose a config that would point it
# at a service that was never deployed (helm's own render-time check —
# charts/insight/templates/_helpers.tpl `insight.validate` — covers the
# non-gitops path; this mirrors it for gitops installs, which skip that
# validator entirely since autoGenerate=false short-circuits the chart's own
# Secret rendering).
IDENTITY_RESOLUTION_DEPLOY=$(yq -r '.identityResolution.deploy // false' "$VALUES")
if [ "$IDENTITY_RESOLUTION_DEPLOY" != "true" ]; then
  echo "ERROR: identityResolution.deploy must be true in $VALUES — the authenticator's login-bootstrap resolve only exists on identity-resolution (constructorfabric/insight#1960)." >&2
  exit 1
fi
AUTHENTICATOR_IDENTITY_URL="http://${RELEASE}-identity-resolution:8082"

# ── Authenticator OIDC (NGINX_BFF). ──
AUTH_CLIENT_ID=$(          yq -r '.authenticator.oidc.clientId     // "insight-authenticator"' "$VALUES")
# Confidential-client secret: prefer the sealed `insight-oidc` Secret (Passbolt →
# seal-secret; never committed) and fall back to values.yaml (local/dev IdPs whose
# secret is not sensitive, e.g. the baked Keycloak dev client).
# If the env ships a sealed insight-oidc, wait for the controller to materialise it
# rather than silently composing an empty client secret on a fresh deploy.
if kubectl -n "$NS_APP" get sealedsecret insight-oidc >/dev/null 2>&1; then
  for i in $(seq 1 30); do
    kubectl -n "$NS_APP" get secret insight-oidc >/dev/null 2>&1 && break
    sleep 1
  done
  kubectl -n "$NS_APP" get secret insight-oidc >/dev/null 2>&1 || {
    echo "ERROR: sealed insight-oidc never materialised — refusing to compose an empty OIDC client secret" >&2
    exit 1
  }
fi
AUTH_CLIENT_SECRET=$(kubectl -n "$NS_APP" get secret insight-oidc \
  -o jsonpath='{.data.oidc-client-secret}' 2>/dev/null | base64 -d || true)
[ -n "$AUTH_CLIENT_SECRET" ] || AUTH_CLIENT_SECRET=$(yq -r '.authenticator.oidc.clientSecret // ""' "$VALUES")
# Requested OIDC scopes (space-delimited for the env layer; the authenticator
# splits it back into a list). Default matches the config default; an IdP that
# only issues a refresh token WITH offline_access (e.g. Entra) adds it here.
AUTH_SCOPES=$(yq -r '(.authenticator.oidc.scopes // ["openid","email","profile"]) | join(" ")' "$VALUES")
# Which question the login bootstrap asks to find the person: `external_id`
# (default) resolves by the IdP's own stable user id under source_type;
# `email` resolves by the token's `email` claim against the ROSTER's addresses
# (GET /internal/persons/by-roster-email) — for installs whose IdP has no
# directory connector, where nothing seeds an id binding for the provider and
# external_id matches nobody.
AUTH_RESOLVE_BY=$(yq -r '.authenticator.oidc.resolveBy // "external_id"' "$VALUES")
# yq's `//` does not fire on an explicit empty string, but the chart's sprig
# `default` does — normalise here so one values file cannot mean `external_id`
# through the chart and a hard failure through this script.
[ -n "$AUTH_RESOLVE_BY" ] || AUTH_RESOLVE_BY="external_id"
refuse_removed_key() {
  # $1 = the key, $2 = what replaces it
  if [ "$(yq -r "($1 // \"\") | tostring" "$VALUES")" != "" ]; then
    echo "ERROR: ${1#.} is removed in $VALUES: $2" >&2
    exit 1
  fi
}
for removed in .keycloakConfig.tenants .authenticator.oidc.brokeredIdps; do
  refuse_removed_key "$removed" "declare the tenants, with sourceType and externalIdClaim on each identity provider, in the top-level tenants value (#4384)"
done
for removed in .authenticator.oidc.sourceType .authenticator.oidc.externalIdClaim; do
  refuse_removed_key "$removed" "set it per tenant on each identity provider in tenants (identity providers) or in tenants[].localLogin (realm users)"
done
for removed in .authenticator.oidc.issuerUrl .authenticator.oidc.redirectUri; do
  refuse_removed_key "$removed" "the issuer and the callback of each tenant come from tenants[].host and keycloak.hostname"
done
if [ "$(yq -r '.tenants // [] | length' "$VALUES")" = "0" ]; then
  echo "ERROR: tenants is empty in $VALUES: declare the tenants of the install (#4384)" >&2
  exit 1
fi
# The person lookup of each login, as the gear's JSON maps:
#   brokered_idps: tenant UUID -> IdP alias -> {source_type, external_id_claim}
#   local_login:   tenant UUID -> {source_type, external_id_claim}
# from_entries only on a non-empty list: yq 4.44.3 (the functional-k3s pin)
# does not support it on an empty one, nor if/then/else.
# `map`, not `[...[] | {...}]`: yq builds an object from an empty stream.
AUTH_BROKERED_IDPS=$(yq -o=json -I=0 '(.tenants // []) | map(select((.identityProviders // []) | length > 0)) | map({"key": .tenantId, "value": (.identityProviders | map({"key": .alias, "value": {"source_type": (.sourceType // ""), "external_id_claim": (.externalIdClaim // "")}}) | from_entries)}) | (select(length > 0) | from_entries) // {}' "$VALUES")
LOCAL_LOGIN_TENANTS=$(yq -r '[(.tenants // [])[] | select((.localLogin | type) == "!!map" and (.localLogin | length) > 0)] | length' "$VALUES")
if [ "$LOCAL_LOGIN_TENANTS" != "0" ] && [ "$(yq -r '.keycloakConfig.allowLocalLogin == true' "$VALUES")" != "true" ]; then
  echo "ERROR: tenants[].localLogin needs keycloakConfig.allowLocalLogin: true in $VALUES. A local login gives the realm a password form: use it on test stands only." >&2
  exit 1
fi
AUTH_LOCAL_LOGIN=$(yq -o=json -I=0 '(.tenants // []) | map(select((.localLogin | type) == "!!map" and (.localLogin | length) > 0)) | map({"key": .tenantId, "value": {"source_type": (.localLogin.sourceType // ""), "external_id_claim": (.localLogin.externalIdClaim // "")}}) | (select(length > 0) | from_entries) // {}' "$VALUES")
LOGIN_SOURCE_KEYS_SET=$(yq -r '[(.tenants // [])[] | (.identityProviders // [])[] | select(has("sourceType") or has("externalIdClaim"))] | length' "$VALUES")
LOCAL_LOGIN_KEYS_SET=$(yq -r '[(.tenants // [])[] | select((.localLogin | type) == "!!map") | .localLogin | select(has("sourceType") or has("externalIdClaim"))] | length' "$VALUES")
# The Secret holds each map as a single-quoted YAML scalar, where a quote is doubled.
AUTH_BROKERED_IDPS_YAML=${AUTH_BROKERED_IDPS//\'/\'\'}
AUTH_LOCAL_LOGIN_YAML=${AUTH_LOCAL_LOGIN//\'/\'\'}
# Off unless a values file says otherwise: it widens who may enter, and the
# chart-rendered path defaults it the same way.
AUTH_PROVISION_ON_LOGIN=$(yq -r '.authenticator.oidc.provisionOnLogin // false' "$VALUES")
# `__override` view-as login (insight#1941/#1944) — dev/demo stands ONLY.
AUTH_OVERRIDE_ENABLED=$(yq -r '.authenticator.overrideEnabled // false' "$VALUES")
# `POST /auth/token-login` for stand smoke tests (insight#4461).
AUTH_TOKEN_LOGIN_ENABLED=$(yq -r '.authenticator.tokenLoginEnabled // false' "$VALUES")
# The authn-tls discovery FQDN — the minted token `iss` and downstream issuer.
GATEWAY_ISSUER="https://${RELEASE}-authenticator.${NS_APP}.svc.cluster.local:8443"
GATEWAY_JWKS_URL="http://${RELEASE}-authenticator.${NS_APP}.svc.cluster.local:8083/.well-known/jwks.json"
AUTH_TOKEN_AUD="http://${RELEASE}-authenticator.${NS_APP}.svc.cluster.local:8093/internal/token"

case "$AUTH_RESOLVE_BY" in
  external_id|email) ;;
  *)
    echo "ERROR: authenticator.oidc.resolveBy must be external_id or email in $VALUES (got '$AUTH_RESOLVE_BY')" >&2
    exit 1
    ;;
esac

# The chart refuses the same shapes at render; the gear refuses them at boot,
# where they show only as a crash.
if [ "$AUTH_RESOLVE_BY" = "email" ]; then
  [ "$LOGIN_SOURCE_KEYS_SET" = "0" ] && [ "$LOCAL_LOGIN_KEYS_SET" = "0" ] || {
    echo "ERROR: a tenant in $VALUES sets sourceType or externalIdClaim, which cannot be used with resolveBy=email — an email login reads no source type" >&2
    exit 1
  }
else
  [ "$AUTH_BROKERED_IDPS" != "{}" ] || [ "$AUTH_LOCAL_LOGIN" != "{}" ] || {
    echo "ERROR: no tenant in $VALUES has an identity provider or localLogin — resolveBy=external_id needs a source type for each sign-in (constructorfabric/insight#1960)" >&2
    exit 1
  }
  INCOMPLETE_SOURCES=$(
    { echo "$AUTH_BROKERED_IDPS" | yq -p=json -r 'to_entries | .[] | .key as $tenant | .value | to_entries | .[] | select(.value.source_type == "" or .value.external_id_claim == "") | $tenant + "/" + .key'
      echo "$AUTH_LOCAL_LOGIN" | yq -p=json -r 'to_entries | .[] | select(.value.source_type == "" or .value.external_id_claim == "") | .key + "/localLogin"'
    } | tr '\n' ' '
  )
  [ -z "${INCOMPLETE_SOURCES// /}" ] || {
    echo "ERROR: every identity provider and localLogin in tenants needs sourceType and externalIdClaim, in $VALUES: $INCOMPLETE_SOURCES" >&2
    exit 1
  }
fi

# The email mode's lookup is confined to the roster, and identity refuses it
# with no roster declared — every sign-in would be denied. Catch it here, while
# the operator is still editing values.
if [ "$AUTH_RESOLVE_BY" = "email" ]; then
  ROSTER_SOURCE_TYPE=$(yq -r '.identityResolution.rosterSourceType // ""' "$VALUES")
  [ -n "$ROSTER_SOURCE_TYPE" ] && [ "$ROSTER_SOURCE_TYPE" != "null" ] || {
    echo "ERROR: authenticator.oidc.resolveBy=email needs identityResolution.rosterSourceType in $VALUES — the email lookup is confined to the roster, and without one identity refuses it rather than matching an address any source happened to state" >&2
    exit 1
  }
  # The gear refuses this pair at boot (minting needs the source-native id the
  # roster observed), so a stand that sets both composes cleanly and then
  # CrashLoops with auth always on at the next pod start.
  if [ "$(yq -r '.authenticator.oidc.provisionOnLogin // false' "$VALUES")" = "true" ]; then
    echo "ERROR: authenticator.oidc.provisionOnLogin cannot be used with resolveBy=email in $VALUES — no login provisions in this mode" >&2
    exit 1
  fi
fi

for v in MDB_HOST MDB_USER MDB_DB CH_HOST CH_DB RD_HOST; do
  [ -n "${!v}" ] && [ "${!v}" != "null" ] || {
    echo "ERROR: $v not set in $VALUES" >&2
    exit 1
  }
done

# ── Passwords (from the controller-materialised insight-db-creds) ──
if ! kubectl -n "$NS_APP" get secret insight-db-creds >/dev/null 2>&1; then
  echo "ERROR: Secret $NS_APP/insight-db-creds not found." >&2
  echo "       Apply the L3 sealed manifests first:" >&2
  echo "         kubectl apply -f environments/$ENV/sealed-secrets/insight/" >&2
  echo "       Then wait a few seconds for the sealed-secrets-controller" >&2
  echo "       to decrypt before re-running." >&2
  exit 1
fi

MDB_PW=$(kubectl -n "$NS_APP" get secret insight-db-creds \
  -o jsonpath='{.data.mariadb-password}'   | base64 -d)
RD_PW=$( kubectl -n "$NS_APP" get secret insight-db-creds \
  -o jsonpath='{.data.redis-password}'     | base64 -d)
# Each service logs in to ClickHouse as its own user, never as the admin. The
# pods read those passwords from insight-db-creds by secretKeyRef, and
# create-databases.sh provisions the users from the same keys.
read_creds_key() {
  kubectl -n "$NS_APP" get secret insight-db-creds -o jsonpath="{.data.$1}" | base64 -d
}

for v in MDB_PW; do
  [ -n "${!v}" ] || {
    echo "ERROR: $v missing from $NS_APP/insight-db-creds — refusing to compose with empty password" >&2
    exit 1
  }
done
# The chart reads these keys by secretKeyRef (insight.clickhouse.serviceUserKeys).
# A missing key holds the database hook in CreateContainerConfigError until the
# Helm timeout, so the composer refuses it first.
SERVICE_KEYS=(clickhouse-presentation-password clickhouse-identity-password clickhouse-connectors-password clickhouse-reconcile-password)
if [ -n "$CORE_CONFIG_SECRET" ] && [ "$CORE_CONFIG_SECRET" != "null" ]; then
  SERVICE_KEYS+=(clickhouse-v3-password clickhouse-v3-reader-password)
fi
for key in "${SERVICE_KEYS[@]}"; do
  [ -n "$(read_creds_key "$key")" ] || {
    echo "ERROR: $key missing from $NS_APP/insight-db-creds. Seal it before the deploy: each service logs in to ClickHouse as its own user." >&2
    exit 1
  }
done

# Static, per-instance ingestion token. There is intentionally no token
# acquisition flow: operators seal it once and API clients receive it out of
# band. Environments pinned before insight-v3-core opt in by leaving
# insightV3Core.existingSecret unset.
#
# The Deployment takes the token by secretKeyRef, so it is read here only to
# fail the apply with a named Secret rather than a pod that never starts.
if [ -n "$CORE_CONFIG_SECRET" ] && [ "$CORE_CONFIG_SECRET" != "null" ]; then
  CORE_CH_PW=$(read_creds_key clickhouse-v3-password)
  CORE_CH_READER_PW=$(read_creds_key clickhouse-v3-reader-password)
  for v in CORE_CH_PW CORE_CH_READER_PW; do
    [ -n "${!v}" ] || {
      echo "ERROR: $v missing from $NS_APP/insight-db-creds. insight-v3-core does not start without its own ClickHouse users." >&2
      exit 1
    }
  done
  for _ in $(seq 1 30); do
    kubectl -n "$NS_APP" get secret insight-v3-core-token >/dev/null 2>&1 && break
    sleep 1
  done
  kubectl -n "$NS_APP" get secret insight-v3-core-token >/dev/null 2>&1 || {
    echo "ERROR: Secret $NS_APP/insight-v3-core-token not found; seal key token before deploying insight-v3-core" >&2
    exit 1
  }
  CORE_TOKEN=$(kubectl -n "$NS_APP" get secret insight-v3-core-token \
    -o jsonpath='{.data.token}' | base64 -d)
  [ -n "$CORE_TOKEN" ] || {
    echo "ERROR: $NS_APP/insight-v3-core-token.token is empty" >&2
    exit 1
  }
  unset CORE_TOKEN
fi

# Explaining a metric with an LLM. The same three plain keys and defaults as the
# chart's credentials.autoGenerate path. The pod reads the two sealed keys from
# analytics.aiAssist.credentialsSecret by secretKeyRef; this script only checks it.
AI_ASSIST_ENABLED=$(yq -r '.analytics.aiAssist.enabled // false' "$VALUES")
# yq's `//` also fires on false, so it cannot default a boolean that is true.
AI_ASSIST_ADMIN_ONLY=$(yq -r '.analytics.aiAssist.adminOnly' "$VALUES")
[ "$AI_ASSIST_ADMIN_ONLY" != "null" ] || AI_ASSIST_ADMIN_ONLY="true"
AI_ASSIST_MODEL=$(yq -r '.analytics.aiAssist.model // ""' "$VALUES")
[ -n "$AI_ASSIST_MODEL" ] || AI_ASSIST_MODEL="claude-sonnet-5"
AI_ASSIST_SECRET=$(yq -r '.analytics.aiAssist.credentialsSecret // ""' "$VALUES")
# Tenant UUID -> overrides of the install values (tenants[].settings), as the
# gear's JSON map with its key names. Empty ("{}") when no tenant sets one.
# settings.frontend goes to the authenticator host map, not to analytics.
ANALYTICS_TENANT_SETTINGS=$(yq -o=json -I=0 '[(.tenants // [])[] | select((.settings // {} | del(.frontend)) | length > 0) | {"key": .tenantId, "value": (.settings | del(.frontend) | (.. | select(tag == "!!map")) |= with_entries(.key |= (sub("^metricCatalog$"; "metric_catalog") | sub("^tenantMetricsEnabled$"; "tenant_metrics_enabled") | sub("^aiAssist$"; "ai_assist") | sub("^adminOnly$"; "admin_only"))))}] as $e | ($e | select(length > 0) | from_entries) // {}' "$VALUES")
ANALYTICS_TENANT_SETTINGS_YAML=${ANALYTICS_TENANT_SETTINGS//\'/\'\'}
# The install or one tenant turns AI assist on: analytics needs the keys.
AI_ASSIST_ANYWHERE=$(yq -r '[.analytics.aiAssist.enabled == true, ((.tenants // [])[] | .settings.aiAssist.enabled == true)] | any' "$VALUES")
for key in tokenEncryptionKey apiKey; do
  if [ -n "$(yq -r ".analytics.aiAssist.${key} // \"\"" "$VALUES")" ]; then
    echo "ERROR: analytics.aiAssist.${key} is set in $VALUES. Seal it in the Secret that analytics.aiAssist.credentialsSecret names." >&2
    exit 1
  fi
done
if [ "$AI_ASSIST_ANYWHERE" = "true" ]; then
  [ -n "$AI_ASSIST_SECRET" ] || {
    echo "ERROR: analytics.aiAssist.enabled or tenants[].settings.aiAssist.enabled is true in $VALUES, but analytics.aiAssist.credentialsSecret is empty. Set it to the sealed Secret, for example insight-ai-assist." >&2
    exit 1
  }
  for _ in $(seq 1 30); do
    kubectl -n "$NS_APP" get secret "$AI_ASSIST_SECRET" >/dev/null 2>&1 && break
    sleep 1
  done
  kubectl -n "$NS_APP" get secret "$AI_ASSIST_SECRET" >/dev/null 2>&1 || {
    echo "ERROR: Secret $NS_APP/$AI_ASSIST_SECRET not found. Add { name: $AI_ASSIST_SECRET, enabled: true } to secrets.services in the inventory, then run make seal." >&2
    exit 1
  }
  AI_ASSIST_TOKEN_KEY=$(kubectl -n "$NS_APP" get secret "$AI_ASSIST_SECRET" \
    -o jsonpath='{.data.token-encryption-key}' | base64 -d)
  [ -n "$AI_ASSIST_TOKEN_KEY" ] || {
    echo "ERROR: Secret $NS_APP/$AI_ASSIST_SECRET has no token-encryption-key. Seal one: openssl rand -base64 32." >&2
    exit 1
  }
  AI_ASSIST_TOKEN_KEY="${AI_ASSIST_TOKEN_KEY#"${AI_ASSIST_TOKEN_KEY%%[![:space:]]*}"}"
  AI_ASSIST_TOKEN_KEY="${AI_ASSIST_TOKEN_KEY%"${AI_ASSIST_TOKEN_KEY##*[![:space:]]}"}"
  # Padded standard base64 of exactly 32 bytes: the only form analytics accepts at boot.
  [[ "$AI_ASSIST_TOKEN_KEY" =~ ^[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$ ]] || {
    echo "ERROR: token-encryption-key in Secret $NS_APP/$AI_ASSIST_SECRET is not base64 of 32 bytes. Analytics refuses it at boot." >&2
    exit 1
  }
  unset AI_ASSIST_TOKEN_KEY
fi

# Redis password is optional in principle; compose the URL without auth
# if it's blank, matching the chart's helper logic.
if [ -n "$RD_PW" ]; then
  REDIS_URL="redis://:${RD_PW}@${RD_HOST}:${RD_PORT}"
else
  REDIS_URL="redis://${RD_HOST}:${RD_PORT}"
fi

# ── Compose + apply ──
# put_secret <name> reads the manifest from stdin; the YAML never lands on disk.
# It replaces the whole object instead of `kubectl apply`: apply does not delete
# a key dropped from stringData, so a removed config field stays in the live
# Secret and a deny_unknown_fields gear refuses to start.
put_secret() {
  local manifest
  manifest=$(cat)
  if kubectl -n "$NS_APP" get secret "$1" >/dev/null 2>&1; then
    printf '%s\n' "$manifest" | kubectl -n "$NS_APP" replace -f - >/dev/null
  else
    printf '%s\n' "$manifest" | kubectl -n "$NS_APP" create -f - >/dev/null
  fi
}

{
  cat <<EOF
apiVersion: v1
kind: Secret
metadata:
  name: insight-analytics-config
  namespace: $NS_APP
  annotations:
    # Tell helm to leave this Secret alone on upgrade/uninstall — the
    # chart no longer emits it (credentials.autoGenerate=false in gitops
    # mode), and this script owns its lifecycle. Without keep, helm
    # sees the Secret in the prior release's manifest, finds it absent
    # from the new release's manifest, and deletes it mid-upgrade —
    # causing analytics init container to fail with "Secret not
    # found" and the upgrade to time out + roll back.
    helm.sh/resource-policy: keep
type: Opaque
stringData:
  # gears-rust host config: leaf values override the mounted config YAML.
  # Prefix is APP__gears__analytics__config__ (toolkit Env::prefixed, gear
  # config key "analytics"). Note: no backticks in these heredoc comments --
  # the heredoc is unquoted (for \${..} expansion), so backticks would be
  # run as commands.
  APP__gears__analytics__config__database_url: "mysql://${MDB_USER}:${MDB_PW}@${MDB_HOST}:${MDB_PORT}/${MDB_DB}"
  APP__gears__analytics__config__clickhouse_url: "http://${CH_HOST}:${CH_PORT}"
  APP__gears__analytics__config__clickhouse_database: "${CH_DB}"
  APP__gears__analytics__config__identity_url: "${IDENTITY_URL}"
  APP__gears__analytics__config__ai_assist__enabled: "${AI_ASSIST_ENABLED}"
  APP__gears__analytics__config__ai_assist__admin_only: "${AI_ASSIST_ADMIN_ONLY}"
  APP__gears__analytics__config__ai_assist__model: "${AI_ASSIST_MODEL}"
  APP__gears__analytics__config__audit__brokers: "${AUDIT_BROKERS}"
  APP__gears__analytics__config__audit__retention_ms: "${AUDIT_RETENTION_MS}"
  APP__gears__analytics__config__audit__replication_factor: "${AUDIT_REPLICATION_FACTOR}"
EOF
  if [ "$ANALYTICS_TENANT_SETTINGS" != "{}" ]; then
    echo "  APP__gears__analytics__config__tenant_settings: '${ANALYTICS_TENANT_SETTINGS_YAML}'"
  fi
} | put_secret insight-analytics-config
echo "composed → $NS_APP/insight-analytics-config"

# The scoring credential is set only with insightV3Core.serviceKey.secret: a
# token endpoint without the mounted key stops the pod at start.
if [ -n "$CORE_CONFIG_SECRET" ] && [ "$CORE_CONFIG_SECRET" != "null" ]; then
  kubectl -n "$NS_APP" create secret generic "$CORE_CONFIG_SECRET" \
    --from-literal=APP__gears__insight_v3_core__config__clickhouse_url="http://${CH_HOST}:${CH_PORT}" \
    --from-literal=APP__gears__insight_v3_core__config__clickhouse_database="${CH_DB}" \
    --from-literal=APP__gears__insight_v3_core__config__clickhouse_user="insight_v3" \
    --from-literal=APP__gears__insight_v3_core__config__clickhouse_password="${CORE_CH_PW}" \
    --from-literal=APP__gears__insight_v3_core__config__clickhouse_cluster_mode="${CH_CLUSTER_MODE}" \
    --from-literal=APP__gears__insight_v3_core__config__clickhouse_cluster_name="${CH_CLUSTER_NAME}" \
    --from-literal=APP__gears__insight_v3_core__config__database_url="mysql://${MDB_USER}:${MDB_PW}@${MDB_HOST}:${MDB_PORT}/${CORE_DB}" \
    --from-literal=APP__gears__insight_v3_core__config__identity_url="${IDENTITY_URL}" \
    --from-literal=APP__gears__insight_v3_core__config__analytics_url="${ANALYTICS_URL}" \
    --from-literal=APP__gears__insight_v3_core__config__scoring_nightly__redis_url="redis://${RD_HOST}:${RD_PORT}" \
    ${RD_PW:+--from-literal=APP__gears__insight_v3_core__config__scoring_nightly__redis_password="${RD_PW}"} \
    --from-literal=APP__gears__insight_v3_core__config__clickhouse_query_user="${CORE_CH_READER}" \
    --from-literal=APP__gears__insight_v3_core__config__clickhouse_query_password="${CORE_CH_READER_PW}" \
    ${CORE_SERVICE_KEY_SECRET:+--from-literal=APP__gears__insight_v3_core__config__service_token_endpoint="${AUTH_TOKEN_AUD}"} \
    ${CORE_SERVICE_KEY_SECRET:+--from-literal=APP__gears__insight_v3_core__config__service_private_key_path="/keys/insight-v3.key.pem"} \
    ${CORE_SERVICE_KEY_SECRET:+--from-literal=APP__gears__insight_v3_core__config__tenant_id="${TENANT_ID}"} \
    --dry-run=client -o yaml \
    | kubectl annotate --local -f - helm.sh/resource-policy=keep -o yaml \
    | put_secret "$CORE_CONFIG_SECRET"
  echo "composed → $NS_APP/$CORE_CONFIG_SECRET"
fi

# `insight-authenticator-config` (NGINX_BFF): the authenticator's leaf config.
# The chart emits this only when autoGenerate=true; in gitops mode we compose it
# here. redis reuses insight-db-creds; gateway_issuer is the authn-tls FQDN; the
# idp.* come from authenticator.oidc.* and tenants in values.yaml. The signing
# keys are a SEPARATE sealed Secret (insight-authenticator-signing-keys).
{
  cat <<EOF
apiVersion: v1
kind: Secret
metadata:
  name: insight-authenticator-config
  namespace: $NS_APP
  annotations:
    helm.sh/resource-policy: keep   # see analytics-config rationale above
type: Opaque
stringData:
  APP__gears__authenticator__config__redis_url: "${REDIS_URL}"
  APP__gears__authenticator__config__database_url: "mysql://${MDB_USER}:${MDB_PW}@${MDB_HOST}:${MDB_PORT}/${AUTHENTICATOR_DB}"
  APP__gears__authenticator__config__identity_url: "${AUTHENTICATOR_IDENTITY_URL}"
  APP__gears__authenticator__config__gateway_issuer: "${GATEWAY_ISSUER}"
  APP__gears__authenticator__config__idp__client_id: "${AUTH_CLIENT_ID}"
  APP__gears__authenticator__config__idp__client_secret: "${AUTH_CLIENT_SECRET}"
  APP__gears__authenticator__config__idp__provision_on_login: "${AUTH_PROVISION_ON_LOGIN}"
  APP__gears__authenticator__config__oidc_scopes: "${AUTH_SCOPES}"
  APP__gears__authenticator__config__service_tokens__audience: "${AUTH_TOKEN_AUD}"
  APP__gears__authenticator__config__override_enabled: "${AUTH_OVERRIDE_ENABLED}"
  APP__gears__authenticator__config__token_login_enabled: "${AUTH_TOKEN_LOGIN_ENABLED}"
  APP__gears__authenticator__config__audit__brokers: "${AUDIT_BROKERS}"
  APP__gears__authenticator__config__audit__retention_ms: "${AUDIT_RETENTION_MS}"
  APP__gears__authenticator__config__audit__replication_factor: "${AUDIT_REPLICATION_FACTOR}"
EOF
  # The resolution mode, emitted ONLY when it is not the gear's own default.
  #
  # The chart pin is per-environment (inventory.yaml `chartVersion`) while this
  # script always runs from the working tree, and `deploy-app` composes the
  # Secret BEFORE helm upgrades the release. An authenticator image that
  # predates the field rejects the whole config (`deny_unknown_fields`) and
  # CrashLoops with auth always on, so writing the key unconditionally would
  # take an environment down at its next deploy purely for having pulled this
  # repo. `external_id` is the gear's own default, so omitting it in that mode
  # is behaviourally identical; an environment that asks for `email`
  # necessarily runs a pin that understands the key.
  if [ "$AUTH_RESOLVE_BY" = "email" ]; then
    echo "  APP__gears__authenticator__config__idp__resolve_by: \"email\""
  fi
  # An empty map is the gear's own default. The email mode sets neither.
  if [ "$AUTH_RESOLVE_BY" = "external_id" ] && [ "$AUTH_BROKERED_IDPS" != "{}" ]; then
    echo "  APP__gears__authenticator__config__idp__brokered_idps: '${AUTH_BROKERED_IDPS_YAML}'"
  fi
  if [ "$AUTH_RESOLVE_BY" = "external_id" ] && [ "$AUTH_LOCAL_LOGIN" != "{}" ]; then
    echo "  APP__gears__authenticator__config__idp__local_login: '${AUTH_LOCAL_LOGIN_YAML}'"
  fi
} | put_secret insight-authenticator-config
echo "composed → $NS_APP/insight-authenticator-config"

# `insight-identity-resolution-config` carries the identity-resolution
# service's leaf config (gears-rust env-override convention, like analytics).
# It points at the MariaDB identity database the service owns and migrates,
# and reads ClickHouse over the HTTP protocol (8123) via the shared
# insight-clickhouse client.
{
  cat <<EOF
apiVersion: v1
kind: Secret
metadata:
  name: insight-identity-resolution-config
  namespace: $NS_APP
  annotations:
    helm.sh/resource-policy: keep   # see analytics-config rationale above
type: Opaque
stringData:
  APP__gears__identity_resolution__config__database_url: "mysql://${MDB_USER}:${MDB_PW}@${MDB_HOST}:${MDB_PORT}/${IDENTITY_RESOLUTION_DB}"
  APP__gears__identity_resolution__config__clickhouse_url: "http://${CH_HOST}:${CH_PORT}"
  APP__gears__identity_resolution__config__clickhouse_database: "${CH_DB}"
  APP__gears__identity_resolution__config__clickhouse_cluster_mode: "${CH_CLUSTER_MODE}"
  APP__gears__identity_resolution__config__clickhouse_cluster_name: "${CH_CLUSTER_NAME}"
  APP__gears__identity_resolution__config__audit__brokers: "${AUDIT_BROKERS}"
  APP__gears__identity_resolution__config__audit__retention_ms: "${AUDIT_RETENTION_MS}"
  APP__gears__identity_resolution__config__audit__replication_factor: "${AUDIT_REPLICATION_FACTOR}"
EOF
  echo "  APP__gears__identity_resolution__config__tenant_default_id: \"${TENANT_ID}\""
} | put_secret insight-identity-resolution-config
echo "composed → $NS_APP/insight-identity-resolution-config"

# Don't echo any of the passwords; clear the shell env explicitly.
unset MDB_PW RD_PW REDIS_URL CORE_TOKEN CORE_CH_PW CORE_CH_READER_PW
