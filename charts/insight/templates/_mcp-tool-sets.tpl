{{/*
insight.validateMcpToolSets refuses an MCP server that serves no tool set:
it would answer 403 to every token.
*/}}
{{- define "insight.validateMcpToolSets" -}}
{{- $global := .Values.global | default dict -}}
{{- if dig "mcp" "enabled" false $global -}}
  {{- if not (or (dig "mcp" "querySql" true $global) (dig "insightV3Core" "deploy" false $global)) -}}
    {{- fail "global.mcp.enabled needs a tool set to serve: turn on global.mcp.querySql (the tool query_sql) or global.insightV3Core.deploy (the v3 tools), or turn off global.mcp.enabled." -}}
  {{- end -}}
{{- end -}}
{{- end -}}
