from __future__ import annotations

import json
from contextlib import suppress
from typing import Any


def content_tokens(value: Any, field: str = "") -> set[str]:
    tokens: set[str] = set()
    if isinstance(value, dict):
        for key, item in value.items():
            tokens.update(content_tokens(item, key))
    elif isinstance(value, list):
        for item in value:
            tokens.update(content_tokens(item, field))
    elif isinstance(value, str) and value:
        if value[:1] in "{[":
            with suppress(ValueError):
                tokens.update(content_tokens(json.loads(value), field))
        if any(part in field for part in ("sha", "hash", "patch_id", "image_oid", "commit_id")):
            tokens.add(value.lower())
    return tokens


def overlap(first: set[str], second: set[str]) -> bool:
    return any(a.startswith(b) or b.startswith(a) for a in first for b in second)
