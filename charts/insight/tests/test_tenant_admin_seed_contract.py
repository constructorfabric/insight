"""The seed-admins hook Job gives each admin in tenants[].admins the admin role of its tenant (#4384).

The Job runs after every install and upgrade. Its input lists each admin under
the source type the login looks it up by. The render refuses an admin that no
login can find, and the removed identityResolution.bootstrapAdminPersonId.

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
SEED = "templates/identity-resolution-seed-admins.yaml"
TENANT_A = "aaaaaaaa-0000-4000-8000-00000000000a"
TENANT_B = "bbbbbbbb-0000-4000-8000-00000000000b"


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


def _documents(*overrides: str) -> dict[str, dict]:
    result = _helm(SEED, *overrides)
    assert result.returncode == 0, result.stderr
    return {doc["kind"]: doc for doc in yaml.safe_load_all(result.stdout) if doc}


def _tenants() -> list[dict]:
    return yaml.safe_load(TWO_TENANTS.read_text())["tenants"]


def _values_file(tmp_path: Path, tenants: list[dict]) -> str:
    path = tmp_path / "tenants.values.yaml"
    path.write_text(yaml.safe_dump({"tenants": tenants}))
    return str(path)


def _seed_input(docs: dict[str, dict]) -> dict:
    return json.loads(docs["ConfigMap"]["data"]["tenant-admins.json"])


def _brokered(tenants: list[dict]) -> list[dict]:
    for tenant in tenants:
        for idp in tenant["identityProviders"]:
            idp["sourceType"] = f"{idp['alias']}-source"
            idp["externalIdClaim"] = "idp_sub"
    return tenants


def _without_provider_sources() -> list[str]:
    overrides = []
    for tenant, idp in [(0, 0), (1, 0), (1, 1), (1, 2), (1, 3)]:
        for field in ("sourceType", "externalIdClaim"):
            overrides += ["--set", f"tenants[{tenant}].identityProviders[{idp}].{field}=null"]
    return overrides


def test_an_install_without_admins_renders_no_seed(chart_dependencies: None) -> None:
    result = _helm(SEED)

    assert result.returncode != 0, "with no admins the template must render nothing"
    assert "could not find template" in result.stderr, result.stderr


def test_each_admin_is_seeded_under_the_source_type_of_the_login(chart_dependencies: None) -> None:
    docs = _documents("--values", str(TWO_TENANTS))

    assert _seed_input(docs) == {
        "tenants": [
            {
                "tenantId": TENANT_A,
                "admins": [{"sourceType": "corp-directory", "externalId": "tenant-a-admin", "owner": False}],
            }
        ]
    }


def test_the_provider_source_type_names_the_admin_of_a_brokered_install(
    chart_dependencies: None, tmp_path: Path
) -> None:
    tenants = _brokered(_tenants())
    tenants[1]["admins"] = [{"idp": "partner", "externalId": "tenant-b-admin"}]

    docs = _documents(
        "--values", str(TWO_TENANTS),
        "--values", _values_file(tmp_path, tenants),
    )  # fmt: skip

    assert _seed_input(docs) == {
        "tenants": [
            {
                "tenantId": TENANT_A,
                "admins": [{"sourceType": "upstream-source", "externalId": "tenant-a-admin", "owner": False}],
            },
            {
                "tenantId": TENANT_B,
                "admins": [{"sourceType": "partner-source", "externalId": "tenant-b-admin", "owner": False}],
            },
        ]
    }


def test_only_an_admin_with_the_owner_flag_is_seeded_as_an_owner(chart_dependencies: None, tmp_path: Path) -> None:
    tenants = _tenants()
    tenants[0]["admins"] = [
        {"idp": "upstream", "externalId": "first", "owner": True},
        {"idp": "upstream", "externalId": "second", "owner": False},
        {"idp": "upstream", "externalId": "third"},
    ]

    docs = _documents("--values", str(TWO_TENANTS), "--values", _values_file(tmp_path, tenants))

    seeded = {admin["externalId"]: admin["owner"] for admin in _seed_input(docs)["tenants"][0]["admins"]}
    assert seeded == {"first": True, "second": False, "third": False}


def test_the_job_runs_the_seed_after_every_install_and_upgrade(chart_dependencies: None) -> None:
    docs = _documents("--values", str(TWO_TENANTS))
    job = docs["Job"]
    pod = job["spec"]["template"]["spec"]
    container = pod["containers"][0]

    annotations = job["metadata"]["annotations"]
    assert annotations["helm.sh/hook"] == "post-install,post-upgrade"
    assert annotations["helm.sh/hook-delete-policy"] == "before-hook-creation"
    assert container["args"] == [
        "-c", "/app/config/insight.yaml",
        "seed-admins", "--file", "/app/tenant-admins/tenant-admins.json",
    ]  # fmt: skip
    assert container["image"].startswith("ghcr.io/constructorfabric/insight-identity-resolution:"), container["image"]
    mounted = {m["name"]: m["mountPath"] for m in container["volumeMounts"]}
    volumes = {v["name"]: v for v in pod["volumes"]}
    assert mounted["tenant-admins"] == "/app/tenant-admins"
    assert volumes["tenant-admins"]["configMap"]["name"] == docs["ConfigMap"]["metadata"]["name"]
    assert {"secretRef": {"name": "insight-identity-resolution-config"}} in container["envFrom"]
    assert container["securityContext"]["readOnlyRootFilesystem"] is True
    assert pod["securityContext"]["runAsUser"] == 10001
    assert pod["securityContext"]["runAsGroup"] == 10001
    assert pod["securityContext"]["fsGroup"] == 10001
    assert "data" in mounted, "the gears host needs a writable home_dir"


@pytest.mark.parametrize(
    ("case", "overrides", "message"),
    [
        (
            "the login looks up the e-mail, not the external ID",
            [
                "--set",
                "authenticator.oidc.resolveBy=email",
                "--set",
                "identityResolution.rosterSourceType=bamboohr",
                *_without_provider_sources(),
            ],  # fmt: skip
            "needs authenticator.oidc.resolveBy: external_id",
        ),
        (
            "no identity-resolution to run the seed",
            ["--set", "identityResolution.deploy=false"],
            "identityResolution.deploy must be true",
        ),
    ],
)
def test_an_admin_no_login_can_find_fails_the_render(
    chart_dependencies: None, case: str, overrides: list[str], message: str
) -> None:
    result = _helm(SEED, "--values", str(TWO_TENANTS), *overrides)

    assert result.returncode != 0, f"should refuse: {case}"
    assert message in result.stderr, f"{case}: {result.stderr}"


@pytest.mark.parametrize("value", ["", "019e27bc-dec0-7626-81a9-c5524662a6a9"])
def test_the_removed_bootstrap_admin_key_fails_the_render(chart_dependencies: None, value: str) -> None:
    result = _helm("templates/secrets.yaml", "--set-string", f"identityResolution.bootstrapAdminPersonId={value}")

    assert result.returncode != 0, f"a leftover bootstrapAdminPersonId={value!r} must fail the render"
    assert "identityResolution.bootstrapAdminPersonId is removed" in result.stderr, result.stderr
