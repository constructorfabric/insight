from __future__ import annotations

import os
import sys

from secret_pieces import holds_a_secret

MAX_BODY_BYTES = 512
NOT_SHOWN = "(not shown: it holds a piece of a credential)"


def one_line(value: str, limit: int) -> str:
    printable = "".join(char if char.isprintable() else " " for char in value)
    return printable.encode(errors="replace")[:limit].decode(errors="ignore").strip()


def main() -> None:
    operation, destination, status = sys.argv[1:]
    token, response = sys.stdin.read().split("\0", 1)
    secrets = [secret for secret in (os.environ.get("RECONCILE_DEST_CLICKHOUSE_PASSWORD"), token) if secret]
    target = one_line(destination, 128)
    body = one_line(response, MAX_BODY_BYTES)
    if holds_a_secret(target, secrets) or holds_a_secret(body, secrets):
        print(f"Airbyte destination {operation} failed. HTTP {status} body={NOT_SHOWN}")
        return
    print(f"Airbyte destination {operation} failed. destination={target} HTTP {status} body={body}")


if __name__ == "__main__":
    main()
