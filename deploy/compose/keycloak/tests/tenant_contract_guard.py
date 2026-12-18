#!/usr/bin/env python3
"""Tenant contract guard: one Keycloak realm per tenant (ADR-0003, #4455).

Static part: every committed env realm file and every realm the chart renders
from two-tenants.values.yaml passes realm_contract.realm_violations, and the
check refuses the broken realms that broken_realms() builds.

Live part: boots quay.io/keycloak/keycloak with the login theme the chart
ships, serves an upstream realm, imports the two rendered tenant realms (env
placeholders substituted with synthetic values) and asserts:

1. issuer per host    -> each realm advertises https://<tenant host>/kc
2. login page         -> no password form; a tenant with one provider
                         redirects to it, a tenant with more lists every
                         provider of its tenant and no other
3. one e-mail, two    -> sign-ins to A, B, A give one user per realm; each
   tenants               token and user keeps the tenant of its realm; the
                         upstream user has no name and gets no profile form
4. no pin             -> token carries NO tenant_id (fail closed)
5. tenant group       -> does not change the token; the realm scan flags it
6. linked providers   -> an account linked to GitHub and to an OIDC provider
                         gets, on each login, the upstream ID of that provider
                         and its alias; GitHub gives its numeric profile `id`
7. offline_access     -> a sign-in that requests it gets an offline token
                         that ends with the realm's offline session lifespan
8. trusted e-mail     -> a first sign-in through a provider with trustEmail
                         links to the user with the same e-mail; through a
                         provider without it, the sign-in fails and links
                         nothing
9. local login        -> the realm from local-login.values.yaml shows a
                         password form; its user signs in with the password
                         and gets the tenant of the realm, its idp_sub and no
                         idp_alias; a wrong password gets no code

Requires docker, helm and PyYAML. Exit 0 = contract holds.
"""

# ruff: noqa: T201  — stdout IS this script's CI report.

import base64
import copy
import json
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Callable
from pathlib import Path

import yaml
from broker_browser import BrokerLoginError, Browser, Page
from fake_github import PROFILE as GITHUB_PROFILE
from realm_contract import realm_violations

REPO_ROOT = Path(__file__).resolve().parents[4]
CHART = REPO_ROOT / "charts/insight"
CHART_VALUES = CHART / "tests/values.yaml"
KEYCLOAK_CHART = REPO_ROOT / "src/backend/services/keycloak/helm"
TENANT_VALUES = Path(__file__).with_name("two-tenants.values.yaml")
LOCAL_VALUES = Path(__file__).with_name("local-login.values.yaml")
KC_IMAGE = "quay.io/keycloak/keycloak:26.8.3"
KC_PORT = 18086
BASE = f"http://127.0.0.1:{KC_PORT}/kc"
CONTAINER = "tenant-guard-kc"
NETWORK = "tenant-guard-net"
GITHUB_CONTAINER = "tenant-guard-github"
GITHUB_IMAGE = "python:3.13-alpine"
GITHUB_HOST = "github.guard.example"
GITHUB_PORT = 18087

PLACEHOLDER = re.compile(r"\$\(env:([A-Za-z_][A-Za-z0-9_]*)\)")
SYNTHETIC = {
    "INSIGHT_AUTHENTICATOR_CLIENT_SECRET": "guard-secret",
    "TENANT_B_AUTHENTICATOR_CLIENT_SECRET": "guard-secret-b",
    "GUARD_UPSTREAM_CLIENT_SECRET": "guard-upstream-secret",
    "GUARD_GITHUB_CLIENT_SECRET": "guard-github-secret",
    "GUARD_LOCAL_PASSWORD": "guard-local-password",
}
UPSTREAM_USER = {"username": "alice", "email": "alice@example.com", "password": "guard-password"}
TENANT_GROUP = "cccccccc-0000-4000-8000-00000000000c"
OTHER_TENANT = "dddddddd-0000-4000-8000-00000000000d"

Check = Callable[[str, bool, str], None]


def sh(*args: str) -> str:
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout


def render_tenant_realms(tenant_values: Path) -> list[dict]:
    rendered = sh(
        "helm", "template", "guard", str(CHART),
        "--values", str(CHART_VALUES), "--values", str(tenant_values),
        "--show-only", "templates/keycloak-tenant-realms.yaml",
    )  # fmt: skip
    configmap = yaml.safe_load(rendered)
    return [yaml.safe_load(doc) for _, doc in sorted(configmap["data"].items())]


