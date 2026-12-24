{{/*
insight.tenants returns the top-level `tenants` value after the checks below,
as YAML. Each tenant gets its own realm, so one e-mail in the IdPs of two
tenants becomes two Keycloak users, each with its own tenant.
*/}}
{{- define "insight.tenants" -}}
{{- if hasKey (default dict .Values.keycloakConfig) "tenants" -}}
  {{- fail "keycloakConfig.tenants is removed: move the list to the top-level `tenants` value (#4384)." -}}
{{- end -}}
{{- if hasKey (default dict (default dict .Values.authenticator).oidc) "brokeredIdps" -}}
  {{- fail "authenticator.oidc.brokeredIdps is removed: set sourceType and externalIdClaim on each identity provider in `tenants` (#4384)." -}}
{{- end -}}
{{- $removed := dict
      "keycloakConfig.filesLocations" "the chart renders every realm from `tenants`: move the realm to a `tenants` entry"
      "keycloakConfig.realmsConfigMap" "the chart renders every realm from `tenants`: move the realm to a `tenants` entry"
      "authenticator.oidc.sourceType" "set sourceType on each identity provider in `tenants`, or in tenants[].localLogin for the users of the realm"
      "authenticator.oidc.externalIdClaim" "set externalIdClaim on each identity provider in `tenants`, or in tenants[].localLogin for the users of the realm"
      "authenticator.oidc.issuerUrl" "the issuer of a tenant is <scheme of keycloak.hostname>://<tenants[].host><path of keycloak.hostname>/realms/<tenants[].realm>"
      "authenticator.oidc.redirectUri" "the callback of a tenant is <scheme of keycloak.hostname>://<tenants[].host>/auth/callback" -}}
{{- range $path, $replacement := $removed -}}
  {{- $parent := $.Values -}}
  {{- $keys := splitList "." $path -}}
  {{- range $key := initial $keys -}}
    {{- $parent = (kindIs "map" $parent) | ternary $parent dict -}}
    {{- $parent = get $parent $key -}}
  {{- end -}}
  {{- $value := (kindIs "map" $parent) | ternary $parent dict | dig (last $keys) "" -}}
  {{- if and (not (kindIs "invalid" $value)) (ne (toString $value) "") -}}
    {{- fail (printf "%s is removed: %s (#4459)." $path $replacement) -}}
  {{- end -}}
{{- end -}}
{{- $tenants := .Values.tenants | default list -}}
{{- if not $tenants -}}
  {{- fail "tenants is required: list one entry per tenant. Each tenant gets its own Keycloak realm, and it is the only sign-in path (#4459)." -}}
{{- end -}}
{{- $allowLocalLogin := (default dict .Values.keycloakConfig).allowLocalLogin -}}
{{- $uuid := "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$" -}}
{{- $seen := dict "realm" dict "tenantId" dict "host" dict -}}
{{- range $i, $t := $tenants -}}
  {{- $at := printf "tenants[%d]" $i -}}
  {{- if not (regexMatch "^[a-z0-9][a-z0-9-]{0,62}$" ($t.realm | default "")) -}}
    {{- fail (printf "%s.realm must be lowercase letters, digits and dashes, got %q." $at ($t.realm | default "")) -}}
  {{- end -}}
  {{- if eq $t.realm "master" -}}
    {{- fail (printf "%s.realm must not be master: that realm administers Keycloak." $at) -}}
  {{- end -}}
  {{- if not (regexMatch $uuid ($t.tenantId | default "")) -}}
    {{- fail (printf "%s.tenantId must be a lowercase UUID, got %q." $at ($t.tenantId | default "")) -}}
  {{- end -}}
  {{- if not (regexMatch "^[a-z0-9]([a-z0-9.-]*[a-z0-9])?(:[0-9]+)?$" ($t.host | default "")) -}}
    {{- fail (printf "%s.host must be the host name of the tenant without a scheme or a path, got %q." $at ($t.host | default "")) -}}
  {{- end -}}
  {{- if not (regexMatch "^[A-Za-z_][A-Za-z0-9_]*$" ($t.clientSecretEnv | default "INSIGHT_AUTHENTICATOR_CLIENT_SECRET")) -}}
    {{- fail (printf "%s.clientSecretEnv must be an environment variable name, got %q." $at $t.clientSecretEnv) -}}
  {{- end -}}
  {{- range $field := list "realm" "tenantId" "host" -}}
    {{- $values := get $seen $field -}}
    {{- $value := get $t $field -}}
    {{- if hasKey $values $value -}}
      {{- fail (printf "%s.%s %q is also in tenants[%v]: each tenant has its own realm, UUID and host." $at $field $value (get $values $value)) -}}
    {{- end -}}
    {{- $_ := set $values $value $i -}}
  {{- end -}}
  {{- if and (hasKey $t "suspended") (not (kindIs "bool" $t.suspended)) -}}
    {{- fail (printf "%s.suspended must be true or false, got %q." $at (toString $t.suspended)) -}}
  {{- end -}}
  {{- with $t.localLogin -}}
    {{- if not (kindIs "map" .) -}}
      {{- fail (printf "%s.localLogin must be {sourceType, externalIdClaim, passwordEnv}." $at) -}}
    {{- end -}}
    {{- if ne $allowLocalLogin true -}}
      {{- fail (printf "%s.localLogin needs keycloakConfig.allowLocalLogin: true. A local login gives the realm a password form: use it on test stands only." $at) -}}
    {{- end -}}
    {{- if not (regexMatch "^[A-Za-z_][A-Za-z0-9_]*$" (toString (.passwordEnv | default ""))) -}}
      {{- fail (printf "%s.localLogin.passwordEnv must be the name of the keycloakConfig Job variable with the password of the users, got %q." $at (toString (.passwordEnv | default ""))) -}}
    {{- end -}}
    {{- range $field := list "sourceType" "externalIdClaim" -}}
      {{- if and (hasKey $t.localLogin $field) (not (kindIs "invalid" (get $t.localLogin $field))) (not (regexMatch "^[A-Za-z0-9_.:-]+$" (toString (get $t.localLogin $field)))) -}}
        {{- fail (printf "%s.localLogin.%s must be a non-empty name, got %q." $at $field (toString (get $t.localLogin $field))) -}}
      {{- end -}}
    {{- end -}}
  {{- end -}}
  {{- if not (or $t.identityProviders $t.localLogin) -}}
    {{- fail (printf "%s has no sign-in: set identityProviders, or localLogin on a test stand." $at) -}}
  {{- end -}}
  {{- $aliases := dict -}}
  {{- range $j, $idp := $t.identityProviders -}}
    {{- $idpAt := printf "%s.identityProviders[%d]" $at $j -}}
    {{- if not (regexMatch "^[a-z0-9][a-z0-9-]*$" ($idp.alias | default "")) -}}
      {{- fail (printf "%s.alias must be lowercase letters, digits and dashes, got %q." $idpAt ($idp.alias | default "")) -}}
    {{- end -}}
    {{- if hasKey $aliases $idp.alias -}}
      {{- fail (printf "%s.alias %q is used twice in realm %q." $idpAt $idp.alias $t.realm) -}}
    {{- end -}}
    {{- $_ := set $aliases $idp.alias true -}}
    {{- if not (has $idp.providerId (list "oidc" "keycloak-oidc" "github")) -}}
      {{- fail (printf "%s.providerId must be oidc, keycloak-oidc or github, got %q: the chart stamps idp_sub only for these providers." $idpAt ($idp.providerId | default "")) -}}
    {{- end -}}
    {{- if not $idp.config -}}
      {{- fail (printf "%s.config is required: the Keycloak settings of the provider." $idpAt) -}}
    {{- end -}}
    {{- range $key, $value := $idp.config -}}
      {{- if and (regexMatch "(?i)secret" $key) (not (regexMatch "^\\$\\(env:[A-Za-z_][A-Za-z0-9_]*\\)$" (toString $value))) -}}
        {{- fail (printf "%s.config.%s must be a $(env:VAR) placeholder: the realm ConfigMap stores config in plain text." $idpAt $key) -}}
      {{- end -}}
    {{- end -}}
    {{- if and (hasKey $idp "trustEmail") (not (kindIs "bool" $idp.trustEmail)) -}}
      {{- fail (printf "%s.trustEmail must be true or false, got %q." $idpAt (toString $idp.trustEmail)) -}}
    {{- end -}}
    {{- range $field := list "sourceType" "externalIdClaim" -}}
      {{- if and (hasKey $idp $field) (not (kindIs "invalid" (get $idp $field))) (not (regexMatch "^[A-Za-z0-9_.:-]+$" (toString (get $idp $field)))) -}}
        {{- fail (printf "%s.%s must be a non-empty name, got %q." $idpAt $field (toString (get $idp $field))) -}}
      {{- end -}}
    {{- end -}}
  {{- end -}}
  {{- $admins := dict -}}
  {{- range $j, $admin := $t.admins | default list -}}
    {{- $adminAt := printf "%s.admins[%d]" $at $j -}}
    {{- if not (kindIs "map" $admin) -}}
      {{- fail (printf "%s must be {idp: <alias>, externalId: <value of the idpSubClaim of the provider>}." $adminAt) -}}
    {{- end -}}
    {{- if not (hasKey $aliases (toString ($admin.idp | default ""))) -}}
      {{- fail (printf "%s.idp %q is not an identity provider alias of realm %q." $adminAt (toString ($admin.idp | default "")) $t.realm) -}}
    {{- end -}}
    {{- if not (and (kindIs "string" $admin.externalId) (regexMatch "^\\S+$" $admin.externalId)) -}}
      {{- fail (printf "%s.externalId must be the value of the idpSubClaim of the IdP %q for the admin: a quoted string without spaces." $adminAt $admin.idp) -}}
    {{- end -}}
    {{- if and (hasKey $admin "owner") (not (kindIs "bool" $admin.owner)) -}}
      {{- fail (printf "%s.owner must be true or false, got %q." $adminAt (toString $admin.owner)) -}}
    {{- end -}}
    {{- $key := printf "%s/%s" $admin.idp $admin.externalId -}}
    {{- if hasKey $admins $key -}}
      {{- fail (printf "%s repeats admin %q of realm %q." $adminAt $key $t.realm) -}}
    {{- end -}}
    {{- $_ := set $admins $key true -}}
  {{- end -}}
{{- end -}}
{{- toYaml $tenants -}}
{{- end -}}

