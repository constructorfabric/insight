"""The gateway, the frontend, and the ClickHouse test pod stay above uid 10000.

Trivy KSV-0020 and KSV-0021 flag a user id or a group id at or below 10000.
The image user and the chart user are the same id. Each image has its own id.
"""

from __future__ import annotations

import os
import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

GATEWAY_ID = 10002
FRONTEND_ID = 10003
CLICKHOUSE_ID = 10004

HELM_FLAGS = [
    "--set", "existingSecret=dummy",
    "--set", "signingKeysSecret=dummy",
    "--set", "tlsDiscovery.issuerRef.name=dummy",
    "--set", "issuer=http://idp.invalid",
    "--set", "hostname=http://kc.invalid",
    "--set", "image.repository=ghcr.io/example/image",
    "--set", "image.tag=scan",
    "--set", "oidc.scopes=openid",
]

ID_FIELDS = ("runAsUser", "runAsGroup", "fsGroup")


def _field_values(text: str, field: str) -> list[int]:
    return [int(value) for value in re.findall(rf"{field}:\s*(\d+)", text)]


def _last_user(dockerfile: str) -> str:
    users = re.findall(r"^USER\s+(\S+)\s*$", dockerfile, re.M)
    if not users:
        raise AssertionError("Dockerfile has no USER instruction")
    return users[-1]


def _render(chart: Path) -> str:
    command = ["helm", "template", "scan", str(chart), *HELM_FLAGS]
    completed = subprocess.run(command, check=True, capture_output=True, text=True)
    return completed.stdout


def _service_block(compose: str, name: str) -> str:
    match = re.search(rf"^  {name}:\n(.*?)(?=^  \S|\Z)", compose, re.M | re.S)
    if match is None:
        raise AssertionError(f"compose has no service {name}")
    return match.group(1)


_SKIP_DIRS = {".git", "node_modules", "target", "dist", ".venv", "venv", "__pycache__"}
_USER_LINE = re.compile(
    r"^[ \t]*user:\s*[\"']?(?:\$\{[A-Za-z0-9_]+:-)?(\d+)(?::(?:\$\{[A-Za-z0-9_]+:-)?(\d+))?",
    re.M,
)

_GATEWAY_DOCKERFILE = (ROOT / "src/backend/services/gateway/Dockerfile").resolve()
_FRONTEND_DOCKERFILE = (ROOT / "src/frontend/Dockerfile").resolve()
_CLICKHOUSE_MANIFEST = (
    ROOT / "src/ingestion/reconcile-connectors/tests/live/clickhouse.yaml"
).resolve()
_COMPOSE = (ROOT / "docker-compose.yml").resolve()


def _walk_files():
    for directory, dirnames, filenames in os.walk(ROOT):
        dirnames[:] = [name for name in dirnames if name not in _SKIP_DIRS]
        for filename in filenames:
            yield Path(directory) / filename


def _last_numeric_user(text: str) -> int | None:
    users = re.findall(r"^USER\s+(\S+)\s*$", text, re.M)
    if not users or not users[-1].isdigit():
        return None
    return int(users[-1])


def _security_ids(text: str) -> set[int]:
    found: set[int] = set()
    for field in ID_FIELDS:
        found.update(_field_values(text, field))
    return found


def _user_ids(text: str) -> set[int]:
    found: set[int] = set()
    for match in _USER_LINE.finditer(text):
        found.add(int(match.group(1)))
        if match.group(2):
            found.add(int(match.group(2)))
    return found


def _dockerfile_users() -> dict[Path, int]:
    found: dict[Path, int] = {}
    for path in _walk_files():
        if path.name != "Dockerfile" and not path.name.endswith(".Dockerfile"):
            continue
        user = _last_numeric_user(path.read_text(encoding="utf-8"))
        if user is not None:
            found[path.resolve()] = user
    return found


def _chart_template_ids() -> dict[Path, set[int]]:
    found: dict[Path, set[int]] = {}
    for path in _walk_files():
        if path.name != "Chart.yaml":
            continue
        templates = path.parent / "templates"
        if not templates.is_dir():
            continue
        for template in templates.rglob("*"):
            if template.suffix not in {".yaml", ".yml"} or not template.is_file():
                continue
            ids = _security_ids(template.read_text(encoding="utf-8"))
            if ids:
                found[template.resolve()] = ids
    return found


def _test_manifest_ids(chart_templates: set[Path]) -> dict[Path, set[int]]:
    found: dict[Path, set[int]] = {}
    for path in _walk_files():
        if "tests" not in path.parts or path.suffix not in {".yaml", ".yml"}:
            continue
        if path in chart_templates or not path.is_file():
            continue
        ids = _security_ids(path.read_text(encoding="utf-8"))
        if ids:
            found[path.resolve()] = ids
    return found


