# Seed bundle for `config.field_value_map`

Operator decisions binding a vendor value of a standardized field to the
canonical value gold consumes. The file mirrors the table: one dictionary for
every standardized field, no new format per field. Every `*.tsv` here is packed
into the `insight-field-value-map` ConfigMap by `make field-value-map` (chained
into `make deploy`) and applied by the umbrella's `clickhouse-field-value-map`
hook Job on every upgrade. Files other than `defaults.tsv` land in
`config.field_value_map`; `defaults.tsv` lands in `config.field_value_defaults`.

Enable per environment with `clickhouse.fieldValueMap.enabled: true` in
`environments/<env>/values.yaml`. No files here means no rows — never an error.

The ConfigMap name is `$(RELEASE)-field-value-map`, and the chart's default is
`<insight.fullname>-field-value-map`; under a `fullnameOverride` these differ,
so set `clickhouse.fieldValueMap.configMap` explicitly there. The loader logs
the empty mount at WARNING if they ever drift apart.

## Format

Tab-separated, one decision per line. `#` comments and blank lines are ignored;
an optional header line is allowed. Only `note` may be omitted.

```
insight_tenant_id  insight_source_id  data_source  field  source_key  display_name  target_value  note
```

| column              | meaning                                                                      |
|---------------------|------------------------------------------------------------------------------|
| `insight_tenant_id` | the tenant the row belongs to, a lowercase UUID; a row without one is rejected |
| `insight_source_id` | the connector instance the value came from                                    |
| `data_source`       | `github`, `jira`, …                                                           |
| `field`             | what is standardized: `issue_type`, `resolution` or `status_kind`             |
| `source_key`        | the vendor's key for the value (see the `create_task_config_tables` macro)    |
| `display_name`      | the name the decision was made against, so a later rename is detectable       |
| `target_value`      | canonical value; domain per field, listed below                              |
| `note`              | free text for whoever reads the row next                                      |

| field         | target values                              | source key    |
|---------------|--------------------------------------------|---------------|
| `issue_type`  | `bug`, `task`, `unknown`                   | issue type id |
| `resolution`  | `fixed`, `duplicate`, `wontfix`, `unknown` | resolution id |
| `status_kind` | `cancelled`, `verification`, `unknown`     | status id     |

`status_kind` names the statuses the reopen and verification metrics treat
apart: `cancelled` closes an issue with no finished work (a duplicate, a won't
fix), `verification` holds work that is handed over and waits for a check, an
approval or a release. Name each such status: a move from a `verification`
status to a status with no row and no `done` category counts as a return to
work. With no row a status takes the source default. With no default it reads as
`unknown`, and only its lifecycle category counts. On GitHub the cancelled
statuses are `closed:not_planned` and `closed:duplicate`. A close with a
`duplicate` or `wontfix` resolution needs no `status_kind` row.

`assert_open_statuses_have_a_kind` examines each source with at least one
`status_kind` decision. It reports each open status that an issue entered and
that has no decision. A default or a retracted row is not a decision. To keep a
status unclassified, map it to `unknown`.

A `field` outside the supported set is rejected — the loader names the set in
the error. A new field needs its domain in `FIELD_DOMAINS` of the loader and in
the `field_value_domain` macro, and its two lines in
`assert_field_values_are_canonical`. It needs no new file and no new format.

`valid_from`, `recorded_at` and `recorded_by` are not authored here — the loader
stamps them (`valid_from` epoch, i.e. the decision is the baseline for all
history; `recorded_by=gitops`).

## Defaults

`defaults.tsv` assigns, per (tenant, source, field), the value an unmapped
source key falls to. It is required for `issue_type` and `resolution`: with no
row an unmapped key silently reaches gold's hardcoded `unknown` terminal, which
reads exactly like a decision nobody made. The default covers a key only until
an operator maps it.
A `status_kind` default names the kind of every unmapped status, the open ones
too, so `status_kind` needs no row here.
`assert_bound_values_are_mapped` reports each issue type and resolution key
with no `field_value_map` row, also when a default exists. To keep one key
unclassified, map that key to `unknown`. `assert_task_field_value_defaults_exist`
blocks the gold build in CI when a row is absent, and the Grafana rule
`insight-field-value-defaults-missing` reports it in a deployed install. All
four columns are required; `default_value` obeys the same per-field domain as
`target_value`.

```
insight_tenant_id  insight_source_id  field  default_value
```

## Field roles and status categories

Two more reserved files configure a source whose vendor states neither which
field plays which metric role nor what its statuses mean (GitHub, YouTrack).
Same conventions; only `note` may be omitted.

`roles.tsv` lands in `config.task_field_roles`:

```
insight_tenant_id  insight_source_id  data_source  field_id  role  precedence  value_unit  unit_multiplier  note
```

`role` is one of `status`, `assignee`, `issuetype`, `resolution`, `duedate`,
`estimate`, `spent`, `title`, or `ignored` (retracts a built-in default).
`value_unit` is `none` or a time unit gold converts (`seconds`, `minutes`,
`hours`, `days`, `man_days`); `unit_multiplier` turns one stated unit into
seconds — a YouTrack period field is `minutes` / `60`. `precedence` (0-255)
orders several fields bound to one role.

`task-values.tsv` lands in `config.task_value_map`, the lifecycle category of
one value of a status field:

```
insight_tenant_id  insight_source_id  data_source  field_id  value_id  value_display  canonical_value  note
```

`canonical_value` is `new`, `in_progress`, `done` or `undefined`.

## Insert-only

The loader anti-joins each line against the live table on the business key —
`(insight_tenant_id, insight_source_id, data_source, field, source_key)` for the map,
`(insight_tenant_id, insight_source_id, field)` for the defaults,
`(insight_tenant_id, insight_source_id, data_source, field_id)` for roles and
`(insight_tenant_id, insight_source_id, data_source, field_id, value_id)` for task
values — and writes only the
keys with no stored decision. A key that already carries one — including a
retraction (`is_deleted = 1`) — is left untouched, so editing a line here does
NOT change a decision that is already loaded, and re-deploying is a no-op.

That is deliberate. Both tables are ReplacingMergeTrees whose `unique_key`
includes `valid_from` and `recorded_at`, so a re-INSERT does not collide with
the stored row: it becomes a newer decision and silently wins. These files are
a seed for undecided keys only.

To correct a decision that is already loaded, INSERT the correction directly
against ClickHouse with a real `valid_from` / `recorded_at` — the journal keeps
both, and this loader never touches either.