{{/*
insight.suspendedTenants returns the tenant UUIDs of `tenants` with
suspended: true, sorted, as JSON. Connectors and reconcile pause their
schedules.
*/}}
{{- define "insight.suspendedTenants" -}}
{{- $suspended := list -}}
{{- range $t := include "insight.tenants" . | fromYamlArray -}}
  {{- if $t.suspended -}}
    {{- $suspended = append $suspended $t.tenantId -}}
  {{- end -}}
{{- end -}}
{{- $suspended | sortAlpha | toJson -}}
{{- end -}}

{{/*
insight.keycloakTenantRealm renders the realm of one tenant as a
keycloak-config-cli file. Input: dict "tenant" <entry> "kcUrl" <keycloak
URL of the tenant, e.g. https://<host>/kc> "users" <localLoginUsers of the
realm>. A realm with localLogin gets the stock password form and its users.
*/}}
{{- define "insight.keycloakTenantRealm" -}}
{{- $t := .tenant -}}
{{- $idps := $t.identityProviders | default list -}}
{{- $onlyIdp := ternary (first $idps).alias "" (and (eq (len $idps) 1) (not $t.localLogin)) -}}
realm: {{ $t.realm | quote }}
enabled: {{ not $t.suspended }}
displayName: {{ $t.displayName | default $t.realm | quote }}
{{- if not $t.localLogin }}
loginTheme: insight
{{- end }}
sslRequired: external
{{- /* SAFETY: the import keeps realm keys that the file does not list, so a
       realm moved from a realm file must turn its lockout off here. */}}
