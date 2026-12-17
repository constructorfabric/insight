#!/usr/bin/env python3
"""A tenant id in its canonical form: a lowercase hyphenated UUID, not nil.

CLI:    tenant_id.py <value>
Stdout: <value> in the canonical form.
Exit:   0 on success; 1 when <value> is not a UUID, or is the nil UUID.

INVARIANT: every tenant that reconcile reads goes through `canonical`, or
through `from_label` for a label. Two spellings of one UUID are otherwise two
tenants, with two sets of objects.
"""

import sys
from uuid import UUID


def canonical(value: str) -> str | None:
    try:
        parsed = UUID(value)
    except ValueError:
        return None
    return str(parsed) if parsed.int else None


# INVARIANT: the rule of `Tenant::parse_label` in the connectors service; both
# read `testdata/tenant-labels.json`. A label in another spelling is no tenant.
def from_label(value: str) -> str | None:
    return value if canonical(value) == value else None


if __name__ == "__main__":
    tenant = canonical(sys.argv[1]) if len(sys.argv) == 2 else None
    if tenant is None:
        sys.exit(1)
    print(tenant)
