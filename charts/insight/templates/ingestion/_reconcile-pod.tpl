{{- /* The pod of every reconcile run: the scheduled tick and the run for one
       instance. One definition, so their image, environment and account
       cannot differ. */}}
{{- define "insight.reconcileWorkflowSpec" -}}
{{- $root := .root -}}
# Loki labels every line of the pods with this tenant (#4392).
podMetadata:
  labels:
    insight.cyberfabric.com/tenant: {{ include "insight.tenantId" $root | quote }}
securityContext:
  seccompProfile:
    type: RuntimeDefault
serviceAccountName: {{ include "insight.fullname" $root }}-reconcile
entrypoint: run
podGC:
  strategy: OnPodCompletion
{{- with $root.Values.global.imagePullSecrets }}
imagePullSecrets:
  {{- toYaml . | nindent 2 }}
{{- end }}
templates:
  - name: run
    container:
      image: {{ required "ingestion.toolboxImage is required when ingestion.templates.enabled=true" $root.Values.ingestion.toolboxImage | quote }}
      command: [bash, /ingestion/reconcile-connectors/main.sh]
      {{- with .args }}
      args:
        {{- toYaml . | nindent 8 }}
      {{- end }}
      {{- with $root }}
      env:
        {{- with .Values.ingestion.syncResourceDefaults }}
        - name: CONNECTOR_RESOURCE_DEFAULTS
          value: {{ . | toJson | quote }}
        {{- end }}
        {{- include "insight.connectorSchedulesEnv" . | nindent 8 }}
        # Correlation id stamped on every JSON log line (lib/log.sh):
        # one tick's lines group in Loki via `| json | run_id="..."`.
        - name: RECONCILE_RUN_ID
          valueFrom:
            fieldRef:
              fieldPath: metadata.name
        # Install-wide log level knob from the platform ConfigMap (#3191).
        - name: INSIGHT_LOG_LEVEL
          valueFrom:
            configMapKeyRef:
              name: {{ .Release.Name }}-platform
              key: INSIGHT_LOG_LEVEL
        - name: AIRBYTE_URL
          value: {{ include "insight.airbyte.url" . | quote }}
        - name: INSIGHT_NAMESPACE
          value: {{ .Release.Namespace | quote }}
        - name: CONNECTOR_SECRETS_NAMESPACE
          value: {{ printf "%s-connector-secrets" .Release.Name | quote }}
        - name: RECONCILE_STATE_BACKUP_SECRET
          value: {{ printf "%s-reconcile-state" (include "insight.fullname" .) | quote }}
        # Airbyte's auth Secret lives in Airbyte's namespace, which may
        # differ from the app's (issue #1885). lib/airbyte.sh reads it
        # from there via the K8s API; RBAC comes from
        # airbyte-auth-rbac.yaml.
        - name: AIRBYTE_AUTH_SECRET_NAME
          value: {{ required "airbyte.authSecret.name is required" .Values.airbyte.authSecret.name | quote }}
        - name: AIRBYTE_AUTH_SECRET_NAMESPACE
          value: {{ include "insight.airbyte.namespace" . | quote }}
        - name: AIRBYTE_CLIENT_ID_KEY
          value: {{ default "instance-admin-client-id" .Values.airbyte.authSecret.clientIdKey | quote }}
        - name: AIRBYTE_CLIENT_SECRET_KEY
          value: {{ default "instance-admin-client-secret" .Values.airbyte.authSecret.clientSecretKey | quote }}
        # CONNECTORS_DIR — where the toolbox image keeps connectors/
        # (Dockerfile builds with context=src/ingestion and
        # `COPY . /ingestion`, so descriptors land at
        # /ingestion/connectors/<category>/<name>/descriptor.yaml).
        # lib/discover.sh, lib/validate.sh, lib/connector-naming.sh
        # and lib/reconcile.sh all hard-require this variable.
        - name: CONNECTORS_DIR
          value: "/ingestion/connectors"
        # Airbyte workspace UUID is auto-discovered at runtime via ab_workspace_id (ADR-0009).
        # Bronze destination is auto-resolved-or-created by reconcile from
        # the Clickhouse connection details below (ADR-0012). The legacy
        # destinationId override is honoured if set on the env.
        {{- with .Values.ingestion.reconcile.destinationId }}
        - name: RECONCILE_DESTINATION_ID
          value: {{ . | quote }}
        {{- end }}
        - name: RECONCILE_DESTINATION_NAME
          value: {{ default "clickhouse-bronze" .Values.ingestion.reconcile.destinationName | quote }}
        {{- with .Values.ingestion.reconcile.imageMirrors }}
        # Connector images are registered in Airbyte through these
        # registry mirrors (lib/discover.sh).
        - name: RECONCILE_IMAGE_MIRRORS
          value: {{ toJson . | quote }}
        {{- end }}
        - name: RECONCILE_DEST_CLICKHOUSE_HOST
          value: {{ include "insight.clickhouse.fqdn" . | quote }}
        - name: RECONCILE_DEST_CLICKHOUSE_PORT
          value: {{ include "insight.clickhouse.port" . | quote }}
        # destination-clickhouse 2.x (Bulk-CDK) requires `protocol`
        # (http|https) and rejects the legacy ssl/schema keys. http for
        # the bundled plain-HTTP ClickHouse on 8123.
        - name: RECONCILE_DEST_CLICKHOUSE_PROTOCOL
          value: {{ include "insight.clickhouse.protocol" . | quote }}
        - name: RECONCILE_DEST_CLICKHOUSE_DATABASE
          value: {{ include "insight.clickhouse.destinationDatabase" . | quote }}
        - name: RECONCILE_DEST_CLICKHOUSE_USERNAME
          value: {{ include "insight.clickhouse.syncUser" . | quote }}
        {{- $passwordRef := (include "insight.clickhouse.syncPasswordRef" . | fromYaml).valueFrom.secretKeyRef }}
        - name: RECONCILE_SYNC_PASSWORD_SECRET
          value: {{ $passwordRef.name | quote }}
        - name: RECONCILE_SYNC_PASSWORD_KEY
          value: {{ $passwordRef.key | quote }}
        - name: RECONCILE_DESTINATION_STATE
          value: {{ include "insight.fullname" . }}-reconcile-destinations
        - name: RECONCILE_SWEEP_CLICKHOUSE_USERNAME
          value: "insight_reconcile"
        - name: RECONCILE_SWEEP_CLICKHOUSE_PASSWORD
          valueFrom:
            secretKeyRef:
              name: {{ default "insight-db-creds" .Values.clickhouse.passwordSecret.name | quote }}
              key: "clickhouse-reconcile-password"
        # Topology of the target ClickHouse (epic #2010). The Bronze
        # destination is the only creator of bronze tables, so it has to
        # know whether to emit `Replicated*` engines and `ON CLUSTER`.
        # Defaults render "false" / "", and the destination config then
        # carries neither key — the fields arrived in
        # destination-clickhouse 2.1.29 and an older one rejects them.
        - name: RECONCILE_DEST_CLICKHOUSE_CLUSTER_MODE
          value: {{ include "insight.clickhouse.clusterMode" . | quote }}
        - name: RECONCILE_DEST_CLICKHOUSE_CLUSTER_NAME
          value: {{ include "insight.clickhouse.clusterName" . | quote }}
        - name: INSIGHT_TENANT_ID
          value: {{ include "insight.tenantId" . | quote }}
        # Schedules of these tenants stay paused (#4390).
        - name: INSIGHT_SUSPENDED_TENANTS
          value: {{ include "insight.suspendedTenants" . | quote }}
        # ARGO_INSTANCE_ID — set only when the cluster's Argo workflow
        # controller runs with `instanceID:` configured. Empty value
        # leaves the controller-instanceid label off the rendered
        # workflows; controllers without instanceID accept them.
        - name: ARGO_INSTANCE_ID
          value: {{ default "" .Values.ingestion.reconcile.argoInstanceId | quote }}
        - name: ARGO_SERVICE_ACCOUNT
          value: {{ printf "%s-reconcile" (include "insight.fullname" .) | quote }}
        {{- if .Values.gitCliProxy.deploy }}
        # Injected into the source config of every connector whose
        # descriptor sets platform_config.git_proxy. The chart owns the
        # address and the HMAC key. Reconcile signs a source token with the
        # key, so no connector Secret carries the address or a token.
        #
        # Namespace-qualified: the connector pods that resolve this run in
        # the Airbyte namespace, not this release's, where the bare service
        # name does not resolve.
        - name: GIT_PROXY_URL
          value: {{ printf "http://%s-git-cli-proxy.%s.svc.cluster.local:%v" .Release.Name .Release.Namespace .Values.gitCliProxy.service.port | quote }}
        - name: GIT_PROXY_TOKEN
          valueFrom:
            secretKeyRef:
              name: {{ required "gitCliProxy.existingSecret is required" .Values.gitCliProxy.existingSecret | quote }}
              key: APP__gears__git_cli_proxy__config__proxy_token
        {{- end }}
      resources:
        requests:
          cpu: {{ required "ingestion.reconcile.resources.requests.cpu is required" .Values.ingestion.reconcile.resources.requests.cpu | quote }}
          memory: {{ required "ingestion.reconcile.resources.requests.memory is required" .Values.ingestion.reconcile.resources.requests.memory | quote }}
        limits:
          cpu: {{ required "ingestion.reconcile.resources.limits.cpu is required" .Values.ingestion.reconcile.resources.limits.cpu | quote }}
          memory: {{ required "ingestion.reconcile.resources.limits.memory is required" .Values.ingestion.reconcile.resources.limits.memory | quote }}
      {{- end }}
{{- end }}