bruteForceProtected: false
{{- /* SAFETY: idp-auto-link links the existing user that the first broker login
       finds by e-mail or by username. With the e-mail as username, it links by
       e-mail only. */}}
registrationEmailAsUsername: true
{{- /* INVARIANT: equals the default session_absolute_lifetime_seconds of the
       authenticator, so an offline token does not outlive its session. */}}
offlineSessionMaxLifespanEnabled: true
offlineSessionMaxLifespan: 28800
browserFlow: insight-tenant-browser
attributes:
  frontendUrl: {{ .kcUrl | quote }}
  insightTenantId: {{ $t.tenantId | quote }}
  {{- if $t.localLogin }}
  insightLocalLogin: "true"
  {{- end }}
clientScopes:
  - name: insight
    description: Canonical Insight claim allow-list (email + single-string tenant_id)
    protocol: openid-connect
    attributes:
      include.in.token.scope: "true"
      display.on.consent.screen: "false"
    protocolMappers:
      - name: email
        protocol: openid-connect
        protocolMapper: oidc-usermodel-property-mapper
        consentRequired: false
        config:
          user.attribute: email
          claim.name: email
          jsonType.label: String
          id.token.claim: "true"
          access.token.claim: "true"
          userinfo.token.claim: "true"
      - name: tenant_id
        protocol: openid-connect
        protocolMapper: oidc-usermodel-attribute-mapper
        consentRequired: false
        config:
          user.attribute: tenant_id
          claim.name: tenant_id
          jsonType.label: String
          id.token.claim: "true"
          access.token.claim: "true"
          userinfo.token.claim: "true"
      - name: idp_sub
        protocol: openid-connect
        protocolMapper: oidc-usermodel-attribute-mapper
        consentRequired: false
        config:
          user.attribute: idp_sub
          claim.name: idp_sub
          jsonType.label: String
          id.token.claim: "true"
          access.token.claim: "true"
          userinfo.token.claim: "true"
      - name: idp_sub_alias
        protocol: openid-connect
        protocolMapper: oidc-usermodel-attribute-mapper
        consentRequired: false
        config:
          user.attribute: idp_sub_alias
          claim.name: idp_sub_alias
          jsonType.label: String
          id.token.claim: "true"
          access.token.claim: "true"
          userinfo.token.claim: "true"
      - name: idp_alias
        protocol: openid-connect
        protocolMapper: oidc-usersessionmodel-note-mapper
        consentRequired: false
        config:
          user.session.note: identity_provider
          claim.name: idp_alias
          jsonType.label: String
          id.token.claim: "true"
          access.token.claim: "true"
          userinfo.token.claim: "true"
