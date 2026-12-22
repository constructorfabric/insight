{{- define "insight-analytics.fullname" -}}
{{ .Release.Name }}-analytics
{{- end }}

{{- define "insight-analytics.labels" -}}
app.kubernetes.io/name: analytics
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{- define "insight-analytics.selectorLabels" -}}
app.kubernetes.io/name: analytics
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{/* The service's own ClickHouse login, read by secretKeyRef: a change of user
     or Secret changes the pod template, so the pods roll. Empty user renders
     nothing, and the config Secret keeps the login. */}}
{{- define "insight-analytics.clickhouseLoginEnv" -}}
{{- with .Values.clickhouseLogin }}
{{- if .user }}
- name: APP__gears__analytics__config__clickhouse_user
  value: {{ .user | quote }}
- name: APP__gears__analytics__config__clickhouse_password
  valueFrom:
    secretKeyRef:
      name: {{ required "clickhouseLogin.passwordSecret is required with clickhouseLogin.user" .passwordSecret | quote }}
      key: {{ required "clickhouseLogin.passwordKey is required with clickhouseLogin.user" .passwordKey | quote }}
{{- end }}
{{- end }}
{{- end }}

{{- define "insight-analytics.v3Enabled" -}}
{{- with ((.Values.global).insightV3Core) }}{{ if and .deploy .inAnalytics }}true{{ end }}{{ end }}
{{- end }}

{{- define "insight-analytics.v3Env" -}}
{{- with .Values.v3.clickhouseLogin }}
{{- if .user }}
- name: APP__gears__insight_v3_core__config__clickhouse_user
  value: {{ .user | quote }}
- name: APP__gears__insight_v3_core__config__clickhouse_password
  valueFrom:
    secretKeyRef:
      name: {{ required "v3.clickhouseLogin.passwordSecret is required with v3.clickhouseLogin.user" .passwordSecret | quote }}
      key: {{ required "v3.clickhouseLogin.passwordKey is required with v3.clickhouseLogin.user" .passwordKey | quote }}
{{- end }}
{{- end }}
{{- with .Values.v3.alerts }}
{{- if .enabled }}
{{- $redis := required "v3.alerts.redis is required when alerts are enabled" .redis }}
{{- $host := required "v3.alerts.redis.host is required when alerts are enabled" $redis.host }}
- name: APP__gears__insight_v3_core__config__alerts__enabled
  value: "true"
- name: APP__gears__insight_v3_core__config__alerts__redis_url
  value: {{ printf "redis://%s:%v" $host $redis.port | quote }}
{{- if $redis.passwordSecret }}
- name: APP__gears__insight_v3_core__config__alerts__redis_password
  valueFrom:
    secretKeyRef:
      name: {{ $redis.passwordSecret | quote }}
      key: {{ required "v3.alerts.redis.passwordKey is required with v3.alerts.redis.passwordSecret" $redis.passwordKey | quote }}
{{- end }}
{{- end }}
{{- end }}
{{- if .Values.global.mcp.enabled }}
- name: APP__gears__insight_v3_core__config__mcp__enabled
  value: "true"
- name: APP__gears__insight_v3_core__config__mcp__bind_addr
  value: "0.0.0.0:{{ include "insight-analytics.v3McpPort" . }}"
- name: APP__gears__insight_v3_core__config__mcp__public_url
  value: {{ required "global.mcp.publicUrl is required when MCP is enabled" .Values.global.mcp.publicUrl | quote }}
- name: APP__gears__insight_v3_core__config__mcp__jwks_url
  value: {{ tpl ((((.Values.global).mcp).jwksUrl) | default "") . | quote }}
- name: APP__gears__insight_v3_core__config__mcp__allow_insecure_private_network
  value: {{ or (((.Values.global).mcp).allowInsecurePrivateNetwork) .Values.v3.mcp.allowInsecurePrivateNetwork | quote }}
{{- end }}
{{- end }}

{{/*
INVARIANT: the gateway route /mcp/v3 names this port (gateway values.yaml); change both together.
*/}}
{{- define "insight-analytics.v3McpPort" -}}
8087
{{- end }}
