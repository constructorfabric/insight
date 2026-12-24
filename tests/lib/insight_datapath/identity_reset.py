"""Forgetting what earlier specs left in a reused tenant's identity state.

Own-tenant modules reuse the stand's lead tenants across batches and across runs, and
`clear()` never touches identity. persons-seed keeps the person of an account that is
already bound, so an account a spec reuses meets the person an earlier spec bound it to.
This deletes every identity row of a tenant that the stand seed did not write, and keeps
the seeded lead and operator.
"""

from __future__ import annotations

import logging
from collections.abc import Iterable

from insight_datapath import mariadb
from insight_datapath.identity_journal import IDENTITY_DATABASE
from insight_datapath.instance import InstanceConfig

LOG = logging.getLogger("datapath.identity_reset")

#: INVARIANT: must match `insight_seed.config.SEED_REASON_PREFIX`; a divergence fails
#: `tests/datapath/meta/test_identity_reset.py`.
SEED_REASON_PREFIX = "seed.py "

_TENANT = "insight_tenant_id = UNHEX(REPLACE(%s, '-', ''))"
_NOT_SEEDED = "(reason IS NULL OR reason NOT LIKE CONCAT(%s, '%%'))"

FORGET: tuple[str, ...] = (
    f"DELETE FROM persons WHERE {_TENANT} AND {_NOT_SEEDED}",
    f"DELETE FROM people WHERE {_TENANT} AND person_id NOT IN "
    f"(SELECT person_id FROM persons WHERE {_TENANT})",
    f"DELETE FROM org_chart WHERE {_TENANT} AND {_NOT_SEEDED}",
    f"DELETE FROM org_chart_watermark WHERE {_TENANT}",
    f"DELETE FROM visibility WHERE {_TENANT} AND {_NOT_SEEDED}",
    f"DELETE FROM person_roles WHERE {_TENANT} AND {_NOT_SEEDED}",
    f"DELETE FROM operations WHERE {_TENANT}",
)


def forget_spec_identity(cfg: InstanceConfig, tenants: Iterable[str]) -> dict[str, int]:
    """Delete the unseeded identity rows of each tenant; returns the rows deleted per tenant."""
    deleted: dict[str, int] = {}
    with mariadb.connection(cfg, database=IDENTITY_DATABASE) as conn, conn.cursor() as cursor:
        for tenant in tenants:
            count = 0
            for sql in FORGET:
                parameters = [tenant] * sql.count(_TENANT)
                if _NOT_SEEDED in sql:
                    parameters.append(SEED_REASON_PREFIX)
                count += cursor.execute(sql, parameters)
            deleted[tenant] = count
    LOG.info("identity reset: deleted %d rows in %d tenants", sum(deleted.values()), len(deleted))
    return deleted
