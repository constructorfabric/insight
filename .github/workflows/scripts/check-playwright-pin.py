#!/usr/bin/env python3
"""Check that the stand Playwright pins name one version and one digest.

The ui-tests base image, the tests lock, and UI_TESTS_IMAGE in the stand
workflows must agree. A mismatch fails this check.
"""

from __future__ import annotations

import re
import sys
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
DOCKERFILE = REPO / "deploy" / "compose" / "ui-tests.Dockerfile"
PYPROJECT = REPO / "tests" / "pyproject.toml"
LOCKFILE = REPO / "tests" / "uv.lock"
WORKFLOWS = (
    REPO / ".github" / "workflows" / "deploy-test-stand.yml",
    REPO / ".github" / "workflows" / "e2e-stand.yml",
    REPO / ".github" / "workflows" / "run-stand-suite.yml",
)

VERSION_RE = r"(\d+\.\d+\.\d+)"
DIGEST_RE = r"([0-9a-f]{64})"
FROM_RE = re.compile(
    rf"^FROM mcr\.microsoft\.com/playwright/python:v{VERSION_RE}-noble@sha256:{DIGEST_RE}\s*$",
    re.MULTILINE,
)
PYPROJECT_RE = re.compile(rf'^    "playwright=={VERSION_RE}",\s*$', re.MULTILINE)
LOCK_RE = re.compile(
    rf'^\[\[package\]\]\nname = "playwright"\nversion = "{VERSION_RE}"\s*$',
    re.MULTILINE,
)
IMAGE_RE = re.compile(
    rf"^  UI_TESTS_IMAGE: mcr\.microsoft\.com/playwright/python@sha256:{DIGEST_RE} # v{VERSION_RE}-noble\s*$",
    re.MULTILINE,
)


class PinError(Exception):
    """The Playwright pins do not meet the check."""


def one_match(pattern: re.Pattern[str], text: str, label: str) -> re.Match[str]:
    found = list(pattern.finditer(text))
    if len(found) != 1:
        raise PinError(f"{label} must contain one Playwright pin.")
    return found[0]


def read_dockerfile(text: str) -> tuple[str, str]:
    match = one_match(FROM_RE, text, "The ui-tests Dockerfile")
    return match.group(1), match.group(2)


def read_pyproject(text: str) -> str:
    return one_match(PYPROJECT_RE, text, "tests/pyproject.toml").group(1)


def read_lockfile(text: str) -> str:
    return one_match(LOCK_RE, text, "tests/uv.lock").group(1)


def read_workflow(text: str, label: str) -> tuple[str, str]:
    match = one_match(IMAGE_RE, text, label)
    return match.group(2), match.group(1)


def require_same_pin(
    versions: dict[str, str],
    digests: dict[str, str],
) -> tuple[str, str]:
    unique_versions = set(versions.values())
    unique_digests = set(digests.values())
    if len(unique_versions) != 1:
        detail = ", ".join(f"{name}={value}" for name, value in versions.items())
        raise PinError(f"The Playwright versions do not match. {detail}")
    if len(unique_digests) != 1:
        detail = ", ".join(f"{name}={value}" for name, value in digests.items())
        raise PinError(f"The Playwright image digests do not match. {detail}")
    version = unique_versions.pop()
    digest = unique_digests.pop()
    return version, digest


def check_repository() -> tuple[str, str]:
    versions: dict[str, str] = {}
    digests: dict[str, str] = {}

    docker_version, docker_digest = read_dockerfile(DOCKERFILE.read_text())
    versions[str(DOCKERFILE.relative_to(REPO))] = docker_version
    digests[str(DOCKERFILE.relative_to(REPO))] = docker_digest

    versions[str(PYPROJECT.relative_to(REPO))] = read_pyproject(PYPROJECT.read_text())
    versions[str(LOCKFILE.relative_to(REPO))] = read_lockfile(LOCKFILE.read_text())

    for workflow in WORKFLOWS:
        label = str(workflow.relative_to(REPO))
        version, digest = read_workflow(workflow.read_text(), label)
        versions[label] = version
        digests[label] = digest

    return require_same_pin(versions, digests)


class PinTests(unittest.TestCase):
    dockerfile = (
        "FROM mcr.microsoft.com/playwright/python:v1.2.3-noble@sha256:" + ("a" * 64) + "\n"
    )
    pyproject = '    "playwright==1.2.3",\n'
    lockfile = '[[package]]\nname = "playwright"\nversion = "1.2.3"\n'
    workflow = (
        "  UI_TESTS_IMAGE: mcr.microsoft.com/playwright/python@sha256:"
        + ("a" * 64)
        + " # v1.2.3-noble\n"
    )

    def test_matching_pins_are_accepted(self) -> None:
        self.assertEqual(read_dockerfile(self.dockerfile), ("1.2.3", "a" * 64))
        self.assertEqual(read_pyproject(self.pyproject), "1.2.3")
        self.assertEqual(read_lockfile(self.lockfile), "1.2.3")
        self.assertEqual(read_workflow(self.workflow, "workflow"), ("1.2.3", "a" * 64))
        self.assertEqual(
            require_same_pin(
                {"docker": "1.2.3", "lock": "1.2.3"},
                {"docker": "a" * 64, "workflow": "a" * 64},
            ),
            ("1.2.3", "a" * 64),
        )

    def test_a_version_mismatch_is_rejected(self) -> None:
        with self.assertRaises(PinError):
            require_same_pin(
                {"docker": "1.2.3", "lock": "1.2.4"},
                {"docker": "a" * 64, "workflow": "a" * 64},
            )

    def test_a_digest_mismatch_is_rejected(self) -> None:
        with self.assertRaises(PinError):
            require_same_pin(
                {"docker": "1.2.3", "lock": "1.2.3"},
                {"docker": "a" * 64, "workflow": "b" * 64},
            )

    def test_a_missing_or_duplicate_pin_is_rejected(self) -> None:
        samples = (
            (read_dockerfile, ""),
            (read_dockerfile, self.dockerfile + self.dockerfile),
            (read_pyproject, '    "playwright>=1.2.3",\n'),
            (read_lockfile, '[[package]]\nname = "pytest-playwright"\nversion = "1.2.3"\n'),
            (lambda text: read_workflow(text, "workflow"), "  UI_TESTS_IMAGE: other\n"),
        )
        for reader, sample in samples:
            with self.subTest(sample=sample), self.assertRaises(PinError):
                reader(sample)

    def test_the_committed_pins_name_one_release(self) -> None:
        try:
            version, digest = check_repository()
        except PinError as error:
            self.fail(str(error))
        self.assertNotIn(version, Path(__file__).read_text())
        self.assertNotIn(digest, Path(__file__).read_text())
        self.assertEqual(len(digest), 64)


def main() -> None:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(PinTests)
    result = unittest.TextTestRunner(verbosity=1).run(suite)
    if not result.wasSuccessful():
        raise SystemExit(1)
    try:
        version, digest = check_repository()
    except PinError as error:
        print(error, file=sys.stderr)
        raise SystemExit(1) from None
    print(f"Playwright pins match {version} at sha256:{digest}.")


if __name__ == "__main__":
    main()
