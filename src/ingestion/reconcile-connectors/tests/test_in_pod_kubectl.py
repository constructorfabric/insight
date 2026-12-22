import ast
import re
from collections.abc import Iterator
from pathlib import Path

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


def without_docstrings(source: str) -> str:
    lines = source.splitlines()
    for node in ast.walk(ast.parse(source)):
        if isinstance(node, ast.Expr) and isinstance(node.value, ast.Constant) and isinstance(node.value.value, str):
            for index in range(node.lineno - 1, node.end_lineno or node.lineno):
                lines[index] = ""
    return "\n".join(lines)


def code_only(path: Path) -> str:
    source = path.read_text()
    if path.suffix in {".tpl", ".yaml"}:
        source = HELM_COMMENT.sub(lambda match: "\n" * match[0].count("\n"), source)
    if path.suffix == ".py" or re.match(r"#!.*python", source):
        source = without_docstrings(source)
    return re.sub(r"(?<!\S)#.*", "", source)


def test_in_pod_kubectl_calls_keep_the_in_cluster_endpoint() -> None:
    violations = []
    for path in toolbox_sources():
        source = code_only(path)
        if not KUBECTL_CALL.search(source):
            continue
        for number, line in enumerate(source.splitlines(), 1):
            unquoted = line.replace('"', "").replace("'", "")
            for flag in OVERRIDE.finditer(INACTIVE_OVERRIDE.sub("", unquoted)):
                violations.append(f"{path}:{number} {flag[0]}")

    assert not violations, f"Remove these kubectl overrides in the pod. Use a process timeout. {violations}"
