#!/usr/bin/env python3
"""Print the dorny/paths-filter block for each Rust image.

An image's inputs are its own tree, every workspace crate its binary links
(the closure of `[dependencies]` and `[build-dependencies]` over the
`path` entries of `[workspace.dependencies]`), and the files every image
copies. The closure comes from the Cargo.toml files, so a new lib dependency
needs no filter edit.

Usage: rust-image-filters.py [--backend src/backend]
"""

from __future__ import annotations

import argparse
import sys
import tomllib
from pathlib import Path

# filter name -> (tree the image is built from, crate whose binary it ships)
IMAGES = {
    "analytics": ("services/analytics", "services/analytics"),
    "authenticator": ("services/authenticator", "services/authenticator"),
    "connectors": ("services/connectors", "services/connectors"),
    "gateway": ("services/gateway", "tools/routegen"),
    "git_cli_proxy": ("services/git-cli-proxy", "services/git-cli-proxy"),
    "identity_resolution": ("services/identity-resolution", "services/identity-resolution"),
    "insight_v3_core": ("services/insight-v3-core", "services/insight-v3-core"),
}

# INVARIANT: each Dockerfile copies the whole workspace and builds with
# --locked, so any member manifest and the lock file reach every image.
SHARED = ("Cargo.toml", "Cargo.lock", "**/Cargo.toml", ".dockerignore")
# The Dockerfile and entrypoint of every image except the gateway, whose own
# copies live in its tree.
SHARED_DOCKERFILE = ("Dockerfile", "docker-entrypoint.sh")


def workspace_path_deps(backend: Path) -> dict[str, str]:
    manifest = tomllib.loads((backend / "Cargo.toml").read_text())
    deps = manifest["workspace"].get("dependencies", {})
    return {name: spec["path"] for name, spec in deps.items() if isinstance(spec, dict) and "path" in spec}


def linked_crates(backend: Path, crate: str, path_deps: dict[str, str]) -> set[str]:
    seen: set[str] = set()
    pending = [crate]
    while pending:
        manifest = tomllib.loads((backend / pending.pop() / "Cargo.toml").read_text())
        for section in ("dependencies", "build-dependencies"):
            for name in manifest.get(section, {}):
                path = path_deps.get(name)
                if path is not None and path not in seen:
                    seen.add(path)
                    pending.append(path)
    return seen


def filters(backend: Path) -> str:
    path_deps = workspace_path_deps(backend)
    prefix = backend.as_posix()
    lines = []
    for name, (tree, crate) in sorted(IMAGES.items()):
        paths = [f"{tree}/!(helm)/**"]
        if crate != tree:
            paths.append(f"{crate}/**")
        paths += [f"{dep}/!(helm)/**" for dep in sorted(linked_crates(backend, crate, path_deps) - {tree})]
        paths += list(SHARED)
        if tree != "services/gateway":
            paths += list(SHARED_DOCKERFILE)
        lines.append(f"{name}:")
        lines += [f"  - '{prefix}/{path}'" for path in paths]
    return "\n".join(lines) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--backend", type=Path, default=Path("src/backend"))
    args = parser.parse_args()
    sys.stdout.write(filters(args.backend))


if __name__ == "__main__":
    main()
