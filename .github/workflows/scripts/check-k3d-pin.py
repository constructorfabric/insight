#!/usr/bin/env python3
"""Check the k3d pin in the functional K3s workflow.

The check reads K3D_VERSION and K3D_SHA256 from the workflow.
It downloads the release binary and checksums.txt.
The pin must match both files.
"""

from __future__ import annotations

import hashlib
import re
import subprocess
import sys
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
WORKFLOW = REPO / ".github" / "workflows" / "functional-k3s.yml"
ASSET = "k3d-linux-amd64"
DOWNLOAD = (
    "https://github.com/k3d-io/k3d/releases/download/${K3D_VERSION}/" + ASSET
)
MAX_BYTES = 40 * 1024 * 1024
VERSION_RE = re.compile(r"^  K3D_VERSION: (\S+)\s*$", re.MULTILINE)
SHA_RE = re.compile(r"^  K3D_SHA256: ([0-9a-f]{64})\s*$", re.MULTILINE)


class PinError(Exception):
    """The k3d pin does not meet the check."""


def read_pin(text: str) -> tuple[str, str]:
    versions = VERSION_RE.findall(text)
    digests = SHA_RE.findall(text)
    if len(versions) != 1 or len(digests) != 1:
        raise PinError("The workflow must set one K3D_VERSION and one K3D_SHA256.")
    if DOWNLOAD not in text or "${K3D_SHA256}" not in text or "sha256sum -c -" not in text:
        raise PinError("The k3d install step does not check the pinned sha256.")
    return versions[0], digests[0]


def digest_for_asset(checksums: str) -> str:
    found: list[str] = []
    for line in checksums.splitlines():
        parts = line.split()
        if len(parts) != 2:
            continue
        digest, name = parts
        if name != ASSET and not name.endswith("/" + ASSET):
            continue
        if re.fullmatch(r"[0-9a-f]{64}", digest) is None:
            raise PinError("The checksum line for k3d-linux-amd64 is not a sha256 digest.")
        found.append(digest)
    if len(found) != 1:
        raise PinError("checksums.txt does not contain one k3d-linux-amd64 line.")
    return found[0]


def require_same_digest(pinned: str, published: str, binary: str) -> None:
    if pinned != published:
        raise PinError(
            "The pinned digest does not match checksums.txt. "
            f"pinned={pinned} published={published}"
        )
    if pinned != binary:
        raise PinError(
            "The pinned digest does not match the release binary. "
            f"pinned={pinned} binary={binary}"
        )


def release_url(version: str, name: str) -> str:
    if re.fullmatch(r"v\d+\.\d+\.\d+", version) is None:
        raise PinError("K3D_VERSION is not a release tag.")
    if name not in {ASSET, "checksums.txt"}:
        raise PinError("The release file name is not an allowed asset.")
    return f"https://github.com/k3d-io/k3d/releases/download/{version}/{name}"


def fetch(url: str) -> bytes:
    result = subprocess.run(
        [
            "curl",
            "-fsSL",
            "--retry",
            "3",
            "--retry-delay",
            "2",
            "--max-time",
            "60",
            "--max-filesize",
            str(MAX_BYTES),
            url,
        ],
        check=False,
        capture_output=True,
    )
    if result.returncode != 0 or not result.stdout or len(result.stdout) > MAX_BYTES:
        raise PinError("The release download failed.")
    return result.stdout


def check_release(version: str, pinned: str) -> None:
    published = digest_for_asset(fetch(release_url(version, "checksums.txt")).decode())
    binary = hashlib.sha256(fetch(release_url(version, ASSET))).hexdigest()
    require_same_digest(pinned, published, binary)


def check_repository() -> str:
    version, pinned = read_pin(WORKFLOW.read_text())
    check_release(version, pinned)
    return version


class PinTests(unittest.TestCase):
    def test_different_digests_are_rejected(self) -> None:
        pinned = "a" * 64
        other = "b" * 64
        cases = (
            (pinned, other, pinned),
            (pinned, pinned, other),
            (pinned, other, other),
        )
        for case in cases:
            with self.subTest(case=case):
                with self.assertRaises(PinError):
                    require_same_digest(*case)

    def test_one_published_line_is_required(self) -> None:
        digest = "a" * 64
        self.assertEqual(digest_for_asset(f"{digest}  _dist/{ASSET}\n"), digest)
        for sample in ("", f"{digest}  other\n", f"{digest}  {ASSET}\n{digest}  _dist/{ASSET}\n"):
            with self.subTest(sample=sample), self.assertRaises(PinError):
                digest_for_asset(sample)

    def test_the_install_step_must_check_the_pinned_digest(self) -> None:
        digest = "a" * 64
        good = (
            "env:\n"
            "  K3D_VERSION: v1.2.3\n"
            f"  K3D_SHA256: {digest}\n"
            f'  curl -fsSL -o /tmp/k3d "{DOWNLOAD}"\n'
            "  printf '%s  %s\\n' \"${K3D_SHA256}\" /tmp/k3d | sha256sum -c -\n"
        )
        self.assertEqual(read_pin(good), ("v1.2.3", digest))
        for sample in (
            good.replace("sha256sum -c -", "true"),
            good.replace(DOWNLOAD, "https://example.invalid/k3d"),
            good.replace(f"  K3D_SHA256: {digest}\n", ""),
        ):
            with self.subTest(sample=sample), self.assertRaises(PinError):
                read_pin(sample)

    def test_a_release_url_uses_only_a_version_tag(self) -> None:
        self.assertEqual(
            release_url("v1.2.3", ASSET),
            "https://github.com/k3d-io/k3d/releases/download/v1.2.3/k3d-linux-amd64",
        )
        for version in ("latest", "v1.2.3/other", "v1.2.3 ", ""):
            with self.subTest(version=version), self.assertRaises(PinError):
                release_url(version, ASSET)
        with self.assertRaises(PinError):
            release_url("v1.2.3", "install.sh")

    def test_the_committed_pin_names_one_release(self) -> None:
        version, digest = read_pin(WORKFLOW.read_text())
        self.assertTrue(release_url(version, ASSET).endswith(f"/{version}/{ASSET}"))
        self.assertNotIn(version, Path(__file__).read_text())
        self.assertEqual(len(digest), 64)


def main() -> None:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(PinTests)
    result = unittest.TextTestRunner(verbosity=1).run(suite)
    if not result.wasSuccessful():
        raise SystemExit(1)
    try:
        version = check_repository()
    except PinError as error:
        print(error, file=sys.stderr)
        raise SystemExit(1) from None
    print(f"k3d pin matches the {version} release.")


if __name__ == "__main__":
    main()
