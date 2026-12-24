"""One Keycloak realm per tenant, rendered from the top-level tenants value (#4455, #4384).

Each realm pins its own tenant, serves its issuer on the tenant host and holds
only the identity providers of that tenant. The render refuses an entry that
would put two tenants in one realm or leave a realm without sign-in.

Run: pytest charts/insight/tests
"""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
TWO_TENANTS = CHART.parents[1] / "deploy/compose/keycloak/tests/two-tenants.values.yaml"
REALMS = "templates/keycloak-tenant-realms.yaml"
JOB = "templates/keycloak-config-job.yaml"


@pytest.fixture(scope="session")
def chart_dependencies() -> None:
    result = subprocess.run(
        ["helm", "dependency", "update", str(CHART)], capture_output=True, text=True, timeout=300, check=False
    )
    assert result.returncode == 0, result.stderr


def _helm(template: str, *overrides: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            "helm", "template", "contract-test", str(CHART),
            "--values", str(CHART / "tests" / "values.yaml"),
            *overrides,
            "--show-only", template,
        ],
        capture_output=True, text=True, timeout=300, check=False,
    )  # fmt: skip


def _render(template: str, *overrides: str) -> dict:
    result = _helm(template, *overrides)
    assert result.returncode == 0, result.stderr
    return yaml.safe_load(result.stdout)


def _realms() -> dict[str, dict]:
    data = _render(REALMS, "--values", str(TWO_TENANTS))["data"]
    return {name.removesuffix(".yaml"): yaml.safe_load(body) for name, body in data.items()}


def _tenants() -> list[dict]:
    return yaml.safe_load(TWO_TENANTS.read_text())["tenants"]


def _container(job: dict) -> dict:
    return job["spec"]["template"]["spec"]["containers"][0]


def _env(job: dict) -> dict[str, str]:
    return {e["name"]: e.get("value", "") for e in _container(job)["env"]}


def test_each_tenant_gets_a_realm_that_pins_only_its_tenant(chart_dependencies: None) -> None:
    realms = _realms()

    assert sorted(realms) == sorted(t["realm"] for t in _tenants())
    for tenant in _tenants():
        realm = realms[tenant["realm"]]
        pins = {
            m["identityProviderAlias"]: m["config"]["attribute.value"]
            for m in realm["identityProviderMappers"]
            if m["identityProviderMapper"] == "hardcoded-attribute-idp-mapper"
            and m["config"]["attribute"] == "tenant_id"
        }
        aliases = [idp["alias"] for idp in tenant["identityProviders"]]
        assert realm["attributes"]["insightTenantId"] == tenant["tenantId"], tenant["realm"]
        assert pins == dict.fromkeys(aliases, tenant["tenantId"]), tenant["realm"]
        assert [idp["alias"] for idp in realm["identityProviders"]] == aliases, tenant["realm"]


def test_each_realm_serves_on_the_tenant_host(chart_dependencies: None) -> None:
    realms = _realms()

    for tenant in _tenants():
        realm = realms[tenant["realm"]]
        client = next(c for c in realm["clients"] if c["clientId"] == "insight-authenticator")
        assert realm["attributes"]["frontendUrl"] == f"https://{tenant['host']}/kc", tenant["realm"]
        assert client["redirectUris"] == [f"https://{tenant['host']}/auth/callback"], tenant["realm"]


def test_each_token_names_the_identity_provider_of_its_login(chart_dependencies: None) -> None:
    for realm in _realms().values():
        (scope,) = [s for s in realm["clientScopes"] if s["name"] == "insight"]
        (mapper,) = [m for m in scope["protocolMappers"] if m["name"] == "idp_alias"]
        assert mapper["protocolMapper"] == "oidc-usersessionmodel-note-mapper", realm["realm"]
        assert mapper["config"]["user.session.note"] == "identity_provider", realm["realm"]
        assert mapper["config"]["claim.name"] == "idp_alias", realm["realm"]
        assert mapper["config"]["id.token.claim"] == "true", realm["realm"]


