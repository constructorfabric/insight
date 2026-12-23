from __future__ import annotations

import re
import subprocess
import sys
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
CI_WORKFLOW = ROOT / ".github" / "workflows" / "ci.yml"
CI_DIR = ROOT / "scripts" / "ci"
sys.path.insert(0, str(CI_DIR))

import changed  # noqa: E402
from components import COMPONENTS  # noqa: E402

MATRIX_FIELD = re.compile(r"\$\{\{\s*matrix\.entry\.(\w+)\s*\}\}")
OTHER_EXPRESSION = re.compile(r"\$\{\{[^}]*\}\}")


def rust_job_scripts(workflow: str) -> list[str]:
    """The `run: |` blocks of the rust job, dedented."""
    job = workflow.split("\n  rust:\n", 1)[1].split("\n  python:\n", 1)[0]
    scripts = []
    lines = job.splitlines()
    for index, line in enumerate(lines):
        if line.strip() != "run: |":
            continue
        indent = len(line) - len(line.lstrip()) + 1
        body = []
        for following in lines[index + 1 :]:
            if following.strip() and len(following) - len(following.lstrip()) < indent:
                break
            body.append(following)
        scripts.append(textwrap.dedent("\n".join(body)))
    return scripts


def rendered(script: str, entry: dict) -> str:
    def field(match: re.Match) -> str:
        value = entry.get(match.group(1), "")
        if isinstance(value, bool):
            return str(value).lower()
        if isinstance(value, list):
            return " ".join(str(item) for item in value)
        return str(value)

    return OTHER_EXPRESSION.sub("x", MATRIX_FIELD.sub(field, script))


class RustStepScripts(unittest.TestCase):
    def test_every_rust_step_is_valid_bash_for_every_component(self) -> None:
        scripts = rust_job_scripts(CI_WORKFLOW.read_text())
        entries = changed.all_components(COMPONENTS)["rust"]
        self.assertTrue(scripts, "should find the run blocks of the rust job")

        for entry in entries:
            for script in scripts:
                done = subprocess.run(
                    ["bash", "-n"], input=rendered(script, entry), capture_output=True, text=True, check=False
                )
                self.assertEqual(done.returncode, 0, f"should parse for {entry['name']}: {done.stderr}")


if __name__ == "__main__":
    unittest.main()
