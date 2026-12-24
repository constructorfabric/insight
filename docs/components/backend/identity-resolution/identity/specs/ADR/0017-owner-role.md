# ADR-0017: Built-In Owner Role Above Admin

<!-- toc -->

- [Context and Problem Statement](#context-and-problem-statement)
- [Decision Drivers](#decision-drivers)
- [Considered Options](#considered-options)
- [Decision Outcome](#decision-outcome)
  - [Consequences](#consequences)
  - [Confirmation](#confirmation)
- [Traceability](#traceability)

<!-- /toc -->

**ID**: `cpt-insightspec-adr-0017-owner-role`

**Status:** Accepted

## Context and Problem Statement

`admin` was the only built-in role. An admin manages identities, roles
and dashboards, and can make each person an admin. A connector holds a
token that reads the data of the whole organization. An admin could add,
change and remove connectors, so each new admin got that power too.

## Decision Drivers

- A person who can manage dashboards does not need the credentials of
  the organization.
- An admin must not be able to get the higher role without an owner.
- One rule set in one place. The other services read only the result.

## Considered Options

- A second built-in role above `admin`.
- One role for each feature, for example a connector admin.

## Decision Outcome

**Chosen: a second built-in role, `owner`.** Its fixed id is
`a4d11000-0000-4000-8000-000000000003`. Migration `023_owner_role` adds
it. One role for each feature needs a permission system, and one gated
feature does not justify it.

A person who holds `owner` also holds `admin`. `POST` and `DELETE` on
`/v1/person-roles` keep this rule:

| Request | Rule | Refusal |
|---|---|---|
| Grant `owner` | The caller holds `owner` | 403 `owner_role_required` |
| Grant `owner` | The person holds `admin` | 409 `owner_needs_admin` |
| Revoke `owner` | The caller holds `owner` | 403 `owner_role_required` |
| Revoke `owner` | The tenant keeps one owner | 409 `last_owner_protected` |
| Revoke `admin` | The person does not hold `owner` | 409 `owner_keeps_admin` |
| Revoke `admin` | The tenant keeps one admin (ADR-0014) | 409 `last_admin_protected` |

The rules are pure functions in `src/domain/built_in_role.rs`. The
repository locks the `admin` and `owner` assignments of the tenant with
`SELECT … FOR UPDATE`, applies the rules, and writes in the same
transaction. Two requests at the same time cannot break a rule.

`tenants[].admins[].owner: true` in the umbrella values names the first
owners. The `seed-admins` runner grants the role, with the semantics of
the `admin` seed.

### Consequences

- An owner is necessary to add, change or remove a connector. The
  connectors service applies this rule.
- An install has no owner until its values name one.
- The last owner cannot step down. The seed does not grant `owner` again
  to a person who held it, so without this rule the tenant could lose
  its only owner for good.
- A tenant role with the name `owner` gets the name `owner-<role id>` in
  the migration. Its assignments stay.

### Confirmation

- Unit tests of the rules in `src/domain/built_in_role.rs`.
- Live tests in `src/api/http_live_tests.rs` and
  `src/infra/db/person_roles_live_tests.rs`. One live test runs a grant
  of `owner` and a revoke of `admin` at the same time.

## Traceability

- Endpoint: `src/backend/services/identity-resolution/src/api/person_roles.rs`
- Writes: `insert` and `revoke` in `infra/db/person_roles_repo.rs`
- Related: ADR-0012 (admin-only reads), ADR-0014 (last-admin protection)
