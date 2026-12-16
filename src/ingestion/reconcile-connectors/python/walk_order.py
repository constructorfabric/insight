#!/usr/bin/env python3
"""The order in which a tick walks the rows of its plan.

CLI:
  walk_order.py <epoch_secs>
  stdin:  the plan of `disc_load_instances`, one TSV row per line
  stdout: the rows of the plan that name a tenant, in the order of the walk

The check budget of a tick stops the checks of the instances late in the walk.
So the walk starts at another instance each quarter hour, the period of the
default schedule, and the rows of one tenant stay together.
"""

import math
import sys

QUARTER_HOUR_SECS = 900
SECRET_COLUMN = 8
TENANT_COLUMN = 10
SCHEDULE_FACTORS = 2 * 3 * 5


def ring_size(instances: int) -> int:
    """The smallest number from `instances` up that shares no factor with 2, 3 or 5.

    A schedule of every 30 minutes, hour or day moves the start by such factors
    of a quarter hour. On a ring of this size the start still reaches every
    instance within one turn.
    """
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


def main() -> int:
    rows = [line.split("\t") for line in sys.stdin.read().splitlines() if line.strip()]
    padded = [row + [""] * (TENANT_COLUMN + 1 - len(row)) for row in rows]
    for row in walk(padded, int(sys.argv[1])):
        print("\t".join(row))
    return 0


if __name__ == "__main__":
    sys.exit(main())
