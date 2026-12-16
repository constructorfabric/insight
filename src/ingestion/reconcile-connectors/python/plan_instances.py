#!/usr/bin/env python3
"""Join the descriptors this build ships with the instances this install has.

CLI:
  plan_instances.py <descriptors_tsv> <secrets_tsv> [install_tenant]

Inputs are files, not stdin, because there are two of them and neither is
small enough to want in argv.

  descriptors_tsv  `disc_load_descriptors` output:
                   name, connector_dir, version, type, cdk_image, dbt_select,
                   namespace
  secrets_tsv      `disc_load_secrets` output:
                   connector, source_id, secret_name, cfg_hash, tenant
  install_tenant   a tenant planned even when no Secret names it

Stdout: one TSV row per connector INSTANCE, the descriptor's seven columns
        followed by source_id, secret_name, cfg_hash and tenant. Each tenant
        gets its own plan: every descriptor, joined with that tenant's Secrets.
        A Secret without a tenant gets a row with the cfg_hash and the tenant
        empty, before the plans of the tenants. Two or more Secrets of one
        tenant that claim one instance get one row with the cfg_hash empty
        and the Secret names joined by commas.
Exit:   0 success; 2 on bad arg count.

A descriptor with no Secret of a tenant emits one row for that tenant with the
three instance columns empty.
That row is what the reconcile loop reads as "not installed here", and it has to
be emitted rather than dropped: the cascade that removes such a connector's
leftovers is driven by walking the plan, so a descriptor missing from it would
leave its sources and schedules behind for ever.

INVARIANT: two Secrets claiming one (tenant, connector, source_id) hold that
tenant, they are not resolved. Which of them won would depend on the order the API
returned them, so one tick would reconcile the instance towards one Secret's
credentials and the next towards the other's — and nothing in either tick would
look wrong.

A Secret naming a connector this build does not ship is reported and otherwise
ignored: there is no descriptor to reconcile it against, and inventing one would
put a connector on the page that no version of the product has.
"""

import sys
from collections import defaultdict
from pathlib import Path

DESCRIPTOR_COLUMNS = 7

#: What an uninstalled descriptor carries where an instance would be.
NOT_INSTALLED = ("", "", "")


def _rows(path: str, columns: int) -> list[list[str]]:
    """TSV rows padded to `columns`, skipping blank lines.

    Padded rather than validated: a trailing empty field is dropped by every
    writer that joins on tabs, and a row short by one would otherwise shift
    every column after it.
    """
    text = Path(path).read_text(encoding="utf-8")
    rows = []
    for line in text.splitlines():
        if not line.strip():
            continue
        fields = line.split("\t")
        fields.extend([""] * (columns - len(fields)))
        rows.append(fields[:columns])
    return rows


def main() -> int:
    if len(sys.argv) not in (3, 4):
        sys.stderr.write("plan_instances: expected <descriptors_tsv> <secrets_tsv> [install_tenant]\n")
        return 2

    descriptors = _rows(sys.argv[1], DESCRIPTOR_COLUMNS)
    secrets = _rows(sys.argv[2], 5)
    tenants = {sys.argv[3]} - {""} if len(sys.argv) == 4 else set()

    known = {row[0]: row for row in descriptors}
    by_instance: dict[tuple[str, str], dict[str, list[tuple[str, str]]]] = defaultdict(lambda: defaultdict(list))
    without_tenant: list[list[str]] = []
    for connector, source_id, secret_name, cfg_hash, tenant in secrets:
        if not tenant:
            if connector in known:
                without_tenant.append([*known[connector], source_id, secret_name, "", ""])
            continue
        tenants.add(tenant)
        if connector not in known:
            sys.stderr.write(
                f"WARN: secret {secret_name} names connector {connector}, which this build does not ship; ignoring it\n"
            )
            continue
        by_instance[tenant, connector][source_id].append((secret_name, cfg_hash))

    # Sorted so one tick's work is in the same order as the next one's: the log
    # is read by comparing ticks, and an order that moves makes that impossible.
    for row in sorted(without_tenant):
        print("\t".join(row))
    for tenant in sorted(tenants):
        for descriptor in sorted(descriptors, key=lambda row: row[0]):
            instances = sorted(by_instance.get((tenant, descriptor[0]), {}).items())
            if not instances:
                print("\t".join([*descriptor, *NOT_INSTALLED, tenant]))
                continue
            for source_id, claims in instances:
                secret_name, cfg_hash = claims[0]
                if len(claims) > 1:
                    secret_name, cfg_hash = ",".join(sorted(name for name, _ in claims)), ""
                print("\t".join([*descriptor, source_id, secret_name, cfg_hash, tenant]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