def render_theme(theme_dir: Path) -> None:
    """Write the login theme as the Keycloak chart mounts it."""
    rendered = sh(
        "helm", "template", "guard", str(KEYCLOAK_CHART),
        "--set", "admin.existingSecret=kc-admin", "--set", "database.host=mariadb",
        "--set", "database.username=keycloak", "--set", "database.passwordSecret.name=kc-db",
        "--set", "database.passwordSecret.key=password", "--set", "hostname=https://example.test/kc",
        "--show-only", "templates/configmap-theme.yaml",
    )  # fmt: skip
    login = theme_dir / "login"
    login.mkdir(parents=True)
    for name, body in yaml.safe_load(rendered)["data"].items():
        (login / name).write_text(body)
        (login / name).chmod(0o644)
    # The Keycloak user of the image is not the owner of the directory.
    for directory in (theme_dir, login):
        directory.chmod(0o755)


def substitute(node):
    if isinstance(node, str):
        return PLACEHOLDER.sub(lambda m: SYNTHETIC[m.group(1)], node)
    if isinstance(node, list):
        return [substitute(v) for v in node]
    if isinstance(node, dict):
        return {k: substitute(v) for k, v in node.items()}
    return node


def broken_realms(realm: dict) -> dict[str, dict]:
    """Realms the static check must refuse, each made from a valid one."""
    alias = realm["identityProviders"][0]["alias"]

    def mutate(change: Callable[[dict], None]) -> dict:
        broken = copy.deepcopy(realm)
        change(broken)
        return broken

    def pins(r: dict) -> list[dict]:
        return [
            m for m in r["identityProviderMappers"]
            if m["identityProviderAlias"] == alias
            and m["identityProviderMapper"] == "hardcoded-attribute-idp-mapper"
            and m["config"]["attribute"] == "tenant_id"
        ]  # fmt: skip

    def alias_stamp(r: dict) -> dict:
        return next(
            m for m in r["identityProviderMappers"]
            if m["identityProviderAlias"] == alias and m["config"].get("attribute") == "idp_sub_alias"
        )  # fmt: skip

    def drop_pin(r: dict) -> None:
        r["identityProviderMappers"] = [m for m in r["identityProviderMappers"] if m not in pins(r)]

    def browser_flow(r: dict) -> dict:
        return next(f for f in r["authenticationFlows"] if f["alias"] == r["browserFlow"])

    def add_second_provider(r: dict) -> None:
        second = copy.deepcopy(r["identityProviders"][0]) | {"alias": "second"}
        r["identityProviders"].append(second)
        for mapper in [m for m in r["identityProviderMappers"] if m["identityProviderAlias"] == alias]:
            twin = copy.deepcopy(mapper) | {"identityProviderAlias": "second"}
            if twin["config"].get("attribute") == "idp_sub_alias":
                twin["config"]["attribute.value"] = "second"
            r["identityProviderMappers"].append(twin)

    def drop_page_and_redirect(r: dict) -> None:
        flow = browser_flow(r)
        flow["authenticationExecutions"] = [
            e for e in flow["authenticationExecutions"] if e["authenticator"] != "auth-username-password-form"
        ]
        for execution in flow["authenticationExecutions"]:
            execution.pop("authenticatorConfig", None)

    return {
        "idp pins another tenant": mutate(lambda r: pins(r)[0]["config"].update({"attribute.value": OTHER_TENANT})),
        "idp pins no tenant": mutate(drop_pin),
        "realm declares no tenant": mutate(lambda r: r["attributes"].pop("insightTenantId")),
        "idp stamps another alias": mutate(lambda r: alias_stamp(r)["config"].update({"attribute.value": "other"})),
        "idp stamps its alias once": mutate(lambda r: alias_stamp(r)["config"].update({"syncMode": "IMPORT"})),
        "tenant from an upstream claim": mutate(
            lambda r: r["identityProviderMappers"].append(
                {
                    "name": "tenant-from-claim",
                    "identityProviderAlias": alias,
                    "identityProviderMapper": "oidc-user-attribute-idp-mapper",
                    "config": {"claim": "tid", "user.attribute": "tenant_id"},
                }
            )
        ),
        "built-in browser flow": mutate(lambda r: r.update({"browserFlow": "browser"})),
        "password step in the flow": mutate(
            lambda r: browser_flow(r)["authenticationExecutions"].append(
                {"authenticator": "auth-username-form", "requirement": "ALTERNATIVE", "priority": 40}
            )
        ),
        "login page without the insight theme": mutate(lambda r: r.pop("loginTheme")),
        "redirect to another provider": mutate(
            lambda r: r["authenticatorConfig"][0]["config"].update({"defaultProvider": "other"})
        ),
        "redirect to one of several providers": mutate(add_second_provider),
        "provider hidden on the login page": mutate(lambda r: r["identityProviders"][0].update({"hideOnLogin": True})),
        "no provider reachable": mutate(drop_page_and_redirect),
        "page step disabled": mutate(
            lambda r: browser_flow(r)["authenticationExecutions"][-1].update({"requirement": "DISABLED"})
        ),
        "client binds its own browser flow": mutate(
            lambda r: r["clients"][0].update({"authenticationFlowBindingOverrides": {"browser": "browser"}})
        ),
        "first sign-in reviews the profile": mutate(
            lambda r: r["identityProviders"][0].update({"firstBrokerLoginFlowAlias": "first broker login"})
        ),
        "untrusted provider links by e-mail": mutate(
            lambda r: r["identityProviders"][0].update(
                {"firstBrokerLoginFlowAlias": "insight-tenant-first-broker-login-link"}
            )
        ),
    }


