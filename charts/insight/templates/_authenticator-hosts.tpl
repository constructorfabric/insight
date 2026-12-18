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
the host, and every sign-in and token of a suspended tenant.
*/}}
{{- define "insight.authenticatorHosts" -}}
{{- $tenants := include "insight.tenants" . | fromYamlArray -}}
{{- $hosts := dict -}}
{{- range $i, $t := $tenants -}}
  {{- $at := printf "tenants[%d]" $i -}}
  {{- $key := regexReplaceAll ":[0-9]+$" $t.host "" -}}
  {{- if hasKey $hosts $key -}}
    {{- fail (printf "%s.host %q has the host name of another tenant: the authenticator selects the tenant by host name, without the port." $at $t.host) -}}
  {{- end -}}
  {{- $kcUrl := include "insight.tenantKeycloakUrl" (dict "root" $ "tenant" $t) -}}
  {{- $entry := dict
        "issuer_url" (printf "%s/realms/%s" $kcUrl $t.realm)
        "client_id" "insight-authenticator"
        "redirect_uri" (printf "%s://%s/auth/callback" (urlParse $kcUrl).scheme $t.host)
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
  {{- $kcUrl := include "insight.tenantKeycloakUrl" (dict "root" $ "tenant" $t) -}}
  {{- $origins = append $origins (printf "%s://%s" (urlParse $kcUrl).scheme $t.host) -}}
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
insight.loginSources returns the person lookup of each login as JSON:
{"brokered_idps": tenant UUID -> IdP alias -> {source_type, external_id_claim},
 "local_login": tenant UUID -> {source_type, external_id_claim}}.
With authenticator.oidc.resolveBy external_id, each identity provider and
each localLogin sets sourceType and externalIdClaim. With email, none does:
an email login reads no source type, and both maps are empty.
*/}}
{{- define "insight.loginSources" -}}
{{- $resolveBy := (default dict (default dict .Values.authenticator).oidc).resolveBy | default "external_id" -}}
{{- $brokered := dict -}}
{{- $local := dict -}}
{{- range $i, $t := include "insight.tenants" . | fromYamlArray -}}
  {{- $sources := list -}}
  {{- range $j, $idp := $t.identityProviders | default list -}}
    {{- $sources = append $sources (dict "at" (printf "tenants[%d].identityProviders[%d] (alias %s)" $i $j $idp.alias) "entry" $idp) -}}
  {{- end -}}
  {{- with $t.localLogin -}}
    {{- $sources = append $sources (dict "at" (printf "tenants[%d].localLogin" $i) "entry" .) -}}
  {{- end -}}
  {{- range $source := $sources -}}
    {{- $set := or $source.entry.sourceType $source.entry.externalIdClaim -}}
    {{- if and (eq $resolveBy "email") $set -}}
      {{- fail (printf "%s sets sourceType or externalIdClaim, but authenticator.oidc.resolveBy is email: an email login reads no source type. Delete both keys." $source.at) -}}
    {{- end -}}
    {{- if and (eq $resolveBy "external_id") (not (and $source.entry.sourceType $source.entry.externalIdClaim)) -}}
      {{- fail (printf "%s needs sourceType and externalIdClaim: a login through it is looked up by them." $source.at) -}}
    {{- end -}}
  {{- end -}}
  {{- if eq $resolveBy "external_id" -}}
    {{- $byAlias := dict -}}
    {{- range $idp := $t.identityProviders | default list -}}
      {{- $_ := set $byAlias $idp.alias (dict "source_type" $idp.sourceType "external_id_claim" $idp.externalIdClaim) -}}
    {{- end -}}
    {{- if $byAlias -}}
      {{- $_ := set $brokered $t.tenantId $byAlias -}}
    {{- end -}}
    {{- with $t.localLogin -}}
      {{- $_ := set $local $t.tenantId (dict "source_type" .sourceType "external_id_claim" .externalIdClaim) -}}
    {{- end -}}
  {{- end -}}
{{- end -}}
{{- toJson (dict "brokered_idps" $brokered "local_login" $local) -}}
{{- end -}}