def _idp_mappers(realm: dict, alias: str) -> dict[str, dict]:
    return {m["name"]: m for m in realm["identityProviderMappers"] if m["identityProviderAlias"] == alias}


def test_each_provider_stamps_its_upstream_id_from_the_field_its_profile_carries(chart_dependencies: None) -> None:
    realm = _realms()["tenant-b"]

    oidc = _idp_mappers(realm, "upstream")["idp-sub"]
    assert oidc["identityProviderMapper"] == "oidc-user-attribute-idp-mapper"
    assert (oidc["config"]["claim"], oidc["config"]["user.attribute"]) == ("sub", "idp_sub")

    github = _idp_mappers(realm, "github")["idp-sub"]
    assert github["identityProviderMapper"] == "github-user-attribute-mapper"
    assert (github["config"]["jsonField"], github["config"]["userAttribute"]) == ("id", "idp_sub")
    assert github["config"]["syncMode"] == "FORCE"


def test_each_token_names_the_provider_that_wrote_its_upstream_id(chart_dependencies: None) -> None:
    for realm in _realms().values():
        for idp in realm["identityProviders"]:
            stamp = _idp_mappers(realm, idp["alias"])["idp-sub-alias"]
            assert stamp["identityProviderMapper"] == "hardcoded-attribute-idp-mapper", idp["alias"]
            assert stamp["config"] == {
                "syncMode": "FORCE",
                "attribute": "idp_sub_alias",
                "attribute.value": idp["alias"],
            }, idp["alias"]
        (scope,) = [s for s in realm["clientScopes"] if s["name"] == "insight"]
        (claim,) = [m for m in scope["protocolMappers"] if m["name"] == "idp_sub_alias"]
        assert claim["config"]["user.attribute"] == "idp_sub_alias", realm["realm"]
        assert claim["config"]["id.token.claim"] == "true", realm["realm"]


def _flow(realm: dict, alias: str) -> list[str]:
    (flow,) = [f for f in realm["authenticationFlows"] if f["alias"] == alias]
    return [e["authenticator"] for e in flow["authenticationExecutions"]]


def test_the_browser_flow_has_no_password_form(chart_dependencies: None) -> None:
    for realm in _realms().values():
        assert realm["loginTheme"] == "insight", realm["realm"]
        assert realm["browserFlow"] == "insight-tenant-browser", realm["realm"]
        assert _flow(realm, realm["browserFlow"]) == [
            "auth-cookie",
            "identity-provider-redirector",
            "auth-username-password-form",
        ], realm["realm"]
        assert all(idp["hideOnLogin"] is False for idp in realm["identityProviders"]), realm["realm"]


def test_a_tenant_with_one_provider_redirects_to_it_and_with_more_to_none(chart_dependencies: None) -> None:
    realms = _realms()

    assert realms["tenant-a"]["authenticatorConfig"] == [
        {"alias": "insight-tenant-default-idp", "config": {"defaultProvider": "upstream"}}
    ]
    assert "authenticatorConfig" not in realms["tenant-b"]
    for realm in realms.values():
        (flow,) = [f for f in realm["authenticationFlows"] if f["alias"] == realm["browserFlow"]]
        configs = [e.get("authenticatorConfig") for e in flow["authenticationExecutions"]]
        expected = ["insight-tenant-default-idp"] if "authenticatorConfig" in realm else []
        assert [c for c in configs if c] == expected, realm["realm"]


def test_first_sign_in_links_an_account_by_e_mail_only_for_a_trusted_provider(chart_dependencies: None) -> None:
    realm = yaml.safe_load(
        _render(REALMS, "--values", str(TWO_TENANTS), "--set", "tenants[1].identityProviders[3].trustEmail=true")[
            "data"
        ]["tenant-b.yaml"]
    )

    flows = {idp["alias"]: idp["firstBrokerLoginFlowAlias"] for idp in realm["identityProviders"]}
    assert flows == {
        "upstream": "insight-tenant-first-broker-login",
        "partner": "insight-tenant-first-broker-login-link",
        "outsider": "insight-tenant-first-broker-login",
        "github": "insight-tenant-first-broker-login-link",
    }
    assert _flow(realm, "insight-tenant-first-broker-login") == ["idp-create-user-if-unique"]
    assert _flow(realm, "insight-tenant-first-broker-login-link") == ["idp-create-user-if-unique", "idp-auto-link"]


