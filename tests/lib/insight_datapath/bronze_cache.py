"""Where the destination's bronze DDL is kept between runs, and under which key.

The key is a hash of every input that shapes bronze (docs/testing/TESTING.md, "Bronze
DDL cache"). An input missing from KEY_PATHS gives a stale shape when it changes.

Stdlib only: CI runs this file as a script, before the suite's environment exists,
to name the S3 object:

    python3 tests/lib/insight_datapath/bronze_cache.py        # prints the key
"""

from __future__ import annotations

import hashlib
import os
import re
import subprocess
import sys
from pathlib import Path

#: Files and directories whose content shapes bronze, relative to the repository root.
KEY_PATHS = (
    "src/ingestion/connectors",
    "src/ingestion/scripts/bootstrap-db",
    "src/ingestion/reconcile-connectors/python/compose_destination_config.py",
    "tests/lib/insight_datapath/bronze.py",
    "tests/lib/insight_datapath/bronze_cache.py",
)

#: The compose file whose `clickhouse` service names the server the DDL is replayed on.
COMPOSE_FILE = "docker-compose.yml"

#: Environment `create-connector-tables.sh` hands the destination beside the files.
KEY_ENV = ("CLICKHOUSE_CLUSTER_MODE", "CLICKHOUSE_CLUSTER_NAME")

#: Points the cache somewhere else; `off` creates bronze through the connectors every time.
CACHE_DIR_VAR = "INSIGHT_BRONZE_DDL_CACHE"

#: Dumps kept in the cache directory; the least recently used beyond this are deleted.
KEEP_DUMPS = 5

_CLICKHOUSE_IMAGE = re.compile(r"^\s*image:\s*[\"']?(clickhouse/clickhouse-server:[^\s\"']+)", re.M)


class BronzeKeyError(RuntimeError):
    """The inputs that shape bronze could not be read, so no key can stand for them."""


def cache_key(repo_root: Path, *, environ: dict[str, str] | None = None) -> str:
    """The key of the bronze this tree's connectors and destination create."""
    env = os.environ if environ is None else environ
    digest = hashlib.sha256()

    def feed(label: str, value: bytes) -> None:
        digest.update(label.encode() + b"\0" + hashlib.sha256(value).digest())

    for rel in _input_files(repo_root):
        path = repo_root / rel
        if path.is_file():
            feed(f"file:{rel}", path.read_bytes())
    feed("clickhouse-image", clickhouse_image(repo_root).encode())
    for name in KEY_ENV:
        feed(f"env:{name}", env.get(name, "").encode())
    return digest.hexdigest()[:32]


def clickhouse_image(repo_root: Path) -> str:
    """The ClickHouse server image the stand runs, from its compose file."""
    compose = (repo_root / COMPOSE_FILE).read_text(encoding="utf-8")
    images = set(_CLICKHOUSE_IMAGE.findall(compose))
    if len(images) != 1:
        raise BronzeKeyError(
            f"{COMPOSE_FILE} should name one clickhouse-server image, found {sorted(images) or 'none'}"
        )
    return images.pop()


def cache_dir(environ: dict[str, str] | None = None) -> Path | None:
    """The directory dumps are kept in, or None when the cache is turned off."""
    env = os.environ if environ is None else environ
    configured = env.get(CACHE_DIR_VAR, "").strip()
    if configured.lower() == "off":
        return None
    if configured:
        return Path(configured).expanduser()
    base = env.get("XDG_CACHE_HOME", "").strip() or str(Path.home() / ".cache")
    return Path(base) / "insight" / "bronze-ddl"


def dump_path(directory: Path, key: str) -> Path:
    return directory / f"{key}.json"


def read_dump(path: Path) -> str | None:
    """The dump at `path`, or None when there is none or it cannot be read.

    A dump that is read counts as used, so pruning keeps it.
    """
    try:
        text = path.read_text(encoding="utf-8")
        os.utime(path)
    except OSError:
        return None
    return text


def write_dump(path: Path, text: str, *, keep: int = KEEP_DUMPS) -> None:
    """Write through a temporary file, so a reader never sees half a dump, then prune."""
    path.parent.mkdir(parents=True, exist_ok=True)
    partial = path.with_suffix(f".{os.getpid()}.partial")
    partial.write_text(text, encoding="utf-8")
    partial.replace(path)
    prune(path.parent, keep=keep)


def prune(directory: Path, *, keep: int = KEEP_DUMPS) -> None:
    """Delete every dump in `directory` but the `keep` most recently used."""
    dumps = sorted(directory.glob("*.json"), key=lambda dump: dump.stat().st_mtime, reverse=True)
    for stale in dumps[keep:]:
        stale.unlink(missing_ok=True)


def _input_files(repo_root: Path) -> list[str]:
    """Tracked and untracked-but-not-ignored files under KEY_PATHS, sorted."""
    try:
        result = subprocess.run(
            [
                "git",
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                "--",
                *KEY_PATHS,
            ],
            cwd=repo_root,
            capture_output=True,
            check=False,
        )
    except OSError as error:
        raise BronzeKeyError(
            f"git is needed to list the inputs that shape bronze: {error}"
        ) from error
    if result.returncode != 0:
        raise BronzeKeyError(
            f"git ls-files failed in {repo_root}: {result.stderr.decode(errors='replace').strip()}"
        )
    files = sorted({name for name in result.stdout.decode().split("\0") if name})
    if not files:
        raise BronzeKeyError(f"no input that shapes bronze was found under {repo_root}")
    return files


if __name__ == "__main__":
    print(cache_key(Path(sys.argv[1]) if len(sys.argv) > 1 else Path.cwd()))
