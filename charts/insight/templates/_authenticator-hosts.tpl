{{/*
==============================================================================
 AUTHENTICATOR HOST PER TENANT (#4456)
==============================================================================
insight.authenticatorHosts returns the authenticator idp.hosts map as JSON:
one entry per `tenants` entry, keyed by the tenant host without
its port. Each entry names the issuer of the tenant realm, the callback on the
tenant host and the tenant UUID; a suspended tenant also gets suspended: true.
display_name and settings.frontend.nav go to the SPA through /auth/me.
The authenticator refuses a sign-in whose token tenant is not the tenant of
the host, and every sign-in and token of a suspended tenant. Empty map: no
tenants.
*/}}
{{- define "insight.authenticatorHosts" -}}
{{- $tenants := include "insight.tenants" . | fromYamlArray -}}
{{- $hosts := dict -}}
{{- if $tenants -}}
{{- $kcPath := (urlParse (tpl (required "keycloak.hostname is required: each tenant realm serves its issuer on the tenant host under its path" .Values.keycloak.hostname) .)).path -}}
{{- range $i, $t := $tenants -}}
  {{- $at := printf "tenants[%d]" $i -}}
  {{- $key := regexReplaceAll ":[0-9]+$" $t.host "" -}}
  {{- if hasKey $hosts $key -}}
    {{- fail (printf "%s.host %q has the host name of another tenant: the authenticator selects the tenant by host name, without the port." $at $t.host) -}}
  {{- end -}}
  {{- $entry := dict
        "issuer_url" (printf "https://%s%s/realms/%s" $t.host $kcPath $t.realm)
        "client_id" "insight-authenticator"
        "redirect_uri" (printf "https://%s/auth/callback" $t.host)
        "tenant_id" $t.tenantId -}}
  {{- if $t.suspended -}}
    {{- $_ := set $entry "suspended" true -}}
  {{- end -}}
  {{- if $t.displayName -}}
    {{- $_ := set $entry "display_name" $t.displayName -}}
  {{- end -}}
  {{- $nav := dig "settings" "frontend" "nav" dict $t -}}
  {{- $navEntry := dict -}}
  {{- range $list := list "hide" "planned" -}}
    {{- if hasKey $nav $list -}}
      {{- $_ := set $navEntry $list (get $nav $list) -}}
    {{- end -}}
  {{- end -}}
  {{- if $navEntry -}}
    {{- $_ := set $entry "settings" (dict "frontend" (dict "nav" $navEntry)) -}}
  {{- end -}}
  {{- $secretEnv := $t.clientSecretEnv | default "INSIGHT_AUTHENTICATOR_CLIENT_SECRET" -}}
  {{- if ne $secretEnv "INSIGHT_AUTHENTICATOR_CLIENT_SECRET" -}}
    {{- $fromSecret := false -}}
    {{- range $e := $.Values.authenticator.extraEnv | default list -}}
      {{- if and (eq $e.name $secretEnv) (dig "valueFrom" "secretKeyRef" "name" "" $e) -}}
        {{- $fromSecret = true -}}
      {{- end -}}
    {{- end -}}
    {{- if not $fromSecret -}}
      {{- fail (printf "%s.clientSecretEnv is %s: add it to authenticator.extraEnv with valueFrom.secretKeyRef, from the Secret that keycloakConfig reads it from." $at $secretEnv) -}}
    {{- end -}}
    {{- $_ := set $entry "client_secret_env" $secretEnv -}}
  {{- end -}}
  {{- $_ := set $hosts $key $entry -}}
{{- end -}}
{{- end -}}
{{- toJson $hosts -}}
{{- end -}}

{{/*
insight.authenticatorCsrfOrigins returns authenticator.csrfOrigins plus the
origin of each tenant host, space-separated. The authenticator accepts the
origin of a tenant host on that host only.
*/}}
{{- define "insight.authenticatorCsrfOrigins" -}}
{{- $origins := .Values.authenticator.csrfOrigins | default list -}}
{{- range $t := include "insight.tenants" . | fromYamlArray -}}
  {{- $origins = append $origins (printf "https://%s" $t.host) -}}
{{- end -}}
{{- $origins | uniq | join " " -}}
{{- end -}}

{{/*
insight.validateTenantRoutes fails the render when a tenant host is not a
hostname of the gateway or Keycloak route (exact, or under a "*." wildcard).
A route without hostnames serves every host.
*/}}
{{- define "insight.validateTenantRoutes" -}}
{{- $tenants := include "insight.tenants" . | fromYamlArray -}}
{{- range $chart := list "gateway" "keycloak" -}}
  {{- $route := (get $.Values $chart | default dict).route | default dict -}}
  {{- $routeHosts := concat (compact (list $route.host)) ($route.hosts | default list) -}}
  {{- if and $route.enabled $routeHosts -}}
    {{- range $i, $t := $tenants -}}
      {{- $name := regexReplaceAll ":[0-9]+$" $t.host "" -}}
      {{- $served := false -}}
      {{- range $h := $routeHosts -}}
        {{- if or (eq $h $name) (and (hasPrefix "*." $h) (hasSuffix (trimPrefix "*" $h) $name)) -}}
          {{- $served = true -}}
        {{- end -}}
      {{- end -}}
      {{- if not $served -}}
        {{- fail (printf "tenants[%d].host %q is not a hostname of %s.route (host, hosts): add it or a \"*.\" wildcard that covers it." $i $t.host $chart) -}}
      {{- end -}}
    {{- end -}}
  {{- end -}}
{{- end -}}
{{- end -}}

{{/*
insight.brokeredIdps returns the authenticator brokered_idps map as JSON:
tenant UUID -> IdP alias -> source_type and external_id_claim, from each
identity provider in `tenants`. Empty map: no provider sets sourceType or
externalIdClaim, and the install keeps authenticator.oidc.sourceType.
*/}}
{{- define "insight.brokeredIdps" -}}
{{- $tenants := include "insight.tenants" . | fromYamlArray -}}
{{- $brokered := false -}}
{{- range $t := $tenants -}}
  {{- range $idp := $t.identityProviders -}}
    {{- if or (hasKey $idp "sourceType") (hasKey $idp "externalIdClaim") -}}
      {{- $brokered = true -}}
    {{- end -}}
  {{- end -}}
{{- end -}}
{{- $byTenant := dict -}}
{{- if $brokered -}}
{{- range $i, $t := $tenants -}}
  {{- $byAlias := dict -}}
  {{- range $j, $idp := $t.identityProviders -}}
    {{- if not (and $idp.sourceType $idp.externalIdClaim) -}}
      {{- fail (printf "tenants[%d].identityProviders[%d] (alias %q) needs sourceType and externalIdClaim: another identity provider sets them, so every login is looked up by the source type of its provider." $i $j $idp.alias) -}}
    {{- end -}}
    {{- $_ := set $byAlias $idp.alias (dict "source_type" $idp.sourceType "external_id_claim" $idp.externalIdClaim) -}}
  {{- end -}}
  {{- $_ := set $byTenant $t.tenantId $byAlias -}}
{{- end -}}
{{- end -}}
{{- toJson $byTenant -}}
{{- end -}}