def _compose_files() -> list[Path]:
    found: list[Path] = []
    for path in _walk_files():
        if path.name.startswith("docker-compose") and path.suffix in {".yml", ".yaml"}:
            found.append(path.resolve())
    return found


class HighUidTests(unittest.TestCase):
    def test_gateway_image_and_chart_use_one_id_above_10000(self) -> None:
        dockerfile = (ROOT / "src/backend/services/gateway/Dockerfile").read_text()
        chart = (ROOT / "src/backend/services/gateway/helm/templates/deployment.yaml").read_text()
        rendered = _render(ROOT / "src/backend/services/gateway/helm")

        self.assertEqual(_last_user(dockerfile), str(GATEWAY_ID))
        for field in ID_FIELDS:
            self.assertEqual(_field_values(chart, field), [GATEWAY_ID], field)
            self.assertEqual(_field_values(rendered, field), [GATEWAY_ID], field)

    def test_frontend_image_and_chart_use_one_id_above_10000(self) -> None:
        dockerfile = (ROOT / "src/frontend/Dockerfile").read_text()
        chart = (ROOT / "src/frontend/helm/templates/deployment.yaml").read_text()
        rendered = _render(ROOT / "src/frontend/helm")

        self.assertEqual(_last_user(dockerfile), str(FRONTEND_ID))
        for field in ID_FIELDS:
            self.assertEqual(_field_values(chart, field), [FRONTEND_ID], field)
            self.assertEqual(_field_values(rendered, field), [FRONTEND_ID], field)

    def test_clickhouse_test_pod_uses_an_id_above_10000(self) -> None:
        manifest = (
            ROOT / "src/ingestion/reconcile-connectors/tests/live/clickhouse.yaml"
        ).read_text()
        for field in ID_FIELDS:
            self.assertEqual(_field_values(manifest, field), [CLICKHOUSE_ID], field)

    def test_ids_read_from_files_are_distinct_and_above_10000(self) -> None:
        docker_users = _dockerfile_users()
        chart_ids = _chart_template_ids()
        manifest_ids = _test_manifest_ids(set(chart_ids))
        compose_text = _COMPOSE.read_text()
        gateway_block = _service_block(compose_text, "gateway")
        frontend_block = _service_block(compose_text, "insight-front-ghcr")

        gateway = docker_users[_GATEWAY_DOCKERFILE]
        frontend = docker_users[_FRONTEND_DOCKERFILE]
        clickhouse_values = manifest_ids[_CLICKHOUSE_MANIFEST]
        self.assertEqual(len(clickhouse_values), 1, clickhouse_values)
        clickhouse = next(iter(clickhouse_values))

        owned = {
            "gateway dockerfile": gateway,
            "frontend dockerfile": frontend,
            "clickhouse manifest": clickhouse,
        }
        for label, value in owned.items():
            self.assertGreater(value, 10000, f"{label} id {value}")
        self.assertEqual(len(set(owned.values())), 3, owned)

        for label, root, image in (
            ("gateway chart", ROOT / "src/backend/services/gateway/helm", gateway),
            ("frontend chart", ROOT / "src/frontend/helm", frontend),
        ):
            chart_values: set[int] = set()
            for path, ids in chart_ids.items():
                if root in path.parents:
                    chart_values.update(ids)
            self.assertEqual(chart_values, {image}, label)

        self.assertLessEqual(_user_ids(gateway_block), {gateway}, "gateway compose user")
        self.assertLessEqual(_user_ids(frontend_block), {frontend}, "frontend compose user")

        foreign: set[int] = set()
        for path, user in docker_users.items():
            if path not in {_GATEWAY_DOCKERFILE, _FRONTEND_DOCKERFILE}:
                foreign.add(user)
        for path, ids in chart_ids.items():
            if _GATEWAY_DOCKERFILE.parent in path.parents:
                continue
            if (ROOT / "src/frontend/helm") in path.parents:
                continue
            foreign.update(ids)
        for path, ids in manifest_ids.items():
            if path != _CLICKHOUSE_MANIFEST:
                foreign.update(ids)
        for path in _compose_files():
            text = path.read_text()
            if path == _COMPOSE:
                text_ids = _user_ids(text) - _user_ids(gateway_block) - _user_ids(frontend_block)
                foreign.update(text_ids)
            else:
                foreign.update(_user_ids(text))

        overlap = set(owned.values()) & foreign
        self.assertFalse(overlap, f"an image id is already in use: {sorted(overlap)}")

    def test_compose_does_not_override_the_image_user(self) -> None:
        compose = (ROOT / "docker-compose.yml").read_text()
        for name in ("gateway", "insight-front-ghcr"):
            block = _service_block(compose, name)
            self.assertNotIn("\n    user:", "\n" + block, name)


if __name__ == "__main__":
    unittest.main()