clients:
  - clientId: insight-authenticator
    protocol: openid-connect
    publicClient: false
    secret: {{ printf "$(env:%s)" ($t.clientSecretEnv | default "INSIGHT_AUTHENTICATOR_CLIENT_SECRET") }}
    standardFlowEnabled: true
    directAccessGrantsEnabled: false
    serviceAccountsEnabled: false
    fullScopeAllowed: false
    defaultClientScopes:
      - basic
      - insight
    optionalClientScopes:
      - offline_access
    redirectUris:
      - {{ printf "%s://%s/auth/callback" (urlParse .kcUrl).scheme $t.host | quote }}
    webOrigins: []
    baseUrl: "/"
identityProviders:
{{- if not $idps }} []{{ end }}
{{- range $idp := $idps }}
  - alias: {{ $idp.alias | quote }}
    displayName: {{ $idp.displayName | default $idp.alias | quote }}
    providerId: {{ $idp.providerId | quote }}
    enabled: true
    hideOnLogin: false
    trustEmail: {{ ternary $idp.trustEmail false (hasKey $idp "trustEmail") }}
    firstBrokerLoginFlowAlias: {{ ternary "insight-tenant-first-broker-login-link" "insight-tenant-first-broker-login" (eq $idp.trustEmail true) }}
    config:
      {{- toYaml $idp.config | nindent 6 }}
{{- end }}
identityProviderMappers:
{{- if not $idps }} []{{ end }}
{{- range $idp := $idps }}
  - name: tenant-id
    identityProviderAlias: {{ $idp.alias | quote }}
    identityProviderMapper: hardcoded-attribute-idp-mapper
    config:
      syncMode: FORCE
      attribute: tenant_id
      attribute.value: {{ $t.tenantId | quote }}
  - name: idp-sub
    identityProviderAlias: {{ $idp.alias | quote }}
    {{- if eq $idp.providerId "github" }}
    identityProviderMapper: github-user-attribute-mapper
    config:
      syncMode: FORCE
      jsonField: {{ $idp.idpSubClaim | default "id" | quote }}
      userAttribute: idp_sub
    {{- else }}
    identityProviderMapper: oidc-user-attribute-idp-mapper
    config:
      syncMode: FORCE
      claim: {{ $idp.idpSubClaim | default "sub" | quote }}
      user.attribute: idp_sub
    {{- end }}
  - name: idp-sub-alias
    identityProviderAlias: {{ $idp.alias | quote }}
    identityProviderMapper: hardcoded-attribute-idp-mapper
    config:
      syncMode: FORCE
      attribute: idp_sub_alias
      attribute.value: {{ $idp.alias | quote }}
{{- end }}
{{/*
SAFETY: a tenant with one provider redirects to it. Otherwise
auth-username-password-form renders login.ftl of the insight theme: provider
buttons, no form. The step still checks a posted password, and only the users
of a localLogin realm have one; that realm keeps the stock form. Brute-force protection stays off: posts of wrong passwords would lock
out users who sign in with a provider.
*/}}
authenticationFlows:
  - alias: insight-tenant-browser
    description: Keycloak session, else the identity provider
    providerId: basic-flow
    topLevel: true
    builtIn: false
    authenticationExecutions:
      - authenticator: auth-cookie
        requirement: ALTERNATIVE
        priority: 10
      - authenticator: identity-provider-redirector
        requirement: ALTERNATIVE
        priority: 20
        {{- if $onlyIdp }}
        authenticatorConfig: insight-tenant-default-idp
        {{- end }}
      - authenticator: auth-username-password-form
        requirement: ALTERNATIVE
        priority: 30
  - alias: insight-tenant-first-broker-login
    description: Create the user of a first sign-in; no profile review
    providerId: basic-flow
    topLevel: true
    builtIn: false
    authenticationExecutions:
      - authenticator: idp-create-user-if-unique
        requirement: ALTERNATIVE
        priority: 10
  - alias: insight-tenant-first-broker-login-link
    description: Create the user of a first sign-in, or link the user with the same verified e-mail
    providerId: basic-flow
    topLevel: true
    builtIn: false
    authenticationExecutions:
      - authenticator: idp-create-user-if-unique
        requirement: ALTERNATIVE
        priority: 10
      - authenticator: idp-auto-link
        requirement: ALTERNATIVE
        priority: 20
{{- if $t.localLogin }}
users:
{{- if not $.users }} []{{ end }}
{{- range $u := $.users }}
  - username: {{ lower $u.email | quote }}
    email: {{ lower $u.email | quote }}
    firstName: {{ $u.firstName | default "" | quote }}
    lastName: {{ $u.lastName | default "" | quote }}
    enabled: true
    emailVerified: true
    attributes:
      tenant_id: [{{ $t.tenantId | quote }}]
      idp_sub: [{{ $u.id | quote }}]
      {{- with $u.orgUnit }}
      org_unit: [{{ . | quote }}]
      {{- end }}
    credentials:
      - type: password
        value: {{ printf "$(env:%s)" $t.localLogin.passwordEnv | quote }}
        temporary: false
{{- end }}
{{- end }}
{{- if $onlyIdp }}
authenticatorConfig:
  - alias: insight-tenant-default-idp
    config:
      defaultProvider: {{ $onlyIdp | quote }}
{{- end }}
requiredActions:
  - alias: VERIFY_PROFILE
    name: Verify Profile
    providerId: VERIFY_PROFILE
    enabled: false
    defaultAction: false
    priority: 100
  - alias: UPDATE_PASSWORD
    name: Update Password
    providerId: UPDATE_PASSWORD
    enabled: false
    defaultAction: false
    priority: 30
