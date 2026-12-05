#!/usr/bin/env python3
"""Emit connections whose source.sourceDefinitionId is in a given def-id set.

CLI:    match_connections_to_definitions.py <sources_path> <connections_path> <def_ids_path>
Stdout: One JSON object per matching connection: {connectionId, tags}.
Exit:   0 always.
"""

import json
import sys
from pathlib import Path


def main() -> int:
    if len(sys.argv) != 4:
        sys.stderr.write("match_connections_to_definitions: expected 3 paths (sources, connections, def_ids)\n")
        return 2
    sources = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    connections = json.loads(Path(sys.argv[2]).read_text(encoding="utf-8"))
    def_ids: set[str] = set(json.loads(Path(sys.argv[3]).read_text(encoding="utf-8")))
    matched_source_ids = {s["sourceId"] for s in sources if s.get("sourceDefinitionId") in def_ids}
    for c in connections:
        if c.get("sourceId") in matched_source_ids:
            print(json.dumps({"connectionId": c.get("connectionId"), "tags": c.get("tags", [])}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
