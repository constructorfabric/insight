{{/*
insight.validateSingleTenantFeatures refuses a feature that reads the rows of
every tenant when the install has more than one tenant.
*/}}
{{- define "insight.validateSingleTenantFeatures" -}}
{{- $tenants := include "insight.knownTenants" . | fromJsonArray -}}
{{- if gt (len $tenants) 1 -}}
  {{- $global := .Values.global | default dict -}}
  {{- $features := list
        (list (dig "insightV3Core" "deploy" false $global) "insight-v3-core (global.insightV3Core.deploy)" "#4379")
        (list (dig "sqlApi" "enabled" false $global) "the SQL explorer and SQL API (global.sqlApi.enabled)" "#4590")
        (list (and (dig "mcp" "enabled" false $global) (dig "mcp" "querySql" true $global)) "the MCP tool query_sql (global.mcp.querySql)" "#4590") -}}
  {{- $on := list -}}
  {{- range $f := $features -}}
    {{- if index $f 0 -}}
      {{- $on = append $on (printf "%s: constructorfabric/insight%s" (index $f 1) (index $f 2)) -}}
    {{- end -}}
  {{- end -}}
  {{- if $on -}}
    {{- fail (printf "The install has %d tenants. These features read the rows of every tenant, so they need an install with one tenant. Turn them off, or keep one tenant. See: %s." (len $tenants) (join "; " $on)) -}}
  {{- end -}}
{{- end -}}
{{- end -}}