def broken_local_realms(realm: dict) -> dict[str, dict]:
    """Local-login realms the static check must refuse, each made from a valid one."""

    def mutate(change: Callable[[dict], None]) -> dict:
        broken = copy.deepcopy(realm)
        change(broken)
        return broken

    def redirect_to_provider(r: dict) -> None:
        r["identityProviders"] = [{"alias": "sso", "firstBrokerLoginFlowAlias": "insight-tenant-first-broker-login"}]
        flow = next(f for f in r["authenticationFlows"] if f["alias"] == r["browserFlow"])
        redirector = next(
            e for e in flow["authenticationExecutions"] if e["authenticator"] == "identity-provider-redirector"
        )
        redirector["authenticatorConfig"] = "default-idp"
        r["authenticatorConfig"] = [{"alias": "default-idp", "config": {"defaultProvider": "sso"}}]

    return {
        "local user of another tenant": mutate(
            lambda r: r["users"][0]["attributes"].update({"tenant_id": [OTHER_TENANT]})
        ),
        "local user with no tenant": mutate(lambda r: r["users"][0]["attributes"].pop("tenant_id")),
        "users without a local login": mutate(lambda r: r["attributes"].pop("insightLocalLogin")),
        "local login redirects to a provider": mutate(redirect_to_provider),
    }


def static_checks(check: Check, tenant_realms: list[dict], local_realm: dict) -> None:
    env_realm_files = sorted(REPO_ROOT.glob("deploy/gitops/environments/*/keycloak/realms/*"))
    check(
        "no-env-realm-file",
        not env_realm_files,
        str([str(f.relative_to(REPO_ROOT)) for f in env_realm_files] or "the chart renders every realm from tenants"),
    )

    for realm in [*tenant_realms, local_realm]:
        problems = realm_violations(realm)
        check(f"static(chart realm {realm['realm']})", not problems, str(problems or "contract holds"))

    for case, broken in broken_realms(tenant_realms[0]).items():
        problems = realm_violations(broken)
        check(f"refuses({case})", bool(problems), str(problems or "accepted a broken realm"))

    for case, broken in broken_local_realms(local_realm).items():
        problems = realm_violations(broken)
        check(f"refuses({case})", bool(problems), str(problems or "accepted a broken realm"))


