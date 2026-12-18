#!/usr/bin/env python3
"""The names of the Airbyte sources that belong to a connector of this install.

CLI:
  owned_sources.py <plan_tsv> <definitions_file>

Args:   `plan_tsv` is the plan of `disc_load_instances`, whose first column
        names the connectors. `definitions_file` holds `ab_list_definitions`
        output.
Stdin:  the `sources/list` payload.
Stdout: a JSON array of the names of the sources that `airbyte_sources.owner_of`
        gives to a connector of the plan.
Exit:   0 on success; 2 on bad arg count; 1 on an unreadable listing.
"""

import json
import sys
from pathlib import Path

from airbyte_sources import decode, load_definitions, owner_of

SUBJECT = "owned_sources"


def main() -> int:
    if len(sys.argv) != 3:
        sys.stderr.write(f"{SUBJECT}: expected <plan_tsv> <definitions_file>\n")
        return 2
    lines = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    connectors = {line.split("\t", 1)[0] for line in lines} - {""}
    definitions = load_definitions(sys.argv[2], SUBJECT)
    if definitions is None:
        return 1
    sources = decode(sys.stdin, SUBJECT)
    if sources is None:
        return 1

    print(json.dumps([source.name for source in sources if owner_of(source, definitions, connectors) in connectors]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
