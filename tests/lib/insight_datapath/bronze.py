"""Create an instance's bronze tables the way a connector's first sync does.

The harness used to apply a committed DDL snapshot, which made it a second creator
of bronze: the tables a spec seeded were whatever shape the snapshot carried when it
was last dumped, and a table the snapshot lacked was invented. A
deployment has exactly one creator — `destination-clickhouse`, handed a catalogue
built from the connector's own `discover` — so this runs that creator, through the
same `seed-connectors.sh` / `create-connector-tables.sh` pair `bootstrap-db.sh` uses.

Docker is a dependency the harness already has (it restarts services and runs the
seeder through compose), so the scripts are reused rather than reimplemented.

The destination runs in a container, where the instance's published ClickHouse port
is a host address it does not share. It joins the instance's own compose network and
is handed ClickHouse's address on that network.

The connectors take minutes and give the same tables for the same tree, so the DDL
the destination leaves is dumped and replayed for the same inputs (`bronze_cache`).
"""

from __future__ import annotations

import logging
import os
import shutil
import subprocess
import time
from pathlib import Path

from insight_stand.stand import parse_env_file
from pydantic import BaseModel, ConfigDict, Field, ValidationError

from insight_datapath import bronze_cache
from insight_datapath import clickhouse as ch
from insight_datapath.instance import InstanceConfig
from insight_datapath.process import tail

LOG = logging.getLogger("datapath.bronze")

BOOTSTRAP_DIR = Path("src/ingestion/scripts/bootstrap-db")

#: ClickHouse's port inside its own container, not the instance's published one.
SERVICE_PORT = 8123

#: Every connector is discovered and written in turn, and four of them build their
#: source image first.
DEFAULT_TIMEOUT_S = 3600.0

#: One local daemon query. A wedged daemon must fail the fixture, not hang it.
INSPECT_TIMEOUT_S = 60.0

#: The databases the destination creates and the cache dumps and replays.
DESTINATION_DATABASES = r"^bronze_"

VIEW_ENGINES = frozenset({"View", "MaterializedView", "LiveView", "WindowView"})

_TOOLS = ("docker", "yq", "jq")


class BronzeCreationError(RuntimeError):
    """The destination did not create the bronze layer a spec seeds into."""


class Relation(BaseModel):
    model_config = ConfigDict(frozen=True)

    database: str
    name: str
    engine: str
    ddl: str


class BronzeDump(BaseModel):
    """The DDL the destination left, and the instance it was read from."""

    model_config = ConfigDict(frozen=True)

    key: str
    clickhouse_version: str
    databases: dict[str, str] = Field(min_length=1)
    relations: tuple[Relation, ...] = Field(min_length=1)


def create_bronze(
    cfg: InstanceConfig,
    *,
    repo_root: Path,
    project: str,
    timeout_s: float = DEFAULT_TIMEOUT_S,
) -> None:
    """Create every connector's bronze database and tables on `cfg`'s instance.

    Replays the destination's dump for this tree's key when one is cached; otherwise
    runs the connectors and caches what they created.

    `project` is the instance's compose project, which `docker-compose.yml` also
    names its network after.
    """
    started = time.monotonic()
    directory = bronze_cache.cache_dir()
    if directory is None:
        LOG.info("bronze DDL cache is off (%s=off)", bronze_cache.CACHE_DIR_VAR)
        _run_connectors(cfg, repo_root=repo_root, project=project, timeout_s=timeout_s)
        return

    key = bronze_cache.cache_key(repo_root)
    path = bronze_cache.dump_path(directory, key)
    dump = _usable_dump(cfg, path, key)
    if dump is not None:
        restore_bronze(cfg, dump)
        LOG.info(
            "bronze replayed from cache %s: %d relations in %.1fs",
            path,
            len(dump.relations),
            time.monotonic() - started,
        )
        return

    preexisting = _bronze_databases(cfg)
    _run_connectors(cfg, repo_root=repo_root, project=project, timeout_s=timeout_s)
    LOG.info("bronze created by the connectors in %.1fs", time.monotonic() - started)
    if preexisting:
        LOG.warning(
            "bronze DDL is not cached: %d bronze databases existed before the connectors ran, "
            "so the instance can hold relations this tree does not create",
            len(preexisting),
        )
        return
    _cache(path, dump_bronze(cfg, key))


def _cache(path: Path, dump: BronzeDump) -> None:
    try:
        bronze_cache.write_dump(path, dump.model_dump_json(indent=1))
    except OSError as error:
        LOG.warning(
            "bronze DDL dump write to %s failed (%s); the next run creates bronze again",
            path,
            error,
        )
        return
    LOG.info("bronze DDL cached at %s: %d relations", path, len(dump.relations))


def dump_bronze(cfg: InstanceConfig, key: str) -> BronzeDump:
    """Read the DDL of every relation in the databases the destination writes."""
    pattern = ch.literal(DESTINATION_DATABASES)
    databases = {
        name: ch.query(cfg, f"SHOW CREATE DATABASE `{name}`")[0][0]
        for name in _bronze_databases(cfg)
    }
    if not databases:
        raise BronzeCreationError("the connectors left no bronze database to cache")

    rows = ch.query(
        cfg,
        "SELECT database, name, engine, create_table_query FROM system.tables "
        f"WHERE match(database, {pattern}) AND NOT is_temporary ORDER BY database, name",
    )
    return BronzeDump(
        key=key,
        clickhouse_version=_server_version(cfg),
        databases=databases,
        relations=tuple(Relation(database=d, name=n, engine=e, ddl=q) for d, n, e, q in rows),
    )


