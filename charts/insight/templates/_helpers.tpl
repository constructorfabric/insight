{{/*
==============================================================================
 Umbrella helpers
==============================================================================
Central place for release/component names (DRY) and service-reference
resolution. L2 infra (ClickHouse/MariaDB/Redis/Redpanda) is always
external — deployed out-of-chart at L2 — so each dep's `host`/`brokers`
field MUST be supplied; the helpers `required`-fail when it is empty.

Every fail-fast check lives in `insight.validate` at the bottom.
==============================================================================
*/}}

{{- define "insight.fullname" -}}
{{- default .Release.Name .Values.fullnameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "insight.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
app.kubernetes.io/name: {{ .Chart.Name }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
app.kubernetes.io/part-of: insight
{{- end -}}

{{/*
==============================================================================
 SERVICE RESOLUTION
==============================================================================
Contract per dep (all infra is external — out-of-chart L2):
  - `<dep>.host` — required (the helper `required`-fails when empty).
  - `<dep>.port` — required (has a value in values.yaml default).
  - `<dep>.url`  — composed "<scheme>://<host>:<port>" via helpers below.
  - `<dep>.fqdn` — the operator-supplied host verbatim.
==============================================================================
*/}}

{{/* ---------- ClickHouse ---------- *
     `host` resolution is fail-fast at the helper level (defense-in-depth):
     CH is external (out-of-chart L2), so `.host` MUST be supplied; we
     `required`-fail right here so any consumer that resolves the host
     before the validator template renders still gets a readable error
     rather than an empty/stale value. */}}
{{- define "insight.clickhouse.host" -}}
{{- required "clickhouse.host is required" .Values.clickhouse.host -}}
{{- end -}}

{{- define "insight.clickhouse.port" -}}
{{- required "clickhouse.port is required" .Values.clickhouse.port -}}
{{- end -}}

{{/* External CH: the FQDN is the operator-supplied host verbatim. */}}
{{- define "insight.clickhouse.fqdn" -}}
{{ include "insight.clickhouse.host" . }}
{{- end -}}

{{- define "insight.clickhouse.url" -}}
{{ include "insight.clickhouse.protocol" . }}://{{ include "insight.clickhouse.host" . }}:{{ include "insight.clickhouse.port" . }}
{{- end -}}

{{- define "insight.clickhouse.database" -}}
{{- required "clickhouse.database is required" .Values.clickhouse.database -}}
{{- end -}}

{{- define "insight.clickhouse.destinationDatabase" -}}
{{- if .Values.ingestion.reconcile.destinationDatabase -}}
{{- .Values.ingestion.reconcile.destinationDatabase -}}
{{- else if .Values.clickhouse.clusterMode -}}
default
{{- else -}}
{{- include "insight.clickhouse.database" . -}}
{{- end -}}
{{- end -}}

{{/* Wire protocol (http|https) for the Bronze ClickHouse destination.
     Defaults to plain HTTP (matching the http:// in insight.clickhouse.url
     above); override clickhouse.protocol for a TLS CH. */}}
{{- define "insight.clickhouse.protocol" -}}
{{- default "http" .Values.clickhouse.protocol -}}
{{- end -}}

{{/* Topology of the target ClickHouse (epic #2010). One pair of values tells
     every creator in this release which DDL to emit: `clusterMode` turns on
     the `Replicated` database and `Replicated*` table engines, `clusterName`
     is the cluster the creators that carry an `ON CLUSTER <name>` clause name
     (the CREATE DATABASEs, the bronze heals, the destination); dbt and the
     Rust services read it and emit none. The two travel together — see
     requireNamedCluster below. Defaults render "false" and "", which is
     standalone DDL. */}}
{{- define "insight.clickhouse.clusterMode" -}}
{{- include "insight.clickhouse.requireNamedCluster" . -}}
{{- .Values.clickhouse.clusterMode | default false -}}
{{- end -}}

{{- define "insight.clickhouse.clusterName" -}}
{{- include "insight.clickhouse.requireNamedCluster" . -}}
{{- default "" .Values.clickhouse.clusterName -}}
{{- end -}}

{{/* Refuses the half-configured topology at render time, before anything in
     the release has created a relation: replicated engines whose DDL reaches
     only the node that answered the connection leave the other replicas
     without the table, which is the failure clusterMode exists to prevent.
     Checked here first: every creator downstream is handed the pair by this
     chart, and the ones that interpolate the name re-check it at run time.
     The name is an identifier every creator interpolates into DDL unquoted,
     the way dbt-clickhouse renders its own `cluster:` key, so what is accepted
     here is a bare ClickHouse identifier: a name carrying `-` or `.` parses
     only in quotes, and would be a syntax error in every statement it reached. */}}
{{- define "insight.clickhouse.requireNamedCluster" -}}
{{- if .Values.clickhouse.clusterMode -}}
{{- if not (regexMatch "^[A-Za-z_][A-Za-z0-9_]*$" (trim (default "" .Values.clickhouse.clusterName))) -}}
{{- fail (printf "clickhouse.clusterMode is true, so clickhouse.clusterName must name the cluster its DDL reaches, as a bare ClickHouse identifier — letters, digits and '_', starting with a letter or '_'. Got %q" .Values.clickhouse.clusterName) -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "insight.clickhouse.syncPasswordNeedsBootstrap" -}}
{{- $ref := .Values.clickhouse.syncUser.passwordSecret -}}
{{- if and .Values.credentials.autoGenerate .Values.clickhouse.provisionAccess (eq $ref.name "insight-db-creds") (eq $ref.key "clickhouse-sync-password") -}}
  {{- $secret := lookup "v1" "Secret" .Release.Namespace $ref.name -}}
  {{- if or (not $secret) (and (eq (dig "metadata" "labels" "app.kubernetes.io/managed-by" "" $secret) "Helm") (not (index ($secret.data | default dict) $ref.key | default "" | b64dec))) -}}
true
  {{- end -}}
{{- end -}}
{{- end -}}

{{/* The Secret keys of the ClickHouse users the services run as, one per
     service (bootstrap-db/provision-service-users.sh). Each Secret key maps
     to the CLICKHOUSE_<NAME>_PASSWORD variable of create-databases.sh. */}}
{{- define "insight.clickhouse.serviceUserKeys" -}}
{{- $keys := list "clickhouse-presentation-password" "clickhouse-connectors-password" "clickhouse-identity-password" "clickhouse-reconcile-password" -}}
{{- if (((.Values.global).insightV3Core).deploy) -}}
{{- $keys = concat $keys (list "clickhouse-v3-password" "clickhouse-v3-reader-password") -}}
{{- end -}}
{{- toJson $keys -}}
{{- end -}}

{{- define "insight.clickhouse.serviceUsersBootstrapSecret" -}}
{{- printf "%s-clickhouse-service-users" (include "insight.fullname" .) -}}
{{- end -}}

{{- define "insight.clickhouse.servicePasswordEnv" -}}
{{- printf "%s_PASSWORD" (trimSuffix "-password" . | upper | replace "-" "_") -}}
{{- end -}}

{{/* The environment a toolbox Job needs to issue ClickHouse DDL: the
     connection, the topology, and the password of every grant-less user
     create-databases.sh provisions. Shared by the two Jobs that run it — the
     pre-install `clickhouse-databases` Hook and the post-install
     `clickhouse-migrate` Hook, which reaches it through apply-ch-migrations.sh
     — so neither can drift into provisioning a different set of users. */}}
{{- define "insight.clickhouse.ddlEnv" -}}
{{- $bootstrap := .bootstrap }}
{{- with .root }}
# CLICKHOUSE_URL selects the HTTP backend in lib/ch-exec.sh.
- name: CLICKHOUSE_URL
  value: {{ include "insight.clickhouse.url" . | quote }}
- name: CLICKHOUSE_DATABASE
  value: {{ include "insight.clickhouse.database" . | quote }}
# Topology of the target ClickHouse (epic #2010) — what the DDL emitted here
# must be shaped for. Defaults render "false" / "", which is standalone.
- name: CLICKHOUSE_CLUSTER_MODE
  value: {{ include "insight.clickhouse.clusterMode" . | quote }}
- name: CLICKHOUSE_CLUSTER_NAME
  value: {{ include "insight.clickhouse.clusterName" . | quote }}
# Whether the script provisions the roles and grant-less users below at all;
# false leaves them to the operator.
- name: CLICKHOUSE_PROVISION_ACCESS
  value: {{ .Values.clickhouse.provisionAccess | quote }}
{{- if and (((.Values.clickhouse).tenantQuota).enabled) (not .Values.clickhouse.provisionAccess) }}
{{- fail "clickhouse.tenantQuota.enabled needs clickhouse.provisionAccess: the quota is provisioned with the service users" }}
{{- end }}
- name: CLICKHOUSE_USER
  value: {{ required "clickhouse.username is required" .Values.clickhouse.username | quote }}
- name: CLICKHOUSE_PASSWORD
  valueFrom:
    secretKeyRef:
      name: {{ required "clickhouse.passwordSecret.name is required" .Values.clickhouse.passwordSecret.name | quote }}
      key:  {{ required "clickhouse.passwordSecret.key is required"  .Values.clickhouse.passwordSecret.key  | quote }}
{{- if .Values.clickhouse.provisionAccess }}
{{- $serviceSecret := $.serviceSecret | default (default "insight-db-creds" .Values.clickhouse.passwordSecret.name) }}
{{- range $key := include "insight.clickhouse.serviceUserKeys" . | fromJsonArray }}
- name: {{ include "insight.clickhouse.servicePasswordEnv" $key }}
  valueFrom:
    secretKeyRef:
      name: {{ $serviceSecret | quote }}
      key: {{ $key | quote }}
{{- end }}
{{- with .Values.clickhouse.tenantQuota }}
{{- $quota := . }}
{{- if not (kindIs "bool" .enabled) }}
{{- fail "clickhouse.tenantQuota.enabled must be true or false" }}
{{- end }}
- name: CLICKHOUSE_TENANT_QUOTA_ENABLED
  value: {{ .enabled | quote }}
- name: CLICKHOUSE_TENANT_QUOTA_INTERVAL_SECS
  value: {{ .intervalSecs | default 60 | int64 | quote }}
{{- range $key, $env := dict "maxQueries" "QUERIES" "maxQuerySelects" "QUERY_SELECTS" "maxResultRows" "RESULT_ROWS" "maxReadRows" "READ_ROWS" "maxReadBytes" "READ_BYTES" "maxExecutionTimeSecs" "EXECUTION_TIME_SECS" }}
{{- $limit := index $quota $key }}
{{- if not (or (kindIs "invalid" $limit) (eq (toString $limit) "")) }}
- name: CLICKHOUSE_TENANT_QUOTA_MAX_{{ $env }}
  value: {{ $limit | int64 | quote }}
{{- end }}
{{- end }}
{{- end }}
- name: CLICKHOUSE_SYNC_USER
  value: {{ include "insight.clickhouse.syncUser" . | quote }}
- name: CLICKHOUSE_DESTINATION_DATABASE
  value: {{ include "insight.clickhouse.destinationDatabase" . | quote }}
- name: CLICKHOUSE_SYNC_PASSWORD
  valueFrom:
    secretKeyRef:
      {{- $ref := .Values.clickhouse.syncUser.passwordSecret }}
      {{- if $bootstrap }}
      name: {{ include "insight.fullname" . }}-clickhouse-sync-bootstrap
      key: password
      {{- else }}
      name: {{ $ref.name | quote }}
      key: {{ $ref.key | quote }}
      {{- end }}
      optional: true
{{- with .Values.clickhouse.syncUser.totalMemoryBytes }}
- name: CLICKHOUSE_SYNC_TOTAL_MEMORY_BYTES
  value: {{ int64 . | quote }}
{{- end }}
{{- with .Values.clickhouse.syncUser.queryMemoryBytes }}
- name: CLICKHOUSE_SYNC_QUERY_MEMORY_BYTES
  value: {{ int64 . | quote }}
{{- end }}
{{- end }}
- name: MCP_ENABLED
  value: {{ .Values.global.mcp.enabled | quote }}
- name: SQL_API_ENABLED
  value: {{ .Values.global.sqlApi.enabled | quote }}
# Whether the custom assistant's ClickHouse reader is provisioned at all. Its
# role holds SELECT on every table, so it follows the service (#3558).
- name: INSIGHT_V3_CORE_ENABLED
  value: {{ (((.Values.global).insightV3Core).deploy) | default false | quote }}
# A failed upgrade rolls back to the old pods, so access of a disabled
# insight-v3-core goes only after the upgrade: in the post-upgrade Job, or here
# when no such Job runs.
- name: CLICKHOUSE_STRIP_DISABLED_ACCESS
  value: {{ or (not $.preUpgrade) (not (and .Values.clickhouse.runMigrations .Values.ingestion.toolboxImage)) | quote }}
{{- if or .Values.global.mcp.enabled .Values.global.sqlApi.enabled }}
- name: CLICKHOUSE_MCP_PASSWORD
  valueFrom:
    secretKeyRef:
      name: {{ required "analytics.mcp.credentialsSecret is required when MCP is enabled" .Values.analytics.mcp.credentialsSecret | quote }}
      key: {{ required "analytics.mcp.clickhousePasswordKey is required when MCP is enabled" .Values.analytics.mcp.clickhousePasswordKey | quote }}
{{- end }}
{{- if (((.Values.global).insightV3Core).deploy) }}
- name: CLICKHOUSE_V3_READER_USER
  value: {{ required "insightV3Core.clickhouseReaderUsername is required" .Values.insightV3Core.clickhouseReaderUsername | quote }}
{{- end }}
# Grant-less SELECT-only `grafana` user's password (#2888), shared
# with the Grafana datasource secret in insight-infra. Optional:
# unset -> the script provisions the role only.
- name: CLICKHOUSE_GRAFANA_PASSWORD
  valueFrom:
    secretKeyRef:
      name: {{ default "insight-db-creds" .Values.clickhouse.passwordSecret.name | quote }}
      key:  "clickhouse-grafana-password"
      optional: true
{{- end -}}
{{- end -}}

{{/* ---------- MariaDB (external) ---------- */}}
{{- define "insight.mariadb.host" -}}
{{- required "mariadb.host is required" .Values.mariadb.host -}}
{{- end -}}

{{- define "insight.mariadb.port" -}}
{{- required "mariadb.port is required" .Values.mariadb.port -}}
{{- end -}}

{{- define "insight.mariadb.database" -}}
{{- required "mariadb.database is required" .Values.mariadb.database -}}
{{- end -}}

{{/* ---------- Redis (external) ---------- */}}
{{- define "insight.redis.host" -}}
{{- required "redis.host is required" .Values.redis.host -}}
{{- end -}}

{{- define "insight.redis.port" -}}
{{- required "redis.port is required" .Values.redis.port -}}
{{- end -}}

{{- define "insight.redis.url" -}}
redis://{{ include "insight.redis.host" . }}:{{ include "insight.redis.port" . }}
{{- end -}}

{{/* ---------- Redpanda (external) ----------
     The external Redpanda cluster's bootstrap brokers, as a single
     comma-separated host:port string (in-cluster clients use the
     internal listener, conventionally :9093).
*/}}
{{- define "insight.redpanda.brokers" -}}
{{- required "redpanda.brokers is required" .Values.redpanda.brokers -}}
{{- end -}}

{{- define "insight.clickhouse.syncUser" -}}
{{- required "clickhouse.syncUser.username is required" .Values.clickhouse.syncUser.username -}}
{{- end -}}

{{- define "insight.clickhouse.syncPasswordRef" -}}
valueFrom:
  secretKeyRef:
    name: {{ required "clickhouse.syncUser.passwordSecret.name is required" .Values.clickhouse.syncUser.passwordSecret.name | quote }}
    key: {{ required "clickhouse.syncUser.passwordSecret.key is required" .Values.clickhouse.syncUser.passwordSecret.key | quote }}
{{- end -}}

{{/*
==============================================================================
 AIRBYTE (separate release; airbyte.namespace="" = same namespace as the app)
==============================================================================
*/}}
{{- define "insight.airbyte.namespace" -}}
{{- default .Release.Namespace .Values.airbyte.namespace -}}
{{- end -}}

{{- define "insight.airbyteCapacity.namespaces" -}}
{{- $airbyte := include "insight.airbyte.namespace" . -}}
{{- $namespaces := .Values.ingestion.airbyteSync.capacityCheck.podNamespaces | default (list .Release.Namespace $airbyte) | uniq -}}
{{- if not (has $airbyte $namespaces) -}}
{{- fail "ingestion.airbyteSync.capacityCheck.podNamespaces must include the Airbyte namespace." -}}
{{- end -}}
{{- join "," $namespaces -}}
{{- end -}}

{{- define "insight.airbyte.url" -}}
{{- if .Values.airbyte.apiUrl -}}
{{- .Values.airbyte.apiUrl -}}
{{- else -}}
http://{{ .Values.airbyte.releaseName }}-airbyte-server-svc.{{ include "insight.airbyte.namespace" . }}.svc.cluster.local:8001
{{- end -}}
{{- end -}}

{{/*
==============================================================================
 TENANT
==============================================================================
insight.tenantId is the install's one tenant, a lowercase UUID read from
authenticator.oidc.defaultTenantId only. Every consumer takes it from here, and
a key that used to carry a copy of it fails the render instead of being ignored.
*/}}
{{- define "insight.tenantId" -}}
{{- $removed := dict
      "global.tenantDefaultId" (((.Values.global | default dict).tenantDefaultId) | default "")
      "ingestion.reconcile.tenantId" ((((.Values.ingestion | default dict).reconcile | default dict).tenantId) | default "")
      "identityResolution.seed.tenantDefaultId" ((((.Values.identityResolution | default dict).seed | default dict).tenantDefaultId) | default "") -}}
{{- range $key := keys $removed | sortAlpha -}}
{{- if get $removed $key -}}
{{- fail (printf "%s is removed: the tenant is set once, in authenticator.oidc.defaultTenantId, as a lowercase UUID. Move the value there and delete %s." $key $key) -}}
{{- end -}}
{{- end -}}
{{- $tenant := ((((.Values.authenticator | default dict).oidc | default dict).defaultTenantId) | default "") -}}
{{- if not $tenant -}}
{{- fail "authenticator.oidc.defaultTenantId is required: the install's tenant as a lowercase UUID, the same value the IdP stamps as the tenant_id claim. Data, identity, sign-in and authorization all key on it." -}}
{{- end -}}
{{- if not (regexMatch "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$" $tenant) -}}
{{- fail (printf "authenticator.oidc.defaultTenantId must be a lowercase UUID, got %q." $tenant) -}}
{{- end -}}
{{- $tenant -}}
{{- end -}}

{{/*
insight.knownTenants is a JSON list of every tenant of the install: the install
tenant and each tenants[].tenantId, sorted and without repeats. A data-quality
run writes a finding for each of them, so each per-tenant alert can resolve.
*/}}
{{- define "insight.knownTenants" -}}
{{- $ids := list (include "insight.tenantId" .) -}}
{{- range $t := include "insight.tenants" . | fromYamlArray -}}
{{- $ids = append $ids $t.tenantId -}}
{{- end -}}
{{- $ids | uniq | sortAlpha | toJson -}}
{{- end -}}

{{/*
==============================================================================
 APP SERVICE HOSTS
==============================================================================
App services are mandatory umbrella components — no deploy flag.
*/}}
{{- define "insight.gateway.host"             -}}{{- printf "%s-gateway"              .Release.Name -}}{{- end -}}
{{- define "insight.authenticator.host"       -}}{{- printf "%s-authenticator"        .Release.Name -}}{{- end -}}
{{- define "insight.analytics.host"           -}}{{- printf "%s-analytics"            .Release.Name -}}{{- end -}}
{{- define "insight.identityResolution.host"  -}}{{- printf "%s-identity-resolution"  .Release.Name -}}{{- end -}}
{{- define "insight.frontend.host"            -}}{{- printf "%s-frontend"             .Release.Name -}}{{- end -}}

{{/*
==============================================================================
 VALIDATORS
==============================================================================
Fail-fast checks that run at helm template / install time.
Invoked from NOTES.txt so they fire on every install.
==============================================================================
*/}}
{{- define "insight.validate" -}}
  {{- include "insight.validateTenantRoutes" . -}}
  {{- /* GitOps + autoGenerate guard.
         Under ArgoCD/Flux, charts are rendered with `helm template` where
         Helm's `lookup` always returns nil. Combined with `autoGenerate=true`,
         this would regenerate `randAlphaNum 24` on every reconcile and rotate
         every DB password silently. There is no reliable in-chart way to
         detect the rendering tool, so we require the operator to declare
         the deployment mode explicitly and refuse the unsafe combination.
         Default is `helm` (imperative install); GitOps overlays MUST set
         `deploymentMode: gitops` AND `autoGenerate: false` together. */ -}}
  {{- $creds := default dict .Values.credentials -}}
  {{- $mode  := default "helm" $creds.deploymentMode -}}
  {{- if not (has $mode (list "helm" "gitops")) -}}
    {{- fail (printf "credentials.deploymentMode=%q is invalid; expected one of: helm, gitops" $mode) -}}
  {{- end -}}
  {{- if and (eq $mode "gitops") $creds.autoGenerate -}}
    {{- fail "credentials.deploymentMode=gitops is incompatible with credentials.autoGenerate=true. ArgoCD renders via `helm template` where `lookup` returns nil — auto-gen would rotate every DB password on each sync. Set credentials.autoGenerate: false and pre-create `insight-db-creds` (ExternalSecrets / sealed-secrets / SOPS)." -}}
  {{- end -}}

  {{- /* Auth is ALWAYS on (NGINX_BFF EPIC #1583 — no auth_disabled path).
         Every request enters through the nginx `gateway`, which runs
         auth_request against the `authenticator`; the authenticator's OIDC
         upstream + browser callback are REQUIRED. Defensive `default dict`
         guards against override files that strip the whole authenticator
         block (a nil-map deref would mask the fail with a cryptic error).
         The leaf values are also `required` in templates/secrets.yaml; this
         is the earlier, friendlier message. */ -}}
  {{- $auth := default dict .Values.authenticator -}}
  {{- $aoidc := default dict $auth.oidc -}}
  {{- if and (not (include "insight.tenants" . | fromYamlArray)) (or (not $aoidc.issuerUrl) (not $aoidc.redirectUri)) -}}
    {{- fail "authenticator.oidc: issuerUrl (the IdP) and redirectUri (the browser callback) are REQUIRED — auth is always on (no auth_disabled). Point issuerUrl at the broker realm of the bundled Keycloak, for example https://<host>/kc/realms/<realm of the tenant>." -}}
  {{- end -}}

  {{- /* INVARIANT: the authenticator refuses a token without a tenant_id claim, and only the broker realm's IdP mappers stamp it. */ -}}
  {{- if not (and (default dict .Values.keycloak).deploy (default dict .Values.keycloakConfig).enabled) -}}
    {{- fail "keycloak.deploy and keycloakConfig.enabled must both be true: the bundled Keycloak broker is the only sign-in path. Each identity provider registration in the broker realm stamps the tenant_id claim from authenticator.oidc.defaultTenantId. A token straight from an upstream identity provider has no tenant_id, and the authenticator refuses it. See deploy/HELM_DEPLOY.md." -}}
  {{- end -}}
  {{- if hasKey $aoidc "tenantClaim" -}}
    {{- fail "authenticator.oidc.tenantClaim is removed: the broker realm always stamps the tenant_id claim, and the authenticator reads only that claim. Delete the key." -}}
  {{- end -}}

  {{- /* The authenticator's login-bootstrap resolve
         (GET /internal/persons/by-external-id / by-email-override) exists on
         identity-resolution only (constructorfabric/insight#1960). Refuse to
         render a config that would point it at a service that was never
         deployed. */ -}}
  {{- if not (default dict .Values.identityResolution).deploy -}}
    {{- fail "identityResolution.deploy must be true — the authenticator's login-bootstrap resolve only exists on identity-resolution (constructorfabric/insight#1960)." -}}
  {{- end -}}
  {{- /* sourceType scopes the external-id resolve, so it is required only in
         that mode. The email mode resolves against the roster instead and
         reads neither knob — demanding one there would make an install name a
         source_type its login never asks about. */ -}}
  {{- $resolveBy := $aoidc.resolveBy | default "external_id" -}}
  {{- if not (has $resolveBy (list "external_id" "email")) -}}
    {{- fail (printf "authenticator.oidc.resolveBy must be \"external_id\" or \"email\", got %q" $resolveBy) -}}
  {{- end -}}
  {{- $brokeredIdps := include "insight.brokeredIdps" . | fromJson -}}
  {{- if and (eq $resolveBy "external_id") (not $aoidc.sourceType) (not $brokeredIdps) -}}
    {{- fail "authenticator.oidc.sourceType is required — the identity-resolution source_type (e.g. \"ms-entra\") the login-bootstrap resolve is scoped to. Set sourceType and externalIdClaim on each identity provider in `tenants` instead for one source type per brokered IdP, or authenticator.oidc.resolveBy=email if this IdP has no connector of its own and logins should resolve against the roster's addresses." -}}
  {{- end -}}
  {{- if $brokeredIdps -}}
    {{- if ne $resolveBy "external_id" -}}
      {{- fail "tenants: an identity provider with sourceType cannot be used with authenticator.oidc.resolveBy=email — an email login reads no source type." -}}
    {{- end -}}
    {{- if $aoidc.sourceType -}}
      {{- fail "authenticator.oidc.sourceType must be empty when an identity provider in `tenants` sets sourceType — each brokered IdP names its own source type." -}}
    {{- end -}}
  {{- end -}}
  {{- if eq $resolveBy "email" -}}
    {{- if not (default dict .Values.identityResolution).rosterSourceType -}}
      {{- fail "authenticator.oidc.resolveBy=email requires identityResolution.rosterSourceType — the email lookup is confined to the roster, and identity refuses it with no roster declared rather than matching an address any source happened to state. Every sign-in would be denied." -}}
    {{- end -}}
    {{- /* Minting needs the source-native id the roster observed, and an
           address is not one: no login provisions in this mode. The gear
           refuses the pair at boot; say so at render, where it is cheap. */ -}}
    {{- if $aoidc.provisionOnLogin -}}
      {{- fail "authenticator.oidc.provisionOnLogin cannot be used with resolveBy=email — minting needs the source-native id the roster observed, so no login provisions in this mode. Leave it false, or resolve by external_id." -}}
    {{- end -}}
  {{- end -}}

  {{- /* External hosts (L2 infra is out-of-chart → consumer must supply
         host/brokers): the helper templates `insight.<dep>.host` and
         `insight.redpanda.brokers` already `required`-fail when empty, so
         any template that resolves the host before this validator runs
         gets a readable error. */ -}}

  {{- /* Passwords live in Secrets — never inline. Validate that the
         passwordSecret reference is present; the actual Secret may be
         auto-generated by the umbrella (credentials.autoGenerate=true),
         mirrored from a platform operator, or pre-created by the user. */ -}}
  {{- range $dep := list "clickhouse" "mariadb" "redis" -}}
    {{- $cfg := index $.Values $dep -}}
    {{- if not $cfg.passwordSecret.name -}}
      {{- fail (printf "%s.passwordSecret.name is required" $dep) -}}
    {{- end -}}
    {{- if not $cfg.passwordSecret.key -}}
      {{- fail (printf "%s.passwordSecret.key is required" $dep) -}}
    {{- end -}}
  {{- end -}}

  {{- /* BYO password hygiene. The MariaDB and Redis passwords are
         interpolated raw into DSNs (`mysql://insight:PASS@host:3306/db`,
         `redis://:PASS@host:6379`). Any of `@ : / ? # %` in PASS would
         silently break URL parsing — clients see a different host or a
         truncated password and fail at runtime, NOT at install. Auto-
         generated values come from `randAlphaNum` and are always safe;
         this check only fires when a pre-existing `insight-db-creds`
         Secret is found via `lookup` (BYO / Constructor Platform path).
         `helm template` returns nil from `lookup`, so the check is a
         no-op during local rendering. */ -}}
  {{- $dbSec := lookup "v1" "Secret" $.Release.Namespace "insight-db-creds" -}}
  {{- if $dbSec -}}
    {{- range $k := list "clickhouse-password" "mariadb-password" "mariadb-root-password" "redis-password" -}}
      {{- $raw := index $dbSec.data $k -}}
      {{- if $raw -}}
        {{- $val := $raw | b64dec -}}
        {{- if regexMatch "[@:/?#%]" $val -}}
          {{- fail (printf "insight-db-creds.%s contains a URL-reserved character ( @ : / ? # %% ). These silently corrupt the embedded DSN — clients parse the password at the first reserved char and fail at runtime, not at install. Use a password from [A-Za-z0-9._~-] only, or delete the Secret to let the umbrella auto-generate a safe one." $k) -}}
        {{- end -}}
      {{- end -}}
    {{- end -}}
  {{- end -}}
{{- end -}}

{{- define "insight.connectorSchedulesUsername" -}}
{{- $name := .Values.global.connectorSchedules.database.username -}}
{{- if not $name -}}
{{- $name = printf "insight_schedule_%s" (dig "connectors" "databaseName" "connectors" .Values.AsMap) -}}
{{- if gt (len $name) 80 -}}
{{- $name = printf "%s_%s" (trunc 67 $name) (trunc 12 (sha256sum $name)) -}}
{{- end -}}
{{- end -}}
{{- if not (regexMatch "^[a-zA-Z0-9_]{1,80}$" $name) -}}
{{- fail "global.connectorSchedules.database.username must contain 1 to 80 letters, digits or underscores" -}}
{{- end -}}
{{- $name -}}
{{- end -}}

{{- define "insight.connectorSchedulesEnv" -}}
- name: CONNECTOR_SCHEDULES_DB_HOST
  value: {{ include "insight.mariadb.host" . | quote }}
- name: CONNECTOR_SCHEDULES_DB_PORT
  value: {{ include "insight.mariadb.port" . | quote }}
- name: CONNECTOR_SCHEDULES_DB_NAME
  value: {{ dig "connectors" "databaseName" "connectors" .Values.AsMap | quote }}
{{- range $env, $key := dict "USER" .Values.global.connectorSchedules.database.userKey "PASSWORD" .Values.global.connectorSchedules.database.passwordKey }}
- name: CONNECTOR_SCHEDULES_DB_{{ $env }}
  valueFrom:
    secretKeyRef:
      name: {{ $.Values.global.connectorSchedules.database.secretName | quote }}
      key: {{ $key | quote }}
{{- end }}
{{- end -}}

