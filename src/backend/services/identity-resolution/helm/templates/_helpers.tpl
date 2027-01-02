{{- define "insight-identity-resolution.fullname" -}}
{{ .Release.Name }}-identity-resolution
{{- end }}

{{- define "insight-identity-resolution.labels" -}}
app.kubernetes.io/name: identity-resolution
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{- define "insight-identity-resolution.selectorLabels" -}}
app.kubernetes.io/name: identity-resolution
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{- define "insight-identity-resolution.jobLabels" -}}
app.kubernetes.io/name: identity-resolution-seed
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/component: persons-seed
{{- end }}

{{/* The service's own ClickHouse login, read by secretKeyRef: a change of user
     or Secret changes the pod template, so the pods roll. Empty user renders
     nothing, and the config Secret keeps the login. */}}
{{- define "insight-identity-resolution.clickhouseLoginEnv" -}}
{{- with .Values.clickhouseLogin }}
{{- if .user }}
- name: APP__gears__identity_resolution__config__clickhouse_user
  value: {{ .user | quote }}
- name: APP__gears__identity_resolution__config__clickhouse_password
  valueFrom:
    secretKeyRef:
      name: {{ required "clickhouseLogin.passwordSecret is required with clickhouseLogin.user" .passwordSecret | quote }}
      key: {{ required "clickhouseLogin.passwordKey is required with clickhouseLogin.user" .passwordKey | quote }}
{{- end }}
{{- end }}
{{- end }}