def test_the_client_allows_offline_access_that_ends_with_the_session(chart_dependencies: None) -> None:
    for realm in _realms().values():
        client = next(c for c in realm["clients"] if c["clientId"] == "insight-authenticator")
        assert client["optionalClientScopes"] == ["offline_access"], realm["realm"]
        assert realm["offlineSessionMaxLifespanEnabled"] is True, realm["realm"]
        assert realm["offlineSessionMaxLifespan"] == 28800, realm["realm"]


def test_a_user_without_a_name_gets_no_profile_form(chart_dependencies: None) -> None:
    for realm in _realms().values():
        (component,) = realm["components"]["org.keycloak.userprofile.UserProfileProvider"]
        profile = json.loads(component["config"]["kc.user.profile.config"][0])
        required = {a["name"] for a in profile["attributes"] if a.get("required")}
        assert required == {"email"}, realm["realm"]
        assert {a["name"] for a in profile["attributes"]} == {"username", "email", "firstName", "lastName"}
        assert profile["unmanagedAttributePolicy"] == "ADMIN_EDIT", realm["realm"]
        email = next(a for a in profile["attributes"] if a["name"] == "email")
        assert email["permissions"]["edit"] == ["admin"], realm["realm"]
        actions = {a["alias"]: a["enabled"] for a in realm["requiredActions"]}
        assert actions == {"VERIFY_PROFILE": False, "UPDATE_PASSWORD": False}, realm["realm"]


def test_each_realm_links_by_e_mail_only_and_has_no_password_lockout(chart_dependencies: None) -> None:
    for realm in _realms().values():
        assert realm["sslRequired"] == "external", realm["realm"]
        assert realm["registrationEmailAsUsername"] is True, realm["realm"]
        assert realm["bruteForceProtected"] is False, realm["realm"]


def test_each_tenant_names_its_own_authenticator_client_secret(chart_dependencies: None) -> None:
    realms = _realms()

    for tenant in _tenants():
        client = next(c for c in realms[tenant["realm"]]["clients"] if c["clientId"] == "insight-authenticator")
        name = tenant.get("clientSecretEnv", "INSIGHT_AUTHENTICATOR_CLIENT_SECRET")
        assert client["secret"] == f"$(env:{name})", tenant["realm"]


def test_a_provider_links_no_account_by_e_mail_unless_asked(chart_dependencies: None) -> None:
    for realm in _realms().values():
        trusted = [idp["alias"] for idp in realm["identityProviders"] if idp["trustEmail"] is not False]
        assert trusted == (["partner"] if realm["realm"] == "tenant-b" else []), realm["realm"]

    realm = _render(REALMS, "--values", str(TWO_TENANTS), "--set", "tenants[0].identityProviders[0].trustEmail=true")[
        "data"
    ]["tenant-a.yaml"]
    assert yaml.safe_load(realm)["identityProviders"][0]["trustEmail"] is True


def test_the_job_applies_the_tenant_realms_only(chart_dependencies: None) -> None:
    job = _render(JOB, "--values", str(TWO_TENANTS))

    assert "INSIGHT_TENANT_ID" not in _env(job)
    assert _env(job)["IMPORT_FILES_LOCATIONS"] == "/tenant-realms/*.yaml"
    assert _env(job)["IMPORT_MANAGED_COMPONENT"] == "no-delete"
    assert _env(job)["IMPORT_MANAGED_SUB_COMPONENT"] == "no-delete"
    mounts = {m["name"]: m["mountPath"] for m in _container(job)["volumeMounts"]}
    assert mounts == {"tenant-realms": "/tenant-realms"}
    assert [v["name"] for v in job["spec"]["template"]["spec"]["volumes"]] == ["tenant-realms"]