def _bronze_databases(cfg: InstanceConfig) -> list[str]:
    pattern = ch.literal(DESTINATION_DATABASES)
    return [
        row[0]
        for row in ch.query(cfg, f"SELECT name FROM system.databases WHERE match(name, {pattern})")
    ]


def restore_bronze(cfg: InstanceConfig, dump: BronzeDump) -> None:
    """Make every dumped relation exist with the dumped DDL.

    A relation that already has that DDL is left alone; one with another shape is
    dropped first, since the destination would not have created that shape here.
    Views follow the tables they read.
    """
    present = {row[0] for row in ch.query(cfg, "SELECT name FROM system.databases")}
    for name, ddl in sorted(dump.databases.items()):
        if name not in present:
            ch.execute(cfg, ddl)

    existing = {
        (database, name): ddl
        for database, name, ddl in ch.query(
            cfg,
            "SELECT database, name, create_table_query FROM system.tables "
            f"WHERE match(database, {ch.literal(DESTINATION_DATABASES)})",
        )
    }
    for relation in sorted(dump.relations, key=lambda r: r.engine in VIEW_ENGINES):
        current = existing.get((relation.database, relation.name))
        if current == relation.ddl:
            continue
        if current is not None:
            ch.execute(cfg, f"DROP TABLE `{relation.database}`.`{relation.name}` SYNC")
        ch.execute(cfg, relation.ddl)


def _usable_dump(cfg: InstanceConfig, path: Path, key: str) -> BronzeDump | None:
    """The cached dump for `key`, or None when there is none this instance can take."""
    text = bronze_cache.read_dump(path)
    if text is None:
        LOG.info("bronze DDL cache miss: no dump at %s", path)
        return None
    try:
        dump = BronzeDump.model_validate_json(text)
    except ValidationError as error:
        problems = "; ".join(
            f"{'.'.join(map(str, e['loc']))}: {e['type']}"
            for e in error.errors(include_input=False)
        )
        LOG.warning("bronze DDL dump %s is not valid (%s); the connectors run", path, problems)
        return None

    version = _server_version(cfg)
    if dump.key != key or dump.clickhouse_version != version:
        LOG.warning(
            "bronze DDL dump %s is for key %s on ClickHouse %s, not %s on %s; the connectors run",
            path,
            dump.key,
            dump.clickhouse_version,
            key,
            version,
        )
        return None
    return dump


def _server_version(cfg: InstanceConfig) -> str:
    return str(ch.query(cfg, "SELECT version()")[0][0])


def _run_connectors(
    cfg: InstanceConfig,
    *,
    repo_root: Path,
    project: str,
    timeout_s: float,
) -> None:
    bootstrap = repo_root / BOOTSTRAP_DIR
    _require_tooling()

    env = {
        **os.environ,
        **parse_env_file(bootstrap / "pins.env"),
        "CLICKHOUSE_HOST": _clickhouse_address(project),
        "CLICKHOUSE_PORT": str(SERVICE_PORT),
        "CLICKHOUSE_PROTOCOL": "http",
        "CLICKHOUSE_USER": cfg.ch_user,
        "CLICKHOUSE_PASSWORD": cfg.ch_password,
        "CLICKHOUSE_DATABASE": cfg.ch_database,
        "DOCKER_NETWORK": project,
    }

    LOG.info("creating bronze through destination-clickhouse on network %s", project)
    try:
        result = subprocess.run(
            [str(bootstrap / "seed-connectors.sh"), str(bootstrap / "connectors-config.yaml")],
            cwd=repo_root,
            env=env,
            capture_output=True,
            text=True,
            check=False,
            timeout=timeout_s,
        )
    except subprocess.TimeoutExpired as timeout:
        raise BronzeCreationError(
            f"the connectors did not create bronze within {timeout_s:.0f}s:\n{tail(timeout.stderr)}"
        ) from timeout
    if result.returncode != 0:
        raise BronzeCreationError(
            f"destination-clickhouse did not create bronze (exit {result.returncode}):\n"
            f"{tail(result.stdout)}\n{tail(result.stderr)}"
        )
    LOG.info("bronze created from the connectors' own catalogues")


def _clickhouse_address(project: str) -> str:
    """ClickHouse's address on the instance's network, as an IP.

    Addressing it by its compose service name would put a container-side DNS lookup
    in front of every connector, and the embedded resolver fails often enough to cost
    a run its warehouse. The address is read once and the name never asked for.
    """
    container = f"{project}-clickhouse"
    template = f'{{{{ (index .NetworkSettings.Networks "{project}").IPAddress }}}}'
    try:
        result = subprocess.run(
            ["docker", "inspect", "--format", template, container],
            capture_output=True,
            text=True,
            check=False,
            timeout=INSPECT_TIMEOUT_S,
        )
    except subprocess.TimeoutExpired as timeout:
        raise BronzeCreationError(
            f"docker did not say where {container} is within {INSPECT_TIMEOUT_S:.0f}s"
        ) from timeout
    address = result.stdout.strip()
    if result.returncode != 0 or not address:
        raise BronzeCreationError(
            f"cannot find {container} on the {project} network, so the connectors have "
            f"no ClickHouse to create bronze in:\n{tail(result.stderr)}"
        )
    return address


def _require_tooling() -> None:
    """Fail before the first connector rather than inside the loop."""
    missing = [tool for tool in _TOOLS if shutil.which(tool) is None]
    if missing:
        raise BronzeCreationError(
            f"bronze is created by the real connectors, which need {', '.join(missing)} "
            f"on PATH (docker, mikefarah yq v4 and jq)"
        )
