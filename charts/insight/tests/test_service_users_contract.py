from __future__ import annotations

import json
import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
ADMIN = "example-admin"
SERVICE_KEYS = {
    "clickhouse-presentation-password",
    "clickhouse-connectors-password",
    "clickhouse-identity-password",
    "clickhouse-reconcile-password",
    "clickhouse-v3-password",
    "clickhouse-v3-reader-password",
}

Chart = dict[tuple[str, str], dict]


def render(*args: str) -> Chart:
    result = subprocess.run(
        [
            "helm",
            "template",
            "contract",
            str(CHART),
            "-f",
            str(CHART / "tests/values.yaml"),
            "--set",
            f"clickhouse.username={ADMIN},global.insightV3Core.deploy=true,identityResolution.deploy=true",
            *args,
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    return {(doc["kind"], doc["metadata"]["name"]): doc for doc in yaml.safe_load_all(result.stdout) if doc}


@pytest.fixture(scope="module")
def chart() -> Chart:
    subprocess.run(["helm", "dependency", "build", str(CHART), "--skip-refresh"], check=True, capture_output=True)
    return render()


def is_hook(doc: dict) -> bool:
    return "helm.sh/hook" in (doc["metadata"].get("annotations") or {})


def env_of(doc: dict, container: int = 0) -> dict[str, dict]:
    pod = doc["spec"]["template"]["spec"]
    return {entry["name"]: entry for entry in pod["containers"][container]["env"]}


def test_no_workload_outside_a_hook_can_read_the_admin_password(chart: Chart) -> None:
    admin_password = chart["Secret", "insight-db-creds"]["stringData"]["clickhouse-password"]
    for (kind, name), doc in chart.items():
        if is_hook(doc) or (kind, name) == ("Secret", "insight-db-creds"):
            continue
        text = json.dumps(doc)
        assert '"key": "clickhouse-password"' not in text, f"{kind}/{name} should not read the admin password"
        assert admin_password not in text, f"{kind}/{name} should not carry the admin password"


@pytest.mark.parametrize(
    ("workload", "gear", "user", "key"),
    [
        (("Deployment", "contract-analytics"), "analytics", "presentation", "clickhouse-presentation-password"),
        (("Deployment", "contract-analytics"), "insight_v3_core", "insight_v3", "clickhouse-v3-password"),
        (
            ("Deployment", "contract-identity-resolution"),
            "identity_resolution",
            "insight_identity",
            "clickhouse-identity-password",
        ),
        (
            ("CronJob", "contract-identity-resolution-seed"),
            "identity_resolution",
            "insight_identity",
            "clickhouse-identity-password",
        ),
    ],
)
def test_each_service_pod_logs_in_as_its_own_user_by_secret_reference(
    chart: Chart, workload: tuple[str, str], gear: str, user: str, key: str
) -> None:
    """A change of login changes the pod template, so an upgrade rolls the pods."""
    doc = chart[workload]
    pod = (
        doc["spec"]["template"]["spec"]
        if doc["kind"] == "Deployment"
        else doc["spec"]["jobTemplate"]["spec"]["template"]["spec"]
    )
    env = {entry["name"]: entry for entry in pod["containers"][0]["env"]}
    prefix = f"APP__gears__{gear}__config__"
    assert env[prefix + "clickhouse_user"]["value"] == user
    assert env[prefix + "clickhouse_password"]["valueFrom"]["secretKeyRef"] == {"name": "insight-db-creds", "key": key}


@pytest.mark.parametrize("secret", ["insight-analytics-config", "insight-identity-resolution-config"])
def test_the_config_secret_does_not_carry_a_second_login(chart: Chart, secret: str) -> None:
    assert not [
        k for k in chart["Secret", secret]["stringData"] if "clickhouse_user" in k or "clickhouse_password" in k
    ]


@pytest.mark.parametrize(
    ("override", "message"),
    [
        ("clickhouse.username=insight_v3", "clickhouse.username"),
        ("clickhouse.username=insight_v3_reader", "clickhouse.username"),
        ("analytics.v3.clickhouseReaderUsername=presentation", "clickhouseReaderUsername"),
        ("clickhouse.syncUser.username=insight_v3_reader", "syncUser.username"),
    ],
)
def test_a_name_shared_with_a_service_user_refuses_the_release(override: str, message: str) -> None:
    result = subprocess.run(
        ["helm", "template", "contract", str(CHART), "-f", str(CHART / "tests/values.yaml"), "--set", override],
        capture_output=True,
        text=True,
    )
    assert result.returncode != 0, f"should refuse {override}"
    assert message in result.stderr, result.stderr


def test_gitops_v3_without_the_pre_install_job_refuses_the_release() -> None:
    result = subprocess.run(
        [
            "helm",
            "template",
            "contract",
            str(CHART),
            "-f",
            str(CHART / "tests/values.yaml"),
            "--set",
            "global.insightV3Core.deploy=true,credentials.autoGenerate=false,clickhouse.createDatabases=false",
        ],
        capture_output=True,
        text=True,
    )
    assert result.returncode != 0
    assert "insight_v3" in result.stderr, result.stderr


@pytest.mark.parametrize(
    ("args", "pre", "post"), [([], "false", "true"), (["--set", "clickhouse.runMigrations=false"], "true", None)]
)
def test_disabled_v3_access_is_stripped_only_after_the_upgrade(args: list[str], pre: str, post: str | None) -> None:
    """A failed upgrade rolls back to pods that still need the grants."""
    chart = render(*args)
    assert env_of(chart["Job", "contract-clickhouse-databases"])["CLICKHOUSE_STRIP_DISABLED_ACCESS"]["value"] == pre
    if post is None:
        assert ("Job", "contract-clickhouse-migrate") not in chart
    else:
        assert env_of(chart["Job", "contract-clickhouse-migrate"])["CLICKHOUSE_STRIP_DISABLED_ACCESS"]["value"] == post


def test_the_custom_assistant_always_queries_as_its_reader(chart: Chart) -> None:
    data = chart["Secret", "insight-v3-core-config"]["stringData"]
    creds = chart["Secret", "insight-db-creds"]["stringData"]
    assert data["APP__gears__insight_v3_core__config__clickhouse_query_user"] == "insight_v3_reader"
    assert (
        data["APP__gears__insight_v3_core__config__clickhouse_query_password"] == creds["clickhouse-v3-reader-password"]
    )


def test_connectors_and_the_sweep_read_their_own_password(chart: Chart) -> None:
    connectors = env_of(chart["Deployment", "contract-connectors"])
    assert connectors["APP__gears__connectors__config__clickhouse_user"]["value"] == "insight_connectors"
    assert connectors["APP__gears__connectors__config__clickhouse_password"]["valueFrom"]["secretKeyRef"] == {
        "name": "insight-db-creds",
        "key": "clickhouse-connectors-password",
    }
    sweep = chart["CronWorkflow", "contract-reconcile-loop"]["spec"]["workflowSpec"]["templates"][0]["container"]
    env = {entry["name"]: entry for entry in sweep["env"]}
    assert env["RECONCILE_SWEEP_CLICKHOUSE_USERNAME"]["value"] == "insight_reconcile"
    assert env["RECONCILE_SWEEP_CLICKHOUSE_PASSWORD"]["valueFrom"]["secretKeyRef"] == {
        "name": "insight-db-creds",
        "key": "clickhouse-reconcile-password",
    }


def test_the_data_quality_run_uses_the_sync_user(chart: Chart) -> None:
    run = next(t for t in chart["WorkflowTemplate", "data-quality-test"]["spec"]["templates"] if t["name"] == "run")
    defaults = {p["name"]: p.get("default") for p in run["inputs"]["parameters"]}
    assert defaults["clickhouse_user"] == "insight_sync"
    env = {entry["name"]: entry for entry in run["script"]["env"]}
    assert env["CLICKHOUSE_PASSWORD"]["valueFrom"]["secretKeyRef"] == {
        "name": "insight-db-creds",
        "key": "clickhouse-sync-password",
    }


def test_the_pre_install_job_provisions_every_service_user_from_the_hook_twin(chart: Chart) -> None:
    creds = chart["Secret", "insight-db-creds"]["stringData"]
    twin = chart["Secret", "contract-clickhouse-service-users"]
    assert twin["stringData"] == {key: creds[key] for key in SERVICE_KEYS}
    databases = chart["Job", "contract-clickhouse-databases"]
    assert int(twin["metadata"]["annotations"]["helm.sh/hook-weight"]) < int(
        databases["metadata"]["annotations"]["helm.sh/hook-weight"]
    )
    assert "hook-succeeded" in twin["metadata"]["annotations"]["helm.sh/hook-delete-policy"]

    for job, source in [
        ("contract-clickhouse-databases", twin["metadata"]["name"]),
        ("contract-clickhouse-migrate", "insight-db-creds"),
    ]:
        env = env_of(chart["Job", job])
        for key in SERVICE_KEYS:
            variable = key.removesuffix("-password").upper().replace("-", "_") + "_PASSWORD"
            assert env[variable]["valueFrom"]["secretKeyRef"] == {"name": source, "key": key}, f"{job}: {variable}"


def test_gitops_mode_provisions_from_insight_db_creds() -> None:
    chart = render("--set", "credentials.autoGenerate=false")
    assert ("Secret", "contract-clickhouse-service-users") not in chart
    env = env_of(chart["Job", "contract-clickhouse-databases"])
    for key in SERVICE_KEYS:
        variable = key.removesuffix("-password").upper().replace("-", "_") + "_PASSWORD"
        assert env[variable]["valueFrom"]["secretKeyRef"] == {"name": "insight-db-creds", "key": key}