def test_the_job_keeps_a_component_policy_the_install_sets(chart_dependencies: None) -> None:
    job = _render(
        JOB,
        "--values", str(TWO_TENANTS),
        "--set", "keycloakConfig.extraEnv[0].name=IMPORT_MANAGED_COMPONENT",
        "--set", "keycloakConfig.extraEnv[0].value=full",
    )  # fmt: skip

    names = [e["name"] for e in _container(job)["env"]]
    assert names.count("IMPORT_MANAGED_COMPONENT") == 1
    assert _env(job)["IMPORT_MANAGED_COMPONENT"] == "full"
    assert _env(job)["IMPORT_MANAGED_SUB_COMPONENT"] == "no-delete"


LOCAL_LOGIN = TWO_TENANTS.with_name("local-login.values.yaml")


def _local_realm(*overrides: str) -> dict:
    (realm,) = _realms_of("--values", str(LOCAL_LOGIN), *overrides).values()
    return realm


def _realms_of(*overrides: str) -> dict[str, dict]:
    config_map = _render(REALMS, *overrides)
    return {name: yaml.safe_load(body) for name, body in config_map["data"].items()}


def test_a_local_login_realm_holds_its_users_under_its_own_tenant(chart_dependencies: None) -> None:
    realm = _local_realm()

    assert "loginTheme" not in realm
    assert realm["attributes"]["insightLocalLogin"] == "true"
    assert realm["identityProviders"] == []
    (user,) = realm["users"]
    assert user["username"] == user["email"] == "local.user@example.com"
    assert user["attributes"]["tenant_id"] == ["eeeeeeee-0000-4000-8000-00000000000e"]
    assert user["attributes"]["idp_sub"] == ["11111111-0000-4000-8000-000000000001"]
    assert user["credentials"] == [{"type": "password", "value": "$(env:GUARD_LOCAL_PASSWORD)", "temporary": False}]


def test_a_local_login_with_one_provider_does_not_redirect_to_it(chart_dependencies: None) -> None:
    idp = yaml.safe_load(TWO_TENANTS.read_text())["tenants"][0]["identityProviders"][0]
    realm = _local_realm("--set-json", f"tenants[0].identityProviders={json.dumps([idp])}")

    assert "authenticatorConfig" not in realm
    assert [i["alias"] for i in realm["identityProviders"]] == ["upstream"]


def test_a_realm_without_local_login_has_no_users(chart_dependencies: None) -> None:
    for realm in _realms().values():
        assert not realm.get("users"), realm["realm"]
        assert realm["loginTheme"] == "insight", realm["realm"]


@pytest.mark.parametrize(
    ("overrides", "message"),
    [
        (["--set", "keycloakConfig.allowLocalLogin=false"], "localLogin needs keycloakConfig.allowLocalLogin: true"),
        (["--set", "tenants[0].localLogin.passwordEnv=not-a-name"], "localLogin.passwordEnv must be"),
        (["--set", "localLoginUsers.other[0].id=x"], 'localLoginUsers.other: "other" is not the realm'),
        (["--set", "localLoginUsers.tenant-local[0].id="], "localLoginUsers.tenant-local[0].id must be"),
        (["--set", "localLoginUsers.tenant-local[0].email=not-an-email"], "email must be an e-mail address"),
        (["--set-json", "tenants[0].localLogin=null"], "has no sign-in"),
    ],
)
def test_the_chart_refuses_a_broken_local_login(overrides: list[str], message: str) -> None:
    result = _helm(REALMS, "--values", str(LOCAL_LOGIN), *overrides)

    assert result.returncode != 0, f"should refuse: {overrides}"
    assert message in result.stderr, result.stderr


TENANT_A = "tenants[0]"
TENANT_B = "tenants[1]"