def request(path: str, method: str = "GET", body=None, form: dict[str, str] | None = None, token: str | None = None):
    headers = {"Content-Type": "application/x-www-form-urlencoded" if form else "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    data = urllib.parse.urlencode(form).encode() if form else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(f"{BASE}{path}", method=method, headers=headers, data=data)
    # URLs are module constants targeting the throwaway 127.0.0.1 Keycloak.
    # nosemgrep: python.lang.security.audit.dynamic-urllib-use-detected.dynamic-urllib-use-detected
    with urllib.request.urlopen(req, timeout=30) as resp:
        payload = resp.read()
        return json.loads(payload) if payload else None


class Admin:
    def __init__(self) -> None:
        self.token = request(
            "/realms/master/protocol/openid-connect/token",
            method="POST",
            form={"grant_type": "password", "client_id": "admin-cli", "username": "admin", "password": "admin"},
        )["access_token"]

    def call(self, path: str, method: str = "GET", body=None):
        return request(path, method, body, token=self.token)

    def realm(self, realm: str, path: str, method: str = "GET", body=None):
        return self.call(f"/admin/realms/{realm}{path}", method, body)


def remove_containers() -> None:
    subprocess.run(["docker", "rm", "-f", CONTAINER, GITHUB_CONTAINER], capture_output=True, check=False)
    subprocess.run(["docker", "network", "rm", NETWORK], capture_output=True, check=False)


def start_fake_github() -> None:
    sh(
        "docker", "run", "-d", "--name", GITHUB_CONTAINER,
        "--network", NETWORK, "--network-alias", GITHUB_HOST,
        "-p", f"127.0.0.1:{GITHUB_PORT}:8080",
        "-v", f"{Path(__file__).with_name('fake_github.py')}:/srv/fake_github.py:ro",
        GITHUB_IMAGE, "python", "/srv/fake_github.py", "8080",
    )  # fmt: skip


def start_keycloak(theme_dir: Path) -> None:
    remove_containers()
    sh("docker", "network", "create", NETWORK)
    start_fake_github()
    sh(
        "docker", "run", "-d", "--name", CONTAINER, "--network", NETWORK,
        "-p", f"127.0.0.1:{KC_PORT}:{KC_PORT}",
        "-e", "KC_BOOTSTRAP_ADMIN_USERNAME=admin",
        "-e", "KC_BOOTSTRAP_ADMIN_PASSWORD=admin",
        "-e", f"KC_HTTP_PORT={KC_PORT}",
        "-e", "KC_HTTP_RELATIVE_PATH=/kc",
        "-v", f"{theme_dir}:/opt/keycloak/themes/insight:ro",
        KC_IMAGE, "start-dev",
    )  # fmt: skip
    deadline = time.monotonic() + 180
    while time.monotonic() < deadline:
        try:
            # nosemgrep: python.lang.security.audit.dynamic-urllib-use-detected.dynamic-urllib-use-detected, python.lang.security.audit.insecure-transport.urllib.insecure-urlopen.insecure-urlopen
            urllib.request.urlopen(f"{BASE}/realms/master/.well-known/openid-configuration", timeout=3)
            return
        except (urllib.error.URLError, OSError):
            time.sleep(3)
    raise TimeoutError("Keycloak did not come up")


def import_realms(admin: Admin, tenant_realms: list[dict]) -> None:
    admin.call(
        "/admin/realms",
        "POST",
        {
            "realm": "upstream",
            "enabled": True,
            "users": [
                {
                    "username": UPSTREAM_USER["username"],
                    "email": UPSTREAM_USER["email"],
                    "enabled": True,
                    "emailVerified": True,
                    "credentials": [{"type": "password", "value": UPSTREAM_USER["password"], "temporary": False}],
                }
            ],
            "clients": [
                {
                    "clientId": "broker",
                    "secret": SYNTHETIC["GUARD_UPSTREAM_CLIENT_SECRET"],
                    "publicClient": False,
                    "standardFlowEnabled": True,
                    "redirectUris": ["*"],
                }
            ],
        },
    )
    # The upstream user has no name: the upstream realm must not ask for one.
    verify_profile = admin.realm("upstream", "/authentication/required-actions/VERIFY_PROFILE")
    admin.realm(
        "upstream", "/authentication/required-actions/VERIFY_PROFILE", "PUT", verify_profile | {"enabled": False}
    )
    for realm in tenant_realms:
        admin.call("/admin/realms", "POST", substitute(realm))


def frontend(realm: dict) -> str:
    return realm["attributes"]["frontendUrl"]


def client_secret(realm: dict) -> str:
    secret = next(c for c in realm["clients"] if c["clientId"] == "insight-authenticator")["secret"]
    return substitute(secret)


def callback(realm: dict) -> str:
    return next(c for c in realm["clients"] if c["clientId"] == "insight-authenticator")["redirectUris"][0]


def login_page(browser: Browser, realm: dict, scope: str = "openid") -> Page | str:
    query = urllib.parse.urlencode(
        {
            "client_id": "insight-authenticator",
            "redirect_uri": callback(realm),
            "response_type": "code",
            "scope": scope,
            # A repeat sign-in goes through the provider again, not through the realm session.
            "prompt": "login",
        }
    )
    return browser.walk(
        f"{frontend(realm)}/realms/{realm['realm']}/protocol/openid-connect/auth?{query}", callback(realm)
    )


def in_realm(page: Page, realm: dict) -> bool:
    return f"/realms/{realm['realm']}/" in urllib.parse.urlsplit(page.url).path


def broker_sign_in(browser: Browser, realm: dict, alias: str, scope: str = "openid") -> dict:
    """Sign in to the realm through one provider and return the token response with the id_token claims."""
    step = login_page(browser, realm, scope)
    if not isinstance(step, Page):
        raise BrokerLoginError(f"{realm['realm']}: the login page redirected to {step}")
    if in_realm(step, realm):
        step = browser.walk(step.social_links()[alias], callback(realm))
    if isinstance(step, Page):
        action = step.login_form_action()
        if action is None:
            raise BrokerLoginError(f"stopped on a page with no login form: {step.url}")
        step = browser.walk(
            action, callback(realm), {"username": UPSTREAM_USER["username"], "password": UPSTREAM_USER["password"]}
        )
    if isinstance(step, Page):
        raise BrokerLoginError(f"{realm['realm']}: the broker login stopped on {step.url}")

    code = urllib.parse.parse_qs(urllib.parse.urlsplit(step).query)["code"][0]
    tokens = request(
        f"/realms/{realm['realm']}/protocol/openid-connect/token",
        "POST",
        form={
            "grant_type": "authorization_code",
            "code": code,
            "redirect_uri": callback(realm),
            "client_id": "insight-authenticator",
            "client_secret": client_secret(realm),
        },
    )
    payload = tokens["id_token"].split(".")[1]
    return tokens | {"claims": json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))}


