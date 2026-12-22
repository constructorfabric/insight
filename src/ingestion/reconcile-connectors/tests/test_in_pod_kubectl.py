from pathlib import Path

INGESTION = Path(__file__).resolve().parents[2]
TEMPLATES = INGESTION.parents[1] / "charts/insight/templates"


def test_in_pod_kubectl_calls_omit_request_timeout() -> None:
    sources = []
    for root in (INGESTION / "reconcile-connectors", INGESTION / "scripts"):
        for path in root.rglob("*"):
            if path.suffix in {".sh", ".py", ".tpl"} and "tests" not in path.relative_to(root).parts:
                sources.append(path)

    for path in TEMPLATES.rglob("*"):
        if path.suffix in {".yaml", ".tpl"} and "toolboxImage" in path.read_text():
            sources.append(path)

    violations = []
    for path in sources:
        source = path.read_text()
        if "kubectl" not in source:
            continue
        for number, line in enumerate(source.splitlines(), 1):
            if "--request-timeout" in line and not line.lstrip().startswith("#"):
                violations.append(f"{path}:{number}")

    assert not violations, f"Use a process timeout for kubectl in the pod: {violations}"