components:
  org.keycloak.userprofile.UserProfileProvider:
    - providerId: declarative-user-profile
      subComponents: {}
      config:
        kc.user.profile.config:
          - {{ include "insight.keycloakTenantUserProfile" . | quote }}
{{- end -}}

{{/*
insight.keycloakTenantUserProfile: e-mail required, names optional (a provider
may give no name), and unmanaged attributes (tenant_id, idp_sub) kept.
*/}}
{{- define "insight.keycloakTenantUserProfile" -}}
{{- $edit := dict "view" (list "admin" "user") "edit" (list "admin" "user") -}}
{{- $name := dict "length" (dict "max" 255) "person-name-prohibited-characters" dict -}}
{{- toJson (dict
  "unmanagedAttributePolicy" "ADMIN_EDIT"
  "attributes" (list
    (dict "name" "username" "displayName" "${username}" "permissions" $edit "multivalued" false
      "validations" (dict "length" (dict "min" 3 "max" 255) "username-prohibited-characters" dict "up-username-not-idn-homograph" dict))
    (dict "name" "email" "displayName" "${email}" "permissions" (dict "view" (list "admin" "user") "edit" (list "admin")) "multivalued" false
      "required" (dict "roles" (list "user"))
      "validations" (dict "email" dict "length" (dict "max" 255)))
    (dict "name" "firstName" "displayName" "${firstName}" "permissions" $edit "multivalued" false "validations" $name)
    (dict "name" "lastName" "displayName" "${lastName}" "permissions" $edit "multivalued" false "validations" $name))
  "groups" (list (dict "name" "user-metadata" "displayHeader" "User metadata" "displayDescription" "Attributes, which refer to user metadata"))) -}}
{{- end -}}