def users_by_email(admin: Admin, realm: dict) -> list[dict]:
    return admin.realm(realm["realm"], f"/users?email={UPSTREAM_USER['email']}&exact=true")


def browser_for(tenant_realms: list[dict]) -> Browser:
    routes = {urllib.parse.urlsplit(frontend(r)).netloc: BASE for r in tenant_realms}
    routes[f"{GITHUB_HOST}:8080"] = f"http://127.0.0.1:{GITHUB_PORT}"
    return Browser(routes)


def live_tenant_checks(check: Check, admin: Admin, tenant_realms: list[dict]) -> None:
    browser = browser_for(tenant_realms)

    for realm in tenant_realms:
        name = realm["realm"]
        issuer = admin.call(f"/realms/{name}/.well-known/openid-configuration")["issuer"]
        check(f"issuer({name})", issuer == f"{frontend(realm)}/realms/{name}", issuer)

        page = login_page(browser_for(tenant_realms), realm)
        if not isinstance(page, Page):
            check(f"login-page({name})", False, f"ended at {page} with no page")
            continue
        aliases = sorted(idp["alias"] for idp in realm["identityProviders"])
        if len(aliases) == 1:
            check(f"login-page({name})", not in_realm(page, realm), f"one provider {aliases}: ended at {page.url}")
            continue
        shown = sorted(page.social_links())
        check(f"login-page({name})", shown == aliases, f"shows {shown}, the tenant has {aliases}")
        check(f"no-password-form({name})", page.login_form_action() is None, "the login page has no kc-form-login")

    first, second = tenant_realms
    sign_ins = [first, second, first]
    for realm in sign_ins:
        alias = realm["identityProviders"][0]["alias"]
        claims = broker_sign_in(browser, realm, alias)["claims"]
        tenant = realm["attributes"]["insightTenantId"]
        check(
            f"sign-in({realm['realm']})",
            claims.get("tenant_id") == tenant and claims.get("email") == UPSTREAM_USER["email"],
            f"tenant_id {claims.get('tenant_id')!r}, email {claims.get('email')!r}",
        )
        check(
            f"idp-alias({realm['realm']})",
            claims.get("idp_alias") == alias,
            f"idp_alias {claims.get('idp_alias')!r}, the login came through {alias!r}",
        )

    for realm in tenant_realms:
        users = users_by_email(admin, realm)
        tenants = [(u.get("attributes") or {}).get("tenant_id") for u in users]
        expected = [[realm["attributes"]["insightTenantId"]]]
        check(f"one-user-per-realm({realm['realm']})", tenants == expected, f"user tenants {tenants}")


