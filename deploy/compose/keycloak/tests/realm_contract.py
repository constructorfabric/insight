"""Static tenant contract of one broker realm file (ADR-0003, #4455).

A realm belongs to exactly one tenant: `attributes.insightTenantId` holds its
UUID, and every identity provider of the realm pins that UUID as the
`tenant_id` user attribute. No mapper takes the tenant from upstream claims,
and no group carries one.
Each provider stamps its upstream ID as `idp_sub` and its own alias as
`idp_sub_alias` on every login, so a token pairs the ID with its provider.

The browser flow has no password form, and each provider is reachable: a realm
with one provider redirects to it, a realm with more shows their buttons on the
login page of the insight theme.

A realm with a local login (`attributes.insightLocalLogin`, test stands only)
keeps the stock password form. Each of its users carries the realm tenant as
the `tenant_id` attribute. A realm without it has no users.
"""

import re

UUID = re.compile(r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
PIN_MAPPER = "hardcoded-attribute-idp-mapper"
TENANT_ATTRIBUTE = "tenant_id"
LOGIN_THEME = "insight"
COOKIE = "auth-cookie"
REDIRECTOR = "identity-provider-redirector"
# INVARIANT: renders login.ftl, where the insight theme draws no form.
PAGE = "auth-username-password-form"
FIRST_SIGN_IN_STEPS = ("idp-create-user-if-unique", "idp-auto-link")
LOCAL_LOGIN = "insightLocalLogin"


def _has_local_login(realm: dict) -> bool:
    return (realm.get("attributes") or {}).get(LOCAL_LOGIN) == "true"


def _writes_tenant(mapper: dict) -> bool:
    config = mapper.get("config") or {}
    return TENANT_ATTRIBUTE in (config.get("attribute"), config.get("user.attribute"))


def _is_pin(mapper: dict) -> bool:
    return (
        mapper.get("identityProviderMapper") == PIN_MAPPER
        and (mapper.get("config") or {}).get("attribute") == TENANT_ATTRIBUTE
    )


def _stamped_attribute(mapper: dict) -> str | None:
    config = mapper.get("config") or {}
    return config.get("user.attribute") or config.get("userAttribute")


def _stamps_own_alias(mapper: dict, alias: str) -> bool:
    config = mapper.get("config") or {}
    return (
        mapper.get("identityProviderMapper") == PIN_MAPPER
        and config.get("attribute") == "idp_sub_alias"
        and config.get("attribute.value") == alias
        and config.get("syncMode") == "FORCE"
    )


def _idp_violations(alias: str, mappers: list[dict], tenant: str | None) -> list[str]:
    problems = []
    pins = [m for m in mappers if _is_pin(m)]
    if len(pins) != 1:
        problems.append(f"idp '{alias}': expected exactly one tenant pin mapper, found {len(pins)}")
    for pin in pins:
        value = (pin.get("config") or {}).get("attribute.value")
        if tenant is not None and value != tenant:
            problems.append(f"idp '{alias}': pins tenant {value!r}, the realm tenant is {tenant!r}")
    for mapper in mappers:
        if _writes_tenant(mapper) and not _is_pin(mapper):
            problems.append(f"idp '{alias}': mapper '{mapper.get('name')}' takes the tenant from the upstream")
    if not any(_stamped_attribute(m) == "idp_sub" for m in mappers):
        problems.append(f"idp '{alias}': no mapper stamps the idp_sub attribute")
    if not any(_stamps_own_alias(m, alias) for m in mappers):
        problems.append(f"idp '{alias}': no mapper stamps its alias as the idp_sub_alias attribute")
    return problems


def realm_violations(realm: dict) -> list[str]:
    problems = []

    tenant = (realm.get("attributes") or {}).get("insightTenantId")
    if not isinstance(tenant, str) or not UUID.match(tenant):
        problems.append(f"realm pins no lowercase UUID tenant in attributes.insightTenantId: {tenant!r}")
        tenant = None

    mappers = realm.get("identityProviderMappers") or []
    aliases = {idp.get("alias", "?") for idp in realm.get("identityProviders") or []}
    for alias in sorted(aliases):
        mine = [m for m in mappers if m.get("identityProviderAlias") == alias]
        problems += _idp_violations(alias, mine, tenant)
    for mapper in mappers:
        if mapper.get("identityProviderAlias") not in aliases:
            problems.append(f"mapper '{mapper.get('name')}': names no identity provider of the realm")

    for group in realm.get("groups") or []:
        if (group.get("attributes") or {}).get(TENANT_ATTRIBUTE):
            problems.append(f"group '{group.get('name')}': carries a tenant_id attribute")

    problems += _user_violations(realm, tenant)
    problems += _browser_flow_violations(realm, aliases)
    problems += _first_sign_in_violations(realm)
    for client in realm.get("clients") or []:
        if client.get("authenticationFlowBindingOverrides"):
            problems.append(f"client '{client.get('clientId')}': binds its own flow instead of the realm browser flow")
    return problems


def _user_violations(realm: dict, tenant: str | None) -> list[str]:
    users = realm.get("users") or []
    if users and not _has_local_login(realm):
        return [f"realm lists {len(users)} users but has no local login"]
    problems = []
    for user in users:
        pinned = (user.get("attributes") or {}).get(TENANT_ATTRIBUTE)
        if tenant is not None and pinned != [tenant]:
            problems.append(f"user '{user.get('username')}': tenant_id {pinned!r}, the realm tenant is {tenant!r}")
    return problems


def _flow(realm: dict, alias: str | None) -> dict | None:
    return next((f for f in realm.get("authenticationFlows") or [] if f.get("alias") == alias), None)


def _first_sign_in_violations(realm: dict) -> list[str]:
    problems = []
    for idp in realm.get("identityProviders") or []:
        alias = idp.get("firstBrokerLoginFlowAlias")
        flow = _flow(realm, alias)
        if flow is None:
            problems.append(f"idp '{idp.get('alias')}': first sign-in flow {alias!r} is not in the realm")
            continue
        steps = [e.get("authenticator") for e in flow.get("authenticationExecutions") or []]
        if [s for s in steps if s not in FIRST_SIGN_IN_STEPS]:
            problems.append(f"idp '{idp.get('alias')}': first sign-in steps {steps}, allowed are {FIRST_SIGN_IN_STEPS}")
        if "idp-auto-link" in steps and idp.get("trustEmail") is not True:
            problems.append(f"idp '{idp.get('alias')}': links accounts by e-mail but does not trust its e-mail")
        if idp.get("postBrokerLoginFlowAlias"):
            problems.append(f"idp '{idp.get('alias')}': runs a post sign-in flow")
    return problems


def _browser_flow_violations(realm: dict, aliases: set[str]) -> list[str]:
    name = realm.get("browserFlow")
    flow = _flow(realm, name)
    if flow is None:
        return [f"browser flow {name!r}: not defined in the realm, so Keycloak's own flow with a password form runs"]

    problems = []
    executions = flow.get("authenticationExecutions") or []
    steps = [e.get("authenticator") for e in executions]
    if any(e.get("requirement") != "ALTERNATIVE" for e in executions):
        problems.append(f"browser flow {name!r}: each step must be ALTERNATIVE")
    if [s for s in steps if s not in (COOKIE, REDIRECTOR, PAGE)]:
        problems.append(f"browser flow {name!r}: steps {steps}, allowed are {COOKIE}, {REDIRECTOR}, {PAGE}")
    local_login = _has_local_login(realm)
    if PAGE in steps and not local_login and realm.get("loginTheme") != LOGIN_THEME:
        problems.append(f"browser flow {name!r}: {PAGE} without the {LOGIN_THEME} theme shows a password form")
    if local_login and PAGE not in steps:
        problems.append(f"browser flow {name!r}: the realm has a local login but no {PAGE}")

    for idp in realm.get("identityProviders") or []:
        if idp.get("hideOnLogin"):
            problems.append(f"idp '{idp.get('alias')}': hidden on the login page")

    configs = {c.get("alias"): c.get("config") or {} for c in realm.get("authenticatorConfig") or []}
    defaults = [
        configs.get(e.get("authenticatorConfig"), {}).get("defaultProvider")
        for e in flow.get("authenticationExecutions") or []
        if e.get("authenticator") == REDIRECTOR
    ]
    defaults = [d for d in defaults if d]
    for default in defaults:
        if default not in aliases:
            problems.append(f"browser flow {name!r}: redirects to {default!r}, not a provider of the realm")
        if len(aliases) > 1:
            problems.append(f"browser flow {name!r}: redirects to {default!r}, the other providers are not reachable")
        if local_login:
            problems.append(f"browser flow {name!r}: redirects to {default!r}, the password form is not reachable")
    if not defaults and PAGE not in steps:
        problems.append(f"browser flow {name!r}: no redirect and no login page, so no provider is reachable")
    return problems