{{/*
insight.localLoginUsers returns localLoginUsers after the checks below, as
YAML: realm -> users. Each realm is a tenant realm with localLogin.
*/}}
{{- define "insight.localLoginUsers" -}}
{{- $byRealm := .Values.localLoginUsers | default dict -}}
{{- $localRealms := dict -}}
{{- range $t := include "insight.tenants" . | fromYamlArray -}}
  {{- if $t.localLogin -}}
    {{- $_ := set $localRealms $t.realm true -}}
  {{- end -}}
{{- end -}}
{{- range $realm, $users := $byRealm -}}
  {{- if not (hasKey $localRealms $realm) -}}
    {{- fail (printf "localLoginUsers.%s: %q is not the realm of a tenant with localLogin." $realm $realm) -}}
  {{- end -}}
  {{- $emails := dict -}}
  {{- range $i, $u := $users -}}
    {{- $at := printf "localLoginUsers.%s[%d]" $realm $i -}}
    {{- if not (and (kindIs "map" $u) (regexMatch "^\\S+$" (toString ($u.id | default "")))) -}}
      {{- fail (printf "%s.id must be the external ID of the user: the login is looked up by it (idp_sub)." $at) -}}
    {{- end -}}
    {{- if not (regexMatch "^[^@\\s]+@[^@\\s]+$" (toString ($u.email | default ""))) -}}
      {{- fail (printf "%s.email must be an e-mail address: it is also the username." $at) -}}
    {{- end -}}
    {{- $email := lower $u.email -}}
    {{- if hasKey $emails $email -}}
      {{- fail (printf "%s.email %q is also in localLoginUsers.%s[%v]." $at $email $realm (get $emails $email)) -}}
    {{- end -}}
    {{- $_ := set $emails $email $i -}}
  {{- end -}}
{{- end -}}
{{- toYaml $byRealm -}}
{{- end -}}

{{/*
insight.tenantKeycloakUrl returns the Keycloak URL of a tenant:
<scheme of keycloak.hostname>://<host><path of keycloak.hostname>.
Input: dict "root" <$> "tenant" <entry>.
*/}}
{{- define "insight.tenantKeycloakUrl" -}}
{{- $base := urlParse (tpl (required "keycloak.hostname is required: each tenant realm serves its issuer on the tenant host under its path" .root.Values.keycloak.hostname) .root) -}}
{{- printf "%s://%s%s" $base.scheme .tenant.host $base.path -}}
{{- end -}}