def live_linked_provider_checks(check: Check, admin: Admin, realm: dict) -> None:
    name = realm["realm"]
    browser = browser_for([realm])
    (user,) = users_by_email(admin, realm)
    github_id = str(GITHUB_PROFILE["id"])
    admin.realm(
        name,
        f"/users/{user['id']}/federated-identity/github",
        "POST",
        {"identityProvider": "github", "userId": github_id, "userName": GITHUB_PROFILE["login"]},
    )
    upstream_id = admin.realm("upstream", f"/users?username={UPSTREAM_USER['username']}&exact=true")[0]["id"]

    for alias, upstream_sub in [("github", github_id), ("upstream", upstream_id), ("github", github_id)]:
        claims = broker_sign_in(browser, realm, alias)["claims"]
        pair = (claims.get("idp_alias"), claims.get("idp_sub_alias"), claims.get("idp_sub"))
        check(
            f"linked-provider({name}, {alias})",
            pair == (alias, alias, upstream_sub) and claims.get("sub") == user["id"],
            f"idp_alias, idp_sub_alias, idp_sub = {pair}, sub {claims.get('sub')!r}",
        )


def live_auto_link_check(check: Check, admin: Admin, realm: dict) -> None:
    (user,) = users_by_email(admin, realm)
    claims = broker_sign_in(browser_for([realm]), realm, "partner")["claims"]
    check(
        f"auto-link({realm['realm']})",
        claims.get("sub") == user["id"] and claims.get("idp_alias") == "partner",
        f"sub {claims.get('sub')!r}, the user with the e-mail is {user['id']!r}",
    )


def live_untrusted_link_check(check: Check, admin: Admin, realm: dict) -> None:
    (user,) = users_by_email(admin, realm)
    try:
        claims = broker_sign_in(browser_for([realm]), realm, "outsider")["claims"]
        outcome = f"signed in as {claims.get('sub')!r}"
    except BrokerLoginError as e:
        outcome = f"refused: {e}"[:160]
    links = [
        link["identityProvider"] for link in admin.realm(realm["realm"], f"/users/{user['id']}/federated-identity")
    ]
    users = users_by_email(admin, realm)
    check(
        f"untrusted-no-link({realm['realm']})",
        outcome.startswith("refused") and "outsider" not in links and len(users) == 1,
        f"{outcome}; links {sorted(links)}; users with the e-mail {len(users)}",
    )


def local_sign_in(browser: Browser, realm: dict, username: str, password: str) -> Page | str:
    page = login_page(browser, realm)
    if not isinstance(page, Page):
        raise BrokerLoginError(f"{realm['realm']}: the login page redirected to {page}")
    action = page.login_form_action()
    if action is None:
        raise BrokerLoginError(f"{realm['realm']}: the login page has no password form")
    return browser.walk(action, callback(realm), {"username": username, "password": password})


def live_local_login_checks(check: Check, realm: dict) -> None:
    name = realm["realm"]
    user = realm["users"][0]
    password = SYNTHETIC["GUARD_LOCAL_PASSWORD"]

    wrong = local_sign_in(browser_for([realm]), realm, user["username"], password + "-wrong")
    check(
        f"local-wrong-password({name})",
        isinstance(wrong, Page),
        f"ended at {wrong if isinstance(wrong, str) else wrong.url}",
    )

    step = local_sign_in(browser_for([realm]), realm, user["username"], password)
    if isinstance(step, Page):
        check(f"local-sign-in({name})", False, f"stopped on {step.url}")
        return
    code = urllib.parse.parse_qs(urllib.parse.urlsplit(step).query)["code"][0]
    tokens = request(
        f"/realms/{name}/protocol/openid-connect/token",
        "POST",
        form={
            "grant_type": "authorization_code",
            "code": code,
            "redirect_uri": callback(realm),
            "client_id": "insight-authenticator",
            "client_secret": client_secret(realm),
        },
    )
    payload = tokens["id_token"].split(".")[1]
    claims = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
    expected = (realm["attributes"]["insightTenantId"], user["attributes"]["idp_sub"][0], None, None)
    got = (claims.get("tenant_id"), claims.get("idp_sub"), claims.get("idp_alias"), claims.get("idp_sub_alias"))
    check(f"local-sign-in({name})", got == expected, f"tenant_id, idp_sub, idp_alias, idp_sub_alias = {got}")


