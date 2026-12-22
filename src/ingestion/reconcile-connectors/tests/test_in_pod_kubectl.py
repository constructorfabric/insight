import ast
import re
from collections.abc import Iterator
from pathlib import Path

import pytest

INGESTION = Path(__file__).resolve().parents[2]
TEMPLATES = INGESTION.parents[1] / "charts/insight/templates"
SCRIPTS_WITH_CALLER_KUBECONFIG = {
    INGESTION / "scripts/wait-for-services.sh",
    INGESTION / "reconcile-connectors/tools/migrate-orphan-definition.sh",
}
KUBECTL_CALL = re.compile(r"\b(?:kubectl|disc_get_secret)\b")
OVERRIDE = re.compile(r"--(?:request-timeout|as|disable-compression|proxy-url)(?![\w-])")
INACTIVE_OVERRIDE = re.compile(
    r"--(?:request-timeout(?:=|[,\s]+)(?:0[smh]?)+|disable-compression=(?:false|0)|(?:as|proxy-url)=)(?=[\s,)\]]|$)"
)
HELM_COMMENT = re.compile(r"{{-?\s*/\*.*?\*/\s*-?}}", re.DOTALL)
QUOTED_OR_COMMENT = re.compile(r"""(\\.|'[^']*'|"(?:\\.|[^"\\])*")|(?<!\S)#.*""")


def toolbox_sources() -> Iterator[Path]:
    for root in (INGESTION / "reconcile-connectors", INGESTION / "scripts"):
        for path in root.rglob("*"):
            if path in SCRIPTS_WITH_CALLER_KUBECONFIG or "tests" in path.relative_to(root).parts:
                continue
            if path.suffix in {"", ".bash", ".sh", ".py", ".tpl"} and path.is_file():
                yield path

    for path in TEMPLATES.rglob("*"):
        if path.suffix in {".yaml", ".tpl"} and "toolboxImage" in path.read_text():
            yield path


def blank_string(lines: list[bytearray], node: ast.Constant) -> None:
    for number in range(node.lineno, (node.end_lineno or node.lineno) + 1):
        line = lines[number - 1]
        start = node.col_offset if number == node.lineno else 0
        end = node.end_col_offset if number == node.end_lineno else None
        line[start:end] = b" " * len(line[start:end])


def without_docstrings(source: str, path: Path) -> str:
    lines = bytearray(source, "utf-8").split(b"\n")
    for node in ast.walk(ast.parse(source, filename=str(path))):
        if isinstance(node, ast.Expr) and isinstance(node.value, ast.Constant) and isinstance(node.value.value, str):
            blank_string(lines, node.value)
    return b"\n".join(lines).decode()


def code_only(path: Path) -> str:
    source = path.read_text()
    if path.suffix in {".tpl", ".yaml"}:
        source = HELM_COMMENT.sub(lambda match: "\n" * match[0].count("\n"), source)
    if path.suffix == ".py" or re.match(r"#!.*python", source):
        source = without_docstrings(source, path)
    return QUOTED_OR_COMMENT.sub(r"\1", source)


def line_overrides(line: str) -> Iterator[str]:
    unquoted = line.replace('"', "").replace("'", "")
    for flag in OVERRIDE.finditer(INACTIVE_OVERRIDE.sub("", unquoted)):
        yield flag[0]


def kubectl_overrides(path: Path) -> Iterator[tuple[int, str]]:
    source = code_only(path)
    if not KUBECTL_CALL.search(source):
        return

    for number, line in enumerate(source.splitlines(), 1):
        for flag in line_overrides(line):
            yield number, flag


def test_in_pod_kubectl_calls_keep_the_in_cluster_endpoint() -> None:
    sources = list(toolbox_sources())
    assert sources
    assert INGESTION / "reconcile-connectors/lib/destination-credentials.sh" in sources

    violations = []
    for path in sources:
        violations.extend(f"{path}:{number} {flag}" for number, flag in kubectl_overrides(path))

    assert not violations, f"Remove these kubectl overrides in the pod. Use a process timeout. {violations}"


@pytest.mark.parametrize(
    ("name", "source", "flag"),
    [
        ("timeout.sh", "kubectl get pods --request-timeout=30s", "--request-timeout"),
        ("fractional.sh", "kubectl get pods --request-timeout=0.5s", "--request-timeout"),
        ("separate.sh", "kubectl get pods --request-timeout 5s", "--request-timeout"),
        ("user.sh", "kubectl --as=system:x get pods", "--as"),
        ("compression.sh", "kubectl get pods --disable-compression", "--disable-compression"),
        ("explicit.sh", "kubectl get pods --disable-compression=true", "--disable-compression"),
        ("proxy.sh", "kubectl get pods --proxy-url=http://x", "--proxy-url"),
        ("wrapper.sh", "disc_get_secret x --request-timeout=5s", "--request-timeout"),
        ("argv.py", 'run(["kubectl", "get", "pods", "--request-timeout", "5s"])', "--request-timeout"),
    ],
)
def test_guard_reports_active_kubectl_overrides(tmp_path: Path, name: str, source: str, flag: str) -> None:
    path = tmp_path / name
    path.write_text(source)
    assert list(kubectl_overrides(path)) == [(1, flag)]


@pytest.mark.parametrize(
    ("name", "source"),
    [
        ("timeout.sh", "kubectl get pods --request-timeout=0"),
        ("user.sh", 'kubectl --as="" get pods'),
        ("proxy.sh", "kubectl get pods --proxy-url="),
        ("compression.sh", "kubectl get pods --disable-compression=false"),
        ("comment.sh", "kubectl get pods  # --request-timeout=30s"),
        ("docstring.py", '"""Do not use --request-timeout=30s."""\nrun(["kubectl", "get", "pods"])'),
    ],
)
def test_guard_ignores_inactive_kubectl_overrides_and_prose(tmp_path: Path, name: str, source: str) -> None:
    path = tmp_path / name
    path.write_text(source)
    assert list(kubectl_overrides(path)) == []


@pytest.mark.parametrize(
    ("name", "source", "line"),
    [
        ("inline.py", '"""Doc."""; run(["kubectl", "-n", "ns", "patch", "--request-timeout=10s"])', 1),
        ("multiline.py", '"""Doc.\nRésumé."""; run(["kubectl", "--request-timeout=10s"])', 2),
        ("double.sh", 'msg="  # note"; kubectl -n ns patch configmap x --request-timeout=10s', 1),
        ("single.sh", "msg='  # note'; kubectl get pods --request-timeout=10s", 1),
        ("multiline.sh", 'msg="first\n  # note"; kubectl get pods --request-timeout=10s', 2),
    ],
)
def test_strings_before_a_call_do_not_hide_kubectl_overrides(tmp_path: Path, name: str, source: str, line: int) -> None:
    path = tmp_path / name
    path.write_text(source)
    assert list(kubectl_overrides(path)) == [(line, "--request-timeout")]


def test_python_syntax_errors_identify_the_script(tmp_path: Path) -> None:
    path = tmp_path / "invalid.py"
    path.write_text("run(")
    with pytest.raises(SyntaxError) as error:
        code_only(path)
    assert error.value.filename == str(path)
