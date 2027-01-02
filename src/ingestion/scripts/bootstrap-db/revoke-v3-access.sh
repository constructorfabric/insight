#!/usr/bin/env bash
# Strip the custom assistant's reader and dataset writer where the install no
# longer deploys it. Gating provisioning only stops a role being
# created; an install that turns insight-v3-core off after running it would
# keep credentials holding SELECT on every table and DDL in insight_datasets.
#
# The roles and the users are left standing. What makes them dangerous is
# their grants, and those are what go — a deploy hook that dropped the
# identity would also remove one an operator wired up out of band, and dropping
# is not something this hook can undo on the next run.
#
# Called by create-databases.sh on the disabled branch. Idempotent, and a no-op
# on an install where the role was never created.
# Env: CLICKHOUSE_{URL,USER,PASSWORD} (admin).
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)"
source "$SCRIPT_DIR/../lib/ch-exec.sh"

# Read-only, deliberately: the `CREATE ROLE IF NOT EXISTS` probe its sibling
# scripts use would create the very role this one exists to empty.
strip_role() {
  local role="$1" role_count
  if ! role_count="$(ch_scalar "SELECT count() FROM system.roles WHERE name = '${role}'")"; then
    cat >&2 <<MSG
ERROR: could not read system.roles, so the grants of ${role} cannot be stripped.

       A deploy that carried on here would report success while a disabled
       insight-v3-core kept a credential with those grants. Fix the
       connection or the deploy admin's access to system.roles and re-run, or
       revoke the role's grants by hand.
MSG
    exit 1
  fi

  # An admin without access_management sees no roles at all, which reads as
  # zero here — correct, because such a deploy never created one either.
  if [[ "${role_count}" -eq 0 ]]; then
    echo "  no ${role} role; nothing to strip"
    return 0
  fi

  printf 'REVOKE ALL ON *.* FROM %s' "${role}" | run_ch
  echo "  ${role} stripped of its grants"
}

# insight_v3_ro reads every table; insight_v3_rw creates and drops dataset tables.
strip_role insight_v3_ro
strip_role insight_v3_rw