def live_offline_access_check(check: Check, realm: dict) -> None:
    alias = realm["identityProviders"][0]["alias"]
    tokens = broker_sign_in(browser_for([realm]), realm, alias, scope="openid offline_access")
    refresh = tokens.get("refresh_token", "").split(".")[1]
    payload = json.loads(base64.urlsafe_b64decode(refresh + "=" * (-len(refresh) % 4)))
    lifespan = payload.get("exp", 0) - payload.get("iat", 0)
    check(
        f"offline-access({realm['realm']})",
        payload.get("typ") == "Offline" and 0 < lifespan <= realm["offlineSessionMaxLifespan"],
        f"refresh token type {payload.get('typ')!r}, lifespan {lifespan} s",
    )


def tenant_claim(admin: Admin, realm: str, client_id: str, user_id: str):
    path = f"/clients/{client_id}/evaluate-scopes/generate-example-id-token?userId={user_id}&scope=openid"
    return admin.realm(realm, path).get("tenant_id")


def tenant_bearing_groups(admin: Admin, realm: str) -> list[str]:
    groups = admin.realm(realm, "/groups?max=1000")
    return [
        g["name"] for g in groups if (admin.realm(realm, f"/groups/{g['id']}").get("attributes") or {}).get("tenant_id")
    ]


def live_claim_checks(check: Check, admin: Admin, realm: dict) -> None:
    name = realm["realm"]
    tenant = realm["attributes"]["insightTenantId"]

    check("clean-baseline", not tenant_bearing_groups(admin, name), "the tenant realm ships zero tenant groups")

    admin.realm(
        name,
        "/users",
        "POST",
        {"username": "guard@example.com", "email": "guard@example.com", "enabled": True, "emailVerified": True},
    )
    user = admin.realm(name, "/users?username=guard@example.com&exact=true")[0]["id"]
    client = admin.realm(name, "/clients?clientId=insight-authenticator")[0]["id"]

    claim = tenant_claim(admin, name, client, user)
    check("fail-closed", claim is None, f"no pinned attribute -> claim {claim!r}")

    u = admin.realm(name, f"/users/{user}")
    u["attributes"] = {"tenant_id": [tenant]}
    admin.realm(name, f"/users/{user}", "PUT", u)
    claim = tenant_claim(admin, name, client, user)
    check("pinned-tenant", claim == tenant and isinstance(claim, str), f"pinned attribute -> claim {claim!r}")

    admin.realm(name, "/groups", "POST", {"name": "tenant-group", "attributes": {"tenant_id": [TENANT_GROUP]}})
    group = {g["name"]: g["id"] for g in admin.realm(name, "/groups")}["tenant-group"]
    admin.realm(name, f"/users/{user}/groups/{group}", "PUT")
    claim = tenant_claim(admin, name, client, user)
    check("group-inert", claim == tenant, f"a tenant group must not change the token -> claim {claim!r}")
    check("group-policy-detected", bool(tenant_bearing_groups(admin, name)), "the realm scan flags the tenant group")


def main() -> int:
    failures: list[str] = []

    def check(name: str, ok: bool, detail: str) -> None:
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {detail}")
        if not ok:
            failures.append(name)

    sh("helm", "dependency", "build", str(CHART))
    tenant_realms = render_tenant_realms(TENANT_VALUES)
    (local_realm,) = render_tenant_realms(LOCAL_VALUES)
    static_checks(check, tenant_realms, local_realm)

    theme_dir = Path(tempfile.mkdtemp(prefix="tenant-guard-theme-"))
    render_theme(theme_dir)
    start_keycloak(theme_dir)
    try:
        admin = Admin()
        try:
            import_realms(admin, [*tenant_realms, local_realm])
        except urllib.error.HTTPError as e:
            check("realm-import", False, f"HTTP {e.code} {e.read()[:300]!r}")
            return 1
        live_tenant_checks(check, admin, tenant_realms)
        live_linked_provider_checks(check, admin, tenant_realms[1])
        live_auto_link_check(check, admin, tenant_realms[1])
        live_untrusted_link_check(check, admin, tenant_realms[1])
        live_offline_access_check(check, tenant_realms[0])
        live_claim_checks(check, admin, tenant_realms[0])
        live_local_login_checks(check, local_realm)
    finally:
        remove_containers()
        shutil.rmtree(theme_dir, ignore_errors=True)

    if failures:
        print(f"\ntenant-contract guard FAILED: {failures}")
        return 1
    print("\ntenant-contract guard OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
