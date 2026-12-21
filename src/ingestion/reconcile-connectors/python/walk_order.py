#!/usr/bin/env python3
"""The order in which a tick walks the rows of its plan.

CLI:
  walk_order.py <epoch_secs>
  stdin:  the plan of `disc_load_instances`, one TSV row per line
  stdout: the rows of the plan that name a tenant, in the order of the walk

  walk_order.py <epoch_secs> --retry-last <unapplied_file>
  stdin:  the rows of one tenant, without the tenant column
  file:   one `<connector>\t<source_id>` line for each instance with unapplied settings
  stdout: the same rows, with those instances last in an order that changes each tick
"""

import argparse
import math
import random
import sys
from pathlib import Path

QUARTER_HOUR_SECS = 900
SOURCE_ID_COLUMN = 7
SECRET_COLUMN = 8
TENANT_COLUMN = 10
SCHEDULE_FACTORS = 2 * 3 * 5


def ring_size(instances: int) -> int:
    size = instances
    while math.gcd(size, SCHEDULE_FACTORS) != 1:
        size += 1
    return size


def walk(rows: list[list[str]], epoch_secs: int) -> list[list[str]]:
    rows = [row for row in rows if row[TENANT_COLUMN]]
    instances = [index for index, row in enumerate(rows) if row[SECRET_COLUMN]]
    if not instances:
        return rows

    turn = epoch_secs // QUARTER_HOUR_SECS % ring_size(len(instances)) % len(instances)
    start = instances[turn - 1] + 1 if turn else 0
    turned = rows[start:] + rows[:start]

    first_seen: dict[str, int] = {}
    for rank, row in enumerate(turned):
        first_seen.setdefault(row[TENANT_COLUMN], rank)
    return sorted(turned, key=lambda row: first_seen[row[TENANT_COLUMN]])


def retry_last(rows: list[list[str]], unapplied: set[tuple[str, str]], epoch_secs: int) -> list[list[str]]:
    retries = [row for row in rows if (row[0], row[SOURCE_ID_COLUMN]) in unapplied]
    first = [row for row in rows if (row[0], row[SOURCE_ID_COLUMN]) not in unapplied]
    random.Random(epoch_secs).shuffle(retries)
    return first + retries


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("epoch_secs", type=int)
    parser.add_argument("--retry-last", dest="unapplied_file")
    args = parser.parse_args()
    rows = [line.split("\t") for line in sys.stdin.read().splitlines() if line.strip()]
    if args.unapplied_file is None:
        padded = [row + [""] * (TENANT_COLUMN + 1 - len(row)) for row in rows]
        ordered = walk(padded, args.epoch_secs)
    else:
        listing = Path(args.unapplied_file).read_text(encoding="utf-8")
        unapplied = {tuple(line.split("\t", 1)) for line in listing.splitlines() if "\t" in line}
        ordered = retry_last(rows, unapplied, args.epoch_secs)
    for row in ordered:
        print("\t".join(row))
    return 0


if __name__ == "__main__":
    sys.exit(main())
