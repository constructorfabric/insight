"""Print the id of each `cfg-hash:<hex>` and `catalog:<hex>` tag that no connection carries.

CLI:    unused_tags.py <tags_path> <connections_path>
        <connections_path> holds the answer of `POST /api/v1/connections/list`.
Exit:   0 on success; 1 when an input has another shape, and then it prints no id.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

from pydantic import BaseModel, ConfigDict, TypeAdapter, ValidationError

OWNED = re.compile(r"(cfg-hash|catalog):[0-9a-f]+")


class Tag(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    tagId: str
    name: str


class Connection(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    tags: tuple[Tag, ...] = ()


class ConnectionList(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    # SAFETY: no default. An answer without the field would make each tag look unused.
    connections: tuple[Connection, ...]


def unused_tag_ids(tags: tuple[Tag, ...], connections: tuple[Connection, ...]) -> list[str]:
    used = {tag.tagId for connection in connections for tag in connection.tags}
    return [tag.tagId for tag in tags if OWNED.fullmatch(tag.name) and tag.tagId not in used]


def main() -> int:
    tags_path, connections_path = sys.argv[1:]
    try:
        tags = TypeAdapter(tuple[Tag, ...]).validate_json(Path(tags_path).read_bytes())
        listed = ConnectionList.model_validate_json(Path(connections_path).read_bytes())
    except ValidationError as error:
        reasons = [f"{detail['loc']}: {detail['type']}" for detail in error.errors(include_input=False)]
        print(f"unused_tags: unreadable Airbyte answer: {'; '.join(reasons)}", file=sys.stderr)
        return 1

    for tag_id in unused_tag_ids(tags, listed.connections):
        print(tag_id)
    return 0


if __name__ == "__main__":
    sys.exit(main())
