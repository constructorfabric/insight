{{/*
insight.analyticsTenantSettings returns the analytics tenant_settings map as
JSON: tenant UUID -> the keys that tenants[].settings sets. A key a tenant does
not set keeps the install value. values.schema.json refuses unknown keys.
*/}}
{{- define "insight.analyticsTenantSettings" -}}
{{- $tenants := include "insight.tenants" . | fromYamlArray -}}
{{- $byTenant := dict -}}
{{- range $t := $tenants -}}
  {{- $settings := $t.settings | default dict -}}
  {{- $entry := dict -}}
  {{- $catalog := $settings.metricCatalog | default dict -}}
  {{- if hasKey $catalog "tenantMetricsEnabled" -}}
    {{- $_ := set $entry "metric_catalog" (dict "tenant_metrics_enabled" $catalog.tenantMetricsEnabled) -}}
  {{- end -}}
  {{- $ai := $settings.aiAssist | default dict -}}
  {{- $aiEntry := dict -}}
  {{- if hasKey $ai "enabled" -}}
    {{- $_ := set $aiEntry "enabled" $ai.enabled -}}
  {{- end -}}
  {{- if hasKey $ai "adminOnly" -}}
    {{- $_ := set $aiEntry "admin_only" $ai.adminOnly -}}
  {{- end -}}
  {{- if $aiEntry -}}
    {{- $_ := set $entry "ai_assist" $aiEntry -}}
  {{- end -}}
  {{- if $entry -}}
    {{- $_ := set $byTenant $t.tenantId $entry -}}
  {{- end -}}
{{- end -}}
{{- toJson $byTenant -}}
{{- end -}}

{{/*
insight.aiAssistAnywhere returns "true" when the install or one tenant turns
AI assist on: then analytics needs the token encryption key.
*/}}
{{- define "insight.aiAssistAnywhere" -}}
{{- $on := .Values.analytics.aiAssist.enabled | default false -}}
{{- range $t := (.Values.tenants | default list) -}}
  {{- if (((($t.settings | default dict).aiAssist) | default dict).enabled) -}}
    {{- $on = true -}}
  {{- end -}}
{{- end -}}
{{- if $on }}true{{ end -}}
{{- end -}}