@pytest.mark.parametrize(
    ("override", "message"),
    [
        (f"{TENANT_B}.realm=tenant-a", 'tenants[1].realm "tenant-a" is also in'),
        (f"{TENANT_B}.tenantId=aaaaaaaa-0000-4000-8000-00000000000a", "tenants[1].tenantId"),
        (f"{TENANT_B}.host=tenant-a.insight.example", "tenants[1].host"),
        (f"{TENANT_A}.tenantId=AAAAAAAA-0000-4000-8000-00000000000A", "must be a lowercase UUID"),
        (f"{TENANT_A}.realm=master", "must not be master"),
        (f"{TENANT_A}.host=https://tenant-a.insight.example", "without a scheme or a path"),
        (f"{TENANT_A}.identityProviders=null", "has no sign-in"),
        (f"{TENANT_B}.identityProviders[1].alias=upstream", "is used twice in realm"),
        (f"{TENANT_A}.identityProviders[0].providerId=", "providerId must be oidc, keycloak-oidc or github"),
        (f"{TENANT_A}.identityProviders[0].providerId=google", "providerId must be oidc, keycloak-oidc or github"),
        (f"{TENANT_A}.clientSecretEnv=not-a-name", "must be an environment variable name"),
        (f"{TENANT_A}.identityProviders[0].config.clientSecret=plain-text", "config.clientSecret must be a $(env:VAR)"),
        (
            f"{TENANT_A}.identityProviders[0].config.clientSecret=$(env:OK) tail",
            "config.clientSecret must be a $(env:VAR)",
        ),
        (f"{TENANT_A}.identityProviders[0].sourceType=", "identityProviders[0].sourceType must be a non-empty name"),
        (f"{TENANT_A}.identityProviders[0].trustEmail=null", "trustEmail must be true or false"),
        (
            f"{TENANT_A}.admins[0].idp=partner",
            'admins[0].idp "partner" is not an identity provider alias of realm "tenant-a"',
        ),
        (f"{TENANT_A}.admins[0].idp=", "is not an identity provider alias"),
        (f"{TENANT_A}.admins[0].externalId=", "admins[0].externalId must be the value of the idpSubClaim"),
        (f"{TENANT_A}.admins[0].externalId=12345", "a quoted string without spaces"),
        (f"{TENANT_A}.admins[0].externalId=two words", "a quoted string without spaces"),
        (f"{TENANT_A}.admins[0].owner=yes", "admins[0].owner must be true or false"),
        (
            f"{TENANT_A}.admins[1].idp=upstream,{TENANT_A}.admins[1].externalId=tenant-a-admin",
            'admins[1] repeats admin "upstream/tenant-a-admin"',
        ),
    ],
)
def test_the_render_refuses_a_tenant_that_breaks_the_realm_contract(
    chart_dependencies: None, override: str, message: str
) -> None:
    result = _helm(REALMS, "--values", str(TWO_TENANTS), "--set", override)

    assert result.returncode != 0, f"should reject: {override}"
    assert message in result.stderr, f"{override}: {result.stderr}"


@pytest.mark.parametrize(
    ("override", "message"),
    [
        ("keycloakConfig.tenants=[]", "keycloakConfig.tenants is removed"),
        ("authenticator.oidc.brokeredIdps={}", "authenticator.oidc.brokeredIdps is removed"),
    ],
)
def test_the_render_refuses_the_removed_tenant_keys(chart_dependencies: None, override: str, message: str) -> None:
    for template in (REALMS, "templates/secrets.yaml"):
        result = _helm(template, "--values", str(TWO_TENANTS), "--set-json", override)

        assert result.returncode != 0, f"should reject {override} in {template}"
        assert message in result.stderr, f"{override}: {result.stderr}"


def test_an_admin_of_one_tenant_names_a_provider_of_that_tenant_only(chart_dependencies: None) -> None:
    admins_b = "tenants[1].admins[0].idp=github,tenants[1].admins[0].externalId=4242"

    assert _helm(REALMS, "--values", str(TWO_TENANTS), "--set-string", admins_b).returncode == 0
    result = _helm(REALMS, "--values", str(TWO_TENANTS), "--set-string", admins_b.replace("tenants[1]", "tenants[0]"))
    assert result.returncode != 0, "tenant A has no github provider"
    assert 'idp "github" is not an identity provider alias of realm "tenant-a"' in result.stderr, result.stderr
