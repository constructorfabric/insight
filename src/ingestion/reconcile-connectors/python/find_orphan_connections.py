#!/usr/bin/env python3
"""Find connections tagged `insight` whose connector is no longer known.

CLI: find_orphan_connections.py <known_names_path> <sources_path> <connections_path> <tenant>
Stdout: TSV `connection_id\tsource_id\tconnector_slug` per orphan.
Exit:   0 on success; 2 on bad arg count; 1 on an unreadable source listing, or
        on an orphan source with no tenant (`airbyte_sources.of_tenant`).

The three inputs are read from files, not passed inline: Linux caps a
single argv string at MAX_ARG_STRLEN (128 KiB), and the workspace-wide
`connections/list` payload carries a full syncCatalog per connection, so
an inline blob makes execve fail with E2BIG once enough streams exist.
Callers hand over paths (a temp file or a `<(...)` process substitution).

Source names follow `{connector}-{source-id}-{tenant}`. Connector slugs
themselves can contain dashes (e.g. `ms-entra`, `bitbucket-cloud`,
`github-directory`), so a naive `split("-")[0]` would mis-identify
`ms-entra-main-default` as connector `ms` and incorrectly cascade-delete
a healthy connection. We resolve the connector by **longest-prefix
match** against the `known` set: the connector slug is the longest
known name for which `<slug>-` is a prefix of the source name. Only
when nothing matches do we treat the connection as a real orphan.
"""

import json
import sys
from pathlib import Path
from typing import Any

from airbyte_sources import SourceRecord, decode, of_tenant

SUBJECT = "find_orphan_connections"


def _load_json(path: str) -> Any:
    with Path(path).open(encoding="utf-8") as f:
        return json.load(f)


def _resolve_connector(source_name: str, known: set[str]) -> str | None:
    """Longest known slug for which `<slug>-` is a prefix of source_name."""
    candidates = [k for k in known if source_name.startswith(f"{k}-")]
    return max(candidates, key=len) if candidates else None


def main() -> int:
    if len(sys.argv) != 5:
        sys.stderr.write(f"{SUBJECT}: expected 3 paths (known, sources, connections) and the tenant\n")
        return 2
    tenant = sys.argv[4]
    known: set[str] = set(_load_json(sys.argv[1]))
    with Path(sys.argv[2]).open(encoding="utf-8") as stream:
        records = decode(stream, SUBJECT)
    if records is None:
        return 1
    sources = {record.source_id: record for record in records}
    connections = _load_json(sys.argv[3])

    orphans: list[tuple[str, SourceRecord]] = []
    for c in connections:
        tags = c.get("tags", []) or []
        tag_names = [t.get("name") if isinstance(t, dict) else t for t in tags]
        if "insight" not in tag_names:
            continue
        src = sources.get(c.get("sourceId"))
        if src is None or _resolve_connector(src.name, known) is not None:
            continue
        orphans.append((c.get("connectionId") or "", src))

    ours = of_tenant([src for _, src in orphans], tenant, SUBJECT)
    if ours is None:
        return 1
    our_ids = {src.source_id for src in ours}
    for cid, src in orphans:
        if src.source_id in our_ids:
            # `<unknown>` in the third column makes the diagnostic
            # explicit; the previous `split("-")[0]` value falsely
            # implied the connector slug had been parsed correctly.
            print("\t".join([cid, src.source_id, "<unknown>"]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
