{#-
  The bootstrap creator of `identity.identity_persons` — the persons-log copy
  that dbt does NOT own the DATA of. Only the identity-resolution service's
  persons-sync writes rows into it (REPLACE PARTITION for each tenant). The
  `account_assignment` view reads it, `person_map` builds on that, and the
  analytics runtime joins `person_map` when it serves a person.

  Called from `on-run-start`
  so a build on an environment where the sync has never run — fresh cluster,
  CI, local k3d — meets an EMPTY table instead of a missing one: the map comes
  out empty, every person resolves to nobody, and metrics report no data rather
  than failing the build.

  The resolver's other input, `identity.identity_inputs`, is deliberately NOT
  created here: dbt owns that relation (an incremental silver model). Creating
  it early would make its first run think it is incremental and filter its own
  seed rows away. The resolver degrades on its own when the relation is absent.

  The `identity` database itself is not created here: `create-databases.sh` is
  the one site that creates a database, and it runs before any dbt build.

  SCHEMA CONTRACT: this DDL is a byte-for-byte copy of COLUMNS, PARTITION_KEY and SORT_KEY in
  src/backend/services/identity-resolution/src/infra/identity_persons.rs —
  the service owns the schema (it mirrors its own MariaDB `persons` log,
  `000_baseline.sql`, minus the generated `value_hash`, plus the `_synced_at`
  watermark). If the service changes the schema, change THIS macro in the
  same PR. A drifted live table gets one full snapshot by EXCHANGE on the next
  sync, but a fresh environment creates the shape of this macro.

  The sync also creates the table. Each full snapshot fills a staging table
  from COLUMNS and EXCHANGEs it with the live table, or RENAMEs it into place
  when no live table exists. This hook finds that table on the next build.

  Why the service does not create the empty table for dbt:
  - The sync writes only when the persons log has rows, and the log is empty
    until the first seed. The seed reads `identity_inputs`, which dbt builds.
  - A create at service startup has no order against the dbt runs. A dbt run
    can start before the service, and `account_assignment` then fails.
  - The datapath suite, the cluster rig and the dbt transform suites run dbt
    without the service. They get the table from this hook only.
-#}

{% macro create_identity_persons() %}
    {% set engine = insight_engine('MergeTree') %}

    {% do run_query("
        CREATE TABLE IF NOT EXISTS identity.identity_persons
        (
            id                  UInt64,
            value_type          String,
            insight_source_type String,
            insight_source_id   UUID,
            insight_tenant_id   UUID,
            value_id            Nullable(String),
            value_full_text     Nullable(String),
            value               Nullable(String),
            value_effective     Nullable(String),
            person_id           UUID,
            author_person_id    UUID,
            reason              Nullable(String),
            created_at          DateTime64(6, 'UTC'),
            _synced_at          DateTime64(3, 'UTC')
        )
        ENGINE = " ~ engine ~ "
        PARTITION BY insight_tenant_id
        ORDER BY (insight_tenant_id, id)
    ") %}
{% endmacro %}
