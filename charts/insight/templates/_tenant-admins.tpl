{{/*
insight.tenantAdmins returns the input of `identity-resolution seed-admins` as
JSON: {"tenants": [{"tenantId", "admins": [{"sourceType", "externalId", "owner"}]}]}.
It lists only the tenants with admins. The source type of an admin is the
sourceType of its provider: the login looks up the person under the same
source type.
*/}}
{{- define "insight.tenantAdmins" -}}
{{- if hasKey (default dict .Values.identityResolution) "bootstrapAdminPersonId" -}}
  {{- fail "identityResolution.bootstrapAdminPersonId is removed: list the first admins of each tenant in tenants[].admins (#4384)." -}}
{{- end -}}
{{- $oidc := default dict (default dict .Values.authenticator).oidc -}}
{{- $seed := list -}}
{{- range $t := include "insight.tenants" . | fromYamlArray -}}
  {{- if $t.admins -}}
    {{- $sourceTypes := dict -}}
    {{- range $idp := $t.identityProviders -}}
      {{- $_ := set $sourceTypes $idp.alias $idp.sourceType -}}
    {{- end -}}
    {{- $admins := list -}}
    {{- range $admin := $t.admins -}}
      {{- $admins = append $admins (dict "sourceType" (get $sourceTypes $admin.idp) "externalId" $admin.externalId "owner" ($admin.owner | default false)) -}}
    {{- end -}}
    {{- $seed = append $seed (dict "tenantId" $t.tenantId "admins" $admins) -}}
  {{- end -}}
{{- end -}}
{{- if and $seed (eq ($oidc.resolveBy | default "external_id") "email") -}}
  {{- fail "tenants[].admins needs authenticator.oidc.resolveBy: external_id. With email, the login does not look up the external ID of an admin." -}}
{{- end -}}
{{- $_ := include "insight.loginSources" . -}}
{{- toJson (dict "tenants" $seed) -}}
{{- end -}}
