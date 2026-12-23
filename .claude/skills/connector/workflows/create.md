---
name: connector-create
description: "Create a new Insight Connector package"
---

# Create Connector

Creates a complete Insight Connector package with all required files.

## Phase 1: Gather Information

Ask the user (skip questions where context already provides the answer):

```
[Q1] Category? (collaboration / hr-directory / git / task-tracking / crm / support / ai / wiki)
[Q2] Connector name? (short, lowercase, e.g. m365, bamboohr, jira)
[Q3] API base URL? (e.g. https://graph.microsoft.com/v1.0)
[Q4] Auth type? (oauth2_client_credentials / api_key / bearer / basic)
[Q5] API documentation URL? (optional — will fetch and analyze)
[Q6] What data streams should the connector extract? (e.g. users, activities, tickets)
```

## Phase 2: Research API (if docs URL provided)

1. Fetch API documentation via WebFetch
2. Identify: endpoints, auth flow, pagination pattern, rate limits
3. Identify: available fields per stream, primary keys, cursor fields, and how a later sync finds what changed in each stream, for example an updated-since filter, a changelog, or a sort by update time that stops paging at the saved cursor. A stream with no such way re-reads everything on every sync.
4. Summarize findings for user confirmation, naming each stream that re-reads everything

## Phase 3: Create Package

### For nocode (`CONNECTOR_TYPE=nocode`):

**⚠️ Pick the reference connector carefully.** Manifests that work at runtime can still be rejected by the Airbyte Builder UI. Read `src/ingestion/tools/declarative-connector/README.md` §"Builder-UI compatibility — hard rules" before copying anything.

Builder-UI-compatible references (OK to copy):
- `src/ingestion/connectors/collaboration/zoom/connector.yaml`
- `src/ingestion/connectors/collaboration/m365/connector.yaml`

**Do NOT copy from**:
- `src/ingestion/connectors/task-tracking/jira/connector.yaml` — uses whole-object `$ref` (`#/definitions/auth`, `#/definitions/paginator`, `#/streams/N`) which the Builder strict validator rejects. It loads via the CDK runtime but cannot be opened in the Builder UI without full expansion.

Create files:

#### 3.1 `connector.yaml` — Airbyte declarative manifest

The manifest MUST be compatible with Airbyte Builder (import/export without manual fixes).

**Manifest version**: Use `version: 7.0.4` for new connectors. Existing connectors may use older versions (e.g. 6.44.0, 6.60.9) — do NOT change their version unless upgrading. The version refers to the Airbyte CDK declarative schema version. Breaking changes between 6.x and 7.x:
- v7 requires `type: DeclarativeSource` at top level
- v7 field definitions use `type: AddedFieldDefinition` explicitly
- v7 schemas use `http://json-schema.org/schema#` (not `draft-07`)

**Top-level structure** (order matters for Builder compatibility):

```yaml
version: 7.0.4
type: DeclarativeSource

check:
  type: CheckStream
  stream_names:
    - <lightest_stream>

definitions:
  linked:
    ...

streams:
  - type: DeclarativeStream
    ...

concurrency_level:
  type: ConcurrencyLevel
  default_concurrency: 4

spec:
  ...

metadata:
  autoImportSchema:
    <stream_name>: true
```

**`definitions.linked` pattern** — Builder uses granular `$ref` linking, NOT whole-object refs:

```yaml
definitions:
  linked:
    HttpRequester:
      url_base: https://api.example.com/v1
      authenticator:
        type: BasicHttpAuthenticator
        username: "{{ config['<prefix>_api_key'] }}"
        password: x
      request_headers:
        Accept: application/json
    SimpleRetriever:
      paginator:
        type: NoPagination
```

Each stream references individual properties from `definitions.linked`:

```yaml
requester:
  type: HttpRequester
  url_base:
    $ref: "#/definitions/linked/HttpRequester/url_base"
  authenticator:
    $ref: "#/definitions/linked/HttpRequester/authenticator"
  request_headers:
    $ref: "#/definitions/linked/HttpRequester/request_headers"
  path: <stream_specific_path>
```

Do NOT put `error_handler` in `definitions.linked` — Builder strips linked error handlers. Error handling is either per-stream in the requester or handled by the runtime.

**Streams go at root level** (`streams:`), NOT under `definitions`. They reference definitions via `$ref`.

**`check` block** goes BEFORE `definitions`, at the top of the manifest (after version/type). Use the lightest stream for the health check.

**`transformations` with AddFields** — each field item MUST have `type: AddedFieldDefinition`:

```yaml
transformations:
  - type: AddFields
    fields:
      - type: AddedFieldDefinition
        path:
          - tenant_id
        value: "{{ config['insight_tenant_id'] }}"
      - type: AddedFieldDefinition
        path:
          - insight_source_id
        value: "{{ config['insight_source_id'] }}"
      - type: AddedFieldDefinition
        path:
          - unique_key
        value: >-
          {{ config['insight_tenant_id'] }}-{{ config['insight_source_id']
          }}-{{ record['<primary_field>'] }}
```

Only inject: `tenant_id`, `insight_source_id`, `unique_key`, and optionally `raw_data` for configurable streams. Do NOT add `_source` or `_extracted_at` — dbt models handle source tagging, and Airbyte auto-generates `_airbyte_extracted_at`.

Two hard rules for every `AddFields` target, each learned from silent data loss:

- **Declare every `AddFields` target as `string` in the inline schema** (plus `"null"`). Jinja renders to a string, and the destination's typing step coerces it into the declared type: numbers and booleans coerce fine, but a declared `object`/deep ADF shape cannot be built from a string — the destination NULLs the field and records `{"change":"NULLED","reason":"DESTINATION_SERIALIZATION_ERROR"}` in `_airbyte_meta`, on every sync, while the source still has the data. A `tojson` projection is a string; declare it `string`, never the shape of the JSON inside it.
- **Do not re-project payload fields the record already carries** (`email` ← `emailAddress`-style snake_case aliases). It doubles storage, forces the schema to describe the same value twice, and creates exactly the type-mismatch surface above. Renames and typing belong in the dbt staging model. The only values that may be injected are the ones that exist solely at extraction time: config values (`tenant_id`, `insight_source_id`), `unique_key`, `stream_partition.*` context (a substream's parent id), and cursor hoists for nested `cursor_field` (see Common failure modes).

Detection for the first rule on a live instance: `SELECT count() FROM <bronze_table> WHERE position(_airbyte_meta, 'NULLED') > 0` — anything non-zero means the destination is dropping fields.

**Schema rules** — must match Builder output format:

```yaml
schema_loader:
  type: InlineSchemaLoader
  schema:
    type: object
    $schema: http://json-schema.org/schema#
    properties:
      unique_key:
        type: string
      tenant_id:
        type:
          - string
          - "null"
      insight_source_id:
        type:
          - string
          - "null"
      # ... source fields with [type, "null"] order
    required:
      - unique_key
    additionalProperties: true
```

Schema specifics:
- Use `http://json-schema.org/schema#` (Builder output), NOT `http://json-schema.org/draft-07/schema#`
- Type arrays: `[type, "null"]` not `["null", type]`
- MUST include `required: [unique_key]`
- MUST include `additionalProperties: true`
- **Dynamic-key objects**: when an object uses data-driven keys (dates, IDs, locales) instead of fixed field names, define it as `type: object` with `additionalProperties: true` and do NOT list sample keys in `properties` -- Builder's `autoImportSchema` will hardcode sample keys, which must be removed.

**BasicHttpAuthenticator warning**: when using `BasicHttpAuthenticator`, Builder auto-adds `username` and `password` to `spec.connection_specification`. These are Builder artifacts — they map from the authenticator config fields and should NOT be added to K8s Secrets. The real credential fields use source-specific prefixes (e.g. `bamboohr_api_key`).

MUST include:
- `check` block at the top with the lightest stream
- `definitions.linked` block with reusable components (auth, paginator) using granular `$ref`
- `streams` at root level with `transformations` containing `AddFields` (with `AddedFieldDefinition` type on each item)
- `concurrency_level` section
- `metadata` section with `autoImportSchema`
- `spec.connection_specification` with `insight_tenant_id` and `insight_source_id` as required fields
- All config fields with source-specific prefixes (e.g. `azure_*`, `github_*`, `jira_*`)
- `InlineSchemaLoader` with schema following Builder conventions (see above)
- Incremental sync with computed dates (no config params for start/end)

MUST NOT:
- Use whole-object `$ref` (`#/definitions/auth`, `#/definitions/paginator`, `#/streams/N`, `#/definitions/add_fields`). Builder strict validator only accepts granular leaf-field `$ref` into `definitions.linked.<Component>/<field>`. For substream parents (`parent_stream_configs[0].stream`) and any object that cannot be leafed, inline the full definition or duplicate.
- Put template strings in request params that collide with API datetime dialects. YouTrack `updated: ` expects ISO 8601 with `T` separator, no braces, no spaces. Jira JQL expects `"YYYY-MM-DD HH:MM"` with space, no T. Always run `source.sh check <tenant>` against a real instance to confirm.
- Convert epoch-millisecond cursor fields via a transformation like `"{{ format_datetime(record['updated'] / 1000, '%Y-%m-%dT%H:%M:%S') }}"` in `AddedFieldDefinition.value`. The value does not reliably interpolate before `cursor.observe()` sees it, and you'll get a runtime error with the literal Jinja template as the cursor value. Use Airbyte's native `%ms` (or `%s`, `%s_as_float`, `%epoch_microseconds`) token in `DatetimeBasedCursor.cursor_datetime_formats` instead. See `src/ingestion/tools/declarative-connector/README.md` §"Epoch millisecond cursors" for the exact pattern.
- Route substreams through nullable parent fields (e.g. `parent_key: id_readable` / `record.get('idReadable')`). Use the parent's stable internal id (`record['id']`, surfaced as `youtrack_id` etc.). A `null` from the API silently routes to `.../None/<endpoint>` which 404s and drops the entire partition.
- Use a heavy stream (large per-record payloads, e.g. Jira `fields=*all` + `expand=names`) as a `SubstreamPartitionRouter` parent. The CDK **auto-caches every parent's HTTP responses in a SQLite requests-cache**; with multi-MB responses the cache balloons and the read stalls silently — job stays "running", CPU busy, **0 records emitted, forever**. Instead, split roles: add a dedicated lightweight key-enumeration parent stream that requests a minimal field set (e.g. `fields: updated` — id/key arrive top-level for free) and point all children at it; keep the full-payload stream as a plain emitter (non-parent streams are not cached). This mirrors the official `source-jira` (`board_issues` parent uses `fields: ['key','created','updated']`; only the terminal `issues` emitter uses `*all`). Reference implementation: `jira_issue_keys` in `task-tracking/jira/connector.yaml`.

- Set `concurrency_level.default_concurrency: 1`. With a single worker the concurrent CDK **self-deadlocks** once one sync generates ≥ ~10k partitions (the CDK futures limit): the only worker thread runs `generate_partitions` and throttles on "futures limit reached" (`partition_enqueuer.py`), while the partition-read futures it waits on have no other worker to run them. Symptom: CPU-busy spin, zero I/O, zero records, forever — and the records counter freezing at exactly 10000 is the fingerprint. Full-window fan-out streams (e.g. `jira_issue_history`, `wiki_page_versions`) can reach that partition count. Use `default_concurrency: 4`.

Substream-parent rules:
- Reconcile auto-selects **every** discovered stream — there is no "helper, don't sync it" escape for top-level streams. A lightweight parent defined at top level WILL land as a bronze table, so it MUST carry the standard `tenant_id`/`insight_source_id`/`unique_key` stamp like every other stream (catalog normalization fails on a keyless stream). Alternative: define the parent **inline inside `partition_router.parent_stream_configs[].stream`** (see `_scrum_boards` inside jira's `jira_sprints`) — inline parents are invisible to `discover`, so no table appears; they are still response-cached, so keep them lightweight too.
- The `cursor_field` of `DatetimeBasedCursor` is read from the **top level** of the emitted record. If the API nests it (Jira `/search/jql` returns `fields.updated`), hoist it via `AddFields` (`value: "{{ (record.get('fields') or {}).get('updated') }}"`) — otherwise the cursor never observes values and state never advances, silently re-reading the full window every sync.

NOTE on integer-typed slots: Airbyte declarative CDK accepts BOTH integers AND Jinja-interpolated strings for `OffsetIncrement.page_size`, `CursorPagination.page_size`, and similar slots — `page_size: "{{ config.get('x_page_size', 100) }}"` is valid and recommended for config-driven pagination.

See `src/ingestion/tools/declarative-connector/README.md` for the full Builder-UI rules list and datetime pitfalls.

#### 3.2 `descriptor.yaml`

```yaml
name: <connector_name>
title: "<Display Name>"            # the name the portal catalog shows
version: "1.0.0"                   # THREE components — see the warning below
schedule: "0 2 * * *"
dbt_select: "tag:<slug>+"          # <slug> = this descriptor's `name`, hyphen and all (see §3.5 NAMING)
workflow: sync

connection:
  namespace: "bronze_<snake>"      # <snake> = <slug> with '-' → '_'
```

> **`version:` MUST be strict semver `MAJOR.MINOR.PATCH` — three components, no
> leading zeros.** `"1.0"` and `"2026.05.04"` are FATAL for any descriptor that
> also declares an `images:` block (§3.7): the CI `bump-descriptors` job feeds
> such descriptors to `bump-descriptor-version.sh`, which hard-fails on them.
>
> That job runs **only on the push to `main`, never on the PR** — so a bad
> version passes review green and breaks *after* merge: `bump-descriptors`
> aborts, `images.cdk.image` is never patched, and the connector stays
> undeployable. Run the local guard in §3.8 before opening the PR.

All streams from the manifest are synced. Sync mode is auto-detected by Airbyte discover (`incremental` if supported, otherwise `full_refresh`).

The portal catalog (`scripts/ci/connector_catalog.py`) reads three more descriptor keys:

- `title` is required.
- `egress_fields` maps each config field that names a network address to `url` or `host`. The generator splits each key into whole words (snake case, kebab case and camel case). It fails when a word is `url`, `uri`, `host`, `hostname`, `server` or `endpoint`, or the field has `format: uri`, and `egress_fields` does not list the field.
- `operator_fields` lists optional config fields that the portal form must not show, for example a file path inside the pod.

```yaml
egress_fields:
  <prefix>_base_url: url
```

The generator also fails when a config field names a credential and the spec
does not mark it `airbyte_secret: true`. A key names a credential when one of
its whole words is `token`, `secret`, `password`, `passwd`, `key` or `apikey`.
The portal then shows the field as a secret, and the API never returns its value.

#### 3.3 K8s Secret example — `src/ingestion/secrets/connectors/<name>.yaml.example`

All connector credentials are stored as K8s Secrets, not inline in tenant YAML. Create the example file:

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-<connector_name>-main
  labels:
    app.kubernetes.io/part-of: insight
  annotations:
    insight.cyberfabric.com/connector: <connector_name>
    insight.cyberfabric.com/source-id: <connector_name>-main
type: Opaque
stringData:
  <prefix>_field1: "CHANGE_ME"
  <prefix>_field2: "CHANGE_ME"
```

Rules:
- File goes to `src/ingestion/secrets/connectors/<name>.yaml.example` (committed to git)
- Real secrets go to `src/ingestion/secrets/connectors/<name>.yaml` (gitignored)
- Secret name pattern: `insight-<connector_name>-<source_id_suffix>`
- Labels: `app.kubernetes.io/part-of: insight`
- Annotations: `insight.cyberfabric.com/connector: <name>`, `insight.cyberfabric.com/source-id: <name>-main`
- `stringData` keys MUST match `spec.connection_specification` property names (with source-specific prefixes)
- Do NOT include `insight_tenant_id` or `insight_source_id` — reconcile injects these
- Do NOT include `username`/`password` if using `BasicHttpAuthenticator` — these are Builder artifacts

#### 3.4 `README.md` — Connector documentation

```markdown
# <Connector Name> Connector

<One-line description of what data this connector extracts and the auth method.>

## Prerequisites

1. <How to get credentials from the source system>

## K8s Secret

\`\`\`yaml
<Full K8s Secret YAML — same as the .yaml.example>
\`\`\`

### Fields

| Field | Required | Description |
|-------|----------|-------------|
| `<prefix>_field` | Yes/No | <description> |

> **Note on `username` / `password` spec fields.** (only if BasicHttpAuthenticator)
> <explanation that these are Builder artifacts>

### Automatically injected

| Field | Source |
|-------|--------|
| `insight_tenant_id` | `tenant_id` from tenant YAML |
| `insight_source_id` | `insight.cyberfabric.com/source-id` annotation |

### Local development

Create `src/ingestion/secrets/connectors/<name>.yaml` (gitignored) from the example:

\`\`\`bash
cp src/ingestion/secrets/connectors/<name>.yaml.example src/ingestion/secrets/connectors/<name>.yaml
# Fill in real values, then apply:
kubectl apply -f src/ingestion/secrets/connectors/<name>.yaml
\`\`\`

## Streams

| Stream | Description | Sync Mode |
|--------|-------------|-----------|

## Silver Targets

- `class_<domain>` — <description>
```

#### 3.5 `dbt/<connector_name>__<domain>.sql`

> **NAMING — two forms, do not mix them up (this bites hyphenated connectors):**
> - **slug** = the descriptor `name` exactly, e.g. `zulip-proxy` (keep the hyphen). This is also the Argo `data_source`.
> - **snake** = slug with `-`→`_`, e.g. `zulip_proxy`.
>
> Use **snake** for: model file prefix (`<snake>__<domain>.sql`), `source('bronze_<snake>', …)`, the `bronze_<snake>` namespace, and `source_type='<snake>'`.
> Use **slug** for: the **first dbt tag** on every model (`tags=['<slug>', …]`) and the descriptor `dbt_select: tag:<slug>+`.
>
> WHY the tag must be the slug, not snake: the `ingestion-pipeline` workflow's silver step (`transform-legacy`) HARDCODES its selector as `tag:{{data_source}}+` (= `tag:<slug>+`) and **ignores** descriptor `dbt_select`. A snake-cased tag (`zulip_proxy`) is then never selected → dbt logs `Nothing to do`, silver tables silently never build. For a hyphen-free connector (e.g. `m365`) slug == snake so it doesn't matter; for `zulip-proxy`/`claude-team`/`ms-entra` it does.

```sql
{{ config(
    materialized='incremental',
    unique_key='unique_key',
    schema='staging',
    tags=['<slug>', 'silver:class_<domain>']
) }}

SELECT
    tenant_id,
    insight_source_id,
    unique_key,
    -- source-specific field mappings
    '<connector_name>' AS source
FROM {{ source('bronze_<snake>', '<stream_name>') }}
{% if is_incremental() %}
WHERE <cursor_field> > (SELECT max(<mapped_field>) FROM {{ this }})
{% endif %}
```

#### 3.6 `dbt/schema.yml`

Define source (bronze database) and model with tests:
- `tenant_id`: not_null
- `insight_source_id`: not_null
- `unique_key`: not_null, unique

#### 3.6b Identity Resolution inputs (REQUIRED when the source exposes a user directory)

If the connector has a stream that enumerates users **with emails** (or another
person-identifying value like employee_id), it MUST feed Identity Resolution
via the standard three-macro chain. Reference implementations:
`collaboration/zoom`, `collaboration/zulip-proxy`, `hr-directory/bamboohr`,
`hr-directory/ms-entra`, `wiki/outline`.

```
<users bronze table>
  -> <snake>__users_snapshot        snapshot() macro — SCD2, appends a row when
                                    tracked columns change
    -> <snake>__users_fields_history fields_history() macro — one row per changed
                                    field per version transition
      -> <snake>__identity_inputs   identity_inputs_from_history() macro —
                                    UPSERT/DELETE observation rows, tagged
                                    silver:identity_inputs
        -> identity.identity_inputs silver/_shared/identity_inputs.sql unions
                                    all contributors via union_by_tag
```

Three models to create. File names / refs use **snake**; the FIRST tag on each
model uses the **slug** (hyphenated `name`) — see §3.5 NAMING. (`<snake>` and
`<slug>` differ only for hyphenated connectors.)

```sql
-- dbt/<snake>__users_snapshot.sql
{{ config(materialized='incremental', incremental_strategy='append',
          schema='staging', tags=['<slug>']) }}
{{ snapshot(
    source_ref=source('bronze_<snake>', '<users_stream>'),
    unique_key_col='unique_key',
    check_cols=['<email_field>', '<display_name_field>', '<status_field>']
) }}
```

```sql
-- dbt/<snake>__users_fields_history.sql
{{ config(materialized='table', schema='staging', tags=['<slug>', 'silver']) }}
{{ fields_history(
    snapshot_ref=ref('<snake>__users_snapshot'),
    entity_id_col='toString(<source_user_id_col>)',   -- MUST yield String — see Rules below
    fields=['<email_field>', '<display_name_field>', '<status_field>']
) }}
```

```sql
-- dbt/<snake>__identity_inputs.sql
{{ config(materialized='incremental', incremental_strategy='append',
          schema='staging', tags=['<slug>', 'silver', 'silver:identity_inputs']) }}
{{ identity_inputs_from_history(
    fields_history_ref=ref('<snake>__users_fields_history'),
    source_type='<snake>',
    identity_fields=[
        {'field': '<email_field>', 'value_type': 'email',        'value_field_name': 'bronze_<snake>.<users_stream>.<email_field>'},
        {'field': '<name_field>',  'value_type': 'display_name', 'value_field_name': 'bronze_<snake>.<users_stream>.<name_field>'},
    ],
    deactivation_condition="field_name = '<status_field>' AND lower(new_value) = '<inactive_value>'"
) }}
```

Rules:
- `entity_id_col` is the SOURCE-side stable user id (e.g. `user_id`, `id`) —
  the macro emits the canonical `value_type='id'` binding row from it
  automatically (ADR-0002); do NOT list it in `identity_fields`.
- `entity_id_col` MUST evaluate to a **String**. The macro emits `entity_id`
  into the `value` column, which is `String` in every other branch — if the
  source id is numeric (ClickHouse `Decimal`/`Int`, common when the bronze
  field is a JSON number, e.g. zulip-proxy `id`), the final `UNION ALL` fails
  with `Code 386 NO_COMMON_TYPE: no supertype for String, Decimal(…)`. Wrap
  numeric ids: `entity_id_col='toString(id)'`. (A natively-string id like a
  GUID or `unique_key` needs no wrap — that's why zoom/ms-entra pass bare `id`.)
- `check_cols` (snapshot) and `fields` (fields_history) must be the same list —
  every field whose change should produce a history row. Booleans are fine:
  `fields_history` stringifies via `toString()`, so a ClickHouse Bool becomes
  `'true'`/`'false'` — compare with `lower(new_value) = 'true'` in
  `deactivation_condition`.
- The snapshot reads its source with `FINAL`; bronze tables are
  ReplacingMergeTree by construction (the destination creates them via
  append_dedup), so `FINAL` is always well-defined.
- Add `-- depends_on: {{ ref('<snake>__identity_inputs') }}` to
  `src/ingestion/silver/_shared/identity_inputs.sql` so the first run
  materialises the staging model before the shared union.
- Document the chain and contributed value types in the connector README.
- If the source exposes NO user directory (e.g. Confluence — author ids only,
  no emails), skip this section and document in the README how identities
  resolve instead (cross-connector JOIN, Silver Step 2 direct mapping).

#### 3.6c Surfacing the connector in a dashboard metric (silver class → gold evidence → registry)

> **A connector that only reaches silver does NOT appear in the UI on its own.**
> Tagging a model `silver:class_<X>` makes `union_by_tag` fold it into the shared
> `silver.class_<X>` table. Past that, a metric reaches the portal through a gold
> evidence model and a registry entry. Skip this section if the connector is
> bronze-only or no gold evidence model reads its silver class (then say so in the
> README).

The data path for a dashboard metric:

```
bronze_<snake>.<stream>
  → <snake>__<class>.sql                (silver, tag silver:class_<X>)   ← §3.5
    → silver.class_<X>                  (union_by_tag — AUTOMATIC)
      → insight.<family>_metric_evidence     (gold dbt model)            ← layer A
        → insight.<family>_metric_observations  (gold dbt, AUTOMATIC)
          → registry.yaml source / measure / metric  (reconciled at migrate) ← layer B
            → POST /v1/metric-results → portal lens or overview          ← layer C
```

`<family>` is the relation prefix of one registry source (`ai`, `ai_cost`, `ci`,
`collab`, `git`, `task`, `wiki`). Gold evidence models read the whole class rather
than one source, but each measure's branch can still filter or join its rows away —
an e-mail shape filter, a `data_source` mapping, a join to another class. A connector
counts in a measure only when that branch accepts its rows.

- **Layer 0 — silver class build edge.** Add
  `-- depends_on: {{ ref('<snake>__<class>') }}` to
  `src/ingestion/silver/<domain>/class_<X>.sql`. `union_by_tag` already includes
  your model at SQL level once its table exists; this edge makes a
  `tag:<slug>+` prod run rebuild the class (and the e2e rig's `derive_selectors`
  build it from the `silver:` tag).

  Two ways this edge bites back, both of which break the class for EVERY source:
  1. **Column types must match the siblings exactly.** `union_by_tag` UNION ALLs
     the branches, so one differently-typed column raises `Code: 386
     NO_COMMON_TYPE` and the shared class stops building. Check first:
     `grep -rn '<col>' src/ingestion/connectors/*/*/dbt/*__<class>.sql`.
     See §3.8 step 2.
  2. **The `depends_on` is hard.** Once added, the class model cannot build
     unless your staging model does — and your staging model cannot build
     unless your bronze database exists, which requires the
     `connectors-config.yaml` entry from §3.8 step 1.
- **Layer A — gold evidence.** In `src/ingestion/gold/<family>_metric_evidence.sql`:
  - **Existing measure:** read the branch that emits each measure the connector
    should feed and confirm its filters and joins accept the connector's rows
    (keys, `data_source` values, the classes it joins); extend the branch where they
    do not. Give the source's dimension value a display label in the family's label macro
    (`collab_tool_label`, `ai_tool_label`, `git_source_label` under
    `src/ingestion/dbt/macros/`); an unmapped value shows as its raw code. If the
    source contributes account ids to identity, map its `data_source` to the
    identity source type where the model sets `account_source_type` (see
    `git_metric_evidence.sql`); otherwise resolution falls back to email.
  - **New measure:** add a branch emitting the new `measure_key` with the shape
    macros in `src/ingestion/dbt/macros/metric_observation_measures.sql`. Key the
    row by the source identity (`normalized_email(...)`), never by a resolved person:
    the analytics service resolves through `identity.person_map` while it serves.
  - **New family:** a new `<family>_metric_evidence.sql` and
    `<family>_metric_observations.sql` pair built with `metric_evidence_table()` /
    `metric_observations_table()`. Only for a genuinely new subject area.
- **Layer B — registry.** In
  `src/backend/services/analytics/src/domain/metric_definitions/registry.yaml`, list
  a new measure under its source (`key`, `evidence_granularity`) and add the metric
  under `metrics:` (a `metric_key` with the prefix the source's metrics already use, `source_key`, `subject`, label,
  description, `format`, `direction`, `entity_type`, `computation`, `inputs`,
  `dimensions`). The `migrate` job reconciles the registry into the MariaDB
  definition tables; there is no hand-written analytics migration and no catalog row.
  Regenerate the committed passports or the drift test fails:
  `cargo run -p analytics -- passports > src/backend/services/analytics/src/domain/metric_definitions/passports.md`.
- **Layer C — portal placement.** A new `metric_key` appears on a lens or overview
  only where `src/frontend/src/lib/portal/lens-configs.ts` or `overview-configs.ts`
  lists it. A source joining an existing measure needs no change here.

Then prove the chain with a `/metric-test` fixture (see that skill): seed bronze,
request the metric from `/v1/metric-results`, and assert the value the connector
contributes.

### For CDK (`CONNECTOR_TYPE=cdk`):

Create the Python package in the connector directory
(`src/ingestion/connectors/<category>/<name>/`), beside `descriptor.yaml`:

#### 3.1 `source_<name>/__init__.py`
#### 3.2 `source_<name>/source.py`

```python
from airbyte_cdk.sources import AbstractSource

class Source<Name>(AbstractSource):
    def check_connection(self, logger, config):
        # Validate credentials
        ...

    def streams(self, config):
        tenant_id = config["insight_tenant_id"]
        source_id = config["insight_source_id"]
        return [
            Stream1(tenant_id=tenant_id, source_id=source_id, ...),
        ]
```

Each stream MUST inject `tenant_id`, `insight_source_id`, `unique_key` in `parse_response()`:

```python
def parse_response(self, response, **kwargs):
    for record in response.json()["data"]:
        record["tenant_id"] = self.tenant_id
        record["insight_source_id"] = self.source_id
        record["unique_key"] = f"{self.tenant_id}-{self.source_id}-{record['id']}"
        yield record
```

#### 3.3 `source_<name>/spec.json` and `source_<name>/schemas/<stream>.json`

`spec.json` holds the connection specification, in the
`{"connectionSpecification": {...}}` form that `spec()` returns. The catalog
generator reads the one `source_*/spec.json` of the connector directory and
fails when it finds none or more than one.

#### 3.4 `pyproject.toml`
#### 3.5 `Dockerfile`
#### 3.6 Same descriptor.yaml, K8s Secret example, README.md, dbt/ as nocode

## Phase 3.7: Image-bearing connector requirements (CRITICAL when Dockerfile present)

If your connector ships at least one `Dockerfile` under its connector directory (CDK source, enrich sidecar, future bootstrap or migrator container), you MUST declare every such image in your `descriptor.yaml.images:` block. CI uses **dynamic discovery** — it scans every descriptor on every run and builds whatever is declared. Adding a new connector with images is a descriptor edit; CI follows automatically.


### 1. Descriptor `images:` block (REQUIRED for every Dockerfile)

In `descriptor.yaml`, after `workflow:` and before `dbt_select:`, add a map-style `images:` block. The map's keys are free-form identifiers; the **reserved** keys `cdk` and `enrich` have runtime semantics (reconcile and the enrich workflow read them respectively).

```yaml
images:
  cdk:                                              # reserved key for CDK source images
    name: source-<connector>-insight                # GHCR image short name (no registry prefix, no tag)
    dockerfile: ./Dockerfile                        # leading "./" mandatory
    context: .                                      # build context relative to connector dir
    image: ""                                       # full ref; empty until first CI build
  enrich:                                           # reserved key for enrich sidecars
    name: insight-<connector>-enrich
    dockerfile: ./enrich/Dockerfile
    context: ./enrich
    image: ""
```

**Field semantics:**
- `name` — pushed to `${IMAGE_PREFIX}/<name>`.
- `dockerfile` — path RELATIVE to connector directory, with leading `./`.
- `context` — build context path, RELATIVE to connector directory, with leading `./` (`./` alone means connector root).
- `image` — full image reference. CI patches this field on every successful push. Empty string `""` is allowed for not-yet-published images.

**No top-level `cdk_image:` or `enrich_image:` fields.** CI rejects any descriptor that carries these legacy fields.

### 2. CI build wiring (none — discovery is automatic)

Build identity (`name`, `dockerfile`, `context`) is read from your descriptor at job time. `.github/workflows/build-images.yml` needs no per-connector edit: its `discover-images` job scans every descriptor's `images:` map, builds an entry when a changed path lives under `<connector_dir>/<context>/`, and ignores a change to `descriptor.yaml` alone — that exclusion stops the bump-descriptors commit from re-triggering the build. The workflow's `on.push.paths` already covers `src/ingestion/**`.

If a connector has both `images.cdk` (`context: .`) and `images.enrich` (`context: ./enrich`), a change inside `enrich/**` rebuilds only the enrich image; a change elsewhere in the connector dir rebuilds only the cdk image; a change touching both areas rebuilds both. `discover` handles this with no per-connector code.

### 3. bump-descriptors invocation (typically no skill action needed)

The `bump-descriptors` job uses the same `discover` output to know which descriptors to patch and which keys to update. Patching is universal: for every entry that built this run, it (1) patches `images.<key>.image` with the new full ref AND (2) bumps `descriptor.version` by one minor increment (X.Y.Z → X.(Y+1).0).

```bash
# pseudo-code; the actual implementation lives in build-images.yml
for entry in discover.matrix:
  if entry.built_in_this_run:
    yq -i ".images.${entry.key}.image = \"${IMAGE_PREFIX}/${entry.name}:${BUILD_TAG}\"" \
      "${entry.connector_dir}/descriptor.yaml"

# then dedupe by connector_dir and bump version once per descriptor:
for connector_dir in unique(discover.matrix[].connector_dir):
  .github/workflows/scripts/bump-descriptor-version.sh \
    --descriptor "${connector_dir}/descriptor.yaml"
```

The minor version bump makes reconcile classify the diff as `bump_kind: minor` → catalog re-discovery on the next deploy, no `dbt --full-refresh`.

**Strict-semver gate (FATAL)**: `bump-descriptor-version.sh` rejects values that aren't strict semver `MAJOR.MINOR.PATCH` — no leading zeros, no `v` prefix, no pre-release suffix, no two-segment forms. Date-style legacy values like `2026.05.04` and two-segment like `1.0` fail loud, halting the CI job.

Because that job runs **only on the push to `main`**, a bad version does not fail your PR — it fails after merge and leaves `images.<key>.image` empty, so reconcile WARN+skips the connector and it never deploys. Verify locally before merge with the guard in §3.8; do NOT rely on a green PR.

No per-connector wiring in `bump-descriptors` itself. Your descriptor declaring `images:` plus a strict-semver `version:` IS your wiring.

### Doneness validation

After your descriptor edit lands, run:

```bash
cfs --json validate --artifact src/ingestion/connectors/<category>/<name>/descriptor.yaml
yq '.images' src/ingestion/connectors/<category>/<name>/descriptor.yaml   # confirm block present
yq '.cdk_image, .enrich_image' src/ingestion/connectors/<category>/<name>/descriptor.yaml   # MUST return null (no top-level legacy fields)
```

`workflows/validate.md` Rule `connector-images-block` lists the descriptor checks. The executable pre-merge gate is `scripts/ci/connector_wiring.py` (§3.8).

## Phase 3.8: Repo-wide wiring (EVERY connector, nocode and cdk)

A connector package can be complete and still be *half-landed*: correct on its
own, but not registered in the repo-wide files that other machinery iterates.
A missing registry edit breaks `bootstrap-db.sh` for every developer and leaves
the connector undeployable.

### 1. Register in `connectors-config.yaml` (REQUIRED — no exceptions)

`src/ingestion/scripts/bootstrap-db/connectors-config.yaml` is a tracked,
generated file that drives `bootstrap-db.sh` — the script that builds a full
ClickHouse from scratch — and the datapath suite, which runs it to create bronze.
A connector missing from it never gets its bronze database created, so its dbt
models fail with `Code: 81 UNKNOWN_DATABASE`, `bootstrap-db.sh` trips `set -e`,
and every model downstream of the failure is skipped.

Generate ONLY your fragment and merge it in by hand, keeping the file's
domain grouping:

```bash
cd src/ingestion/scripts/bootstrap-db
./generate-connectors-config.sh '<category>/<name>'
```

Regenerate only your own fragment: a whole-file regeneration rewrites every
connector's entry and buries your change in unrelated churn.

Fake credentials are fine — bootstrap only calls `discover`, which builds the
catalog from the connector's static schemas, not from the live API.

### 2. Keep shared silver class column types identical

If your connector contributes a `silver:class_<X>`-tagged staging model (§3.6c
Layer 0), `union_by_tag` UNION ALLs your view with every sibling source's. A
column you type differently from the others raises `Code: 386 NO_COMMON_TYPE`
and takes the whole shared class table down — for all sources, not just yours.

Before writing a `CAST(NULL AS <type>) AS <col>` placeholder, check what the
siblings use:

```bash
grep -rn '<col>' src/ingestion/connectors/*/*/dbt/*__<class>.sql
```

Agreement is per column: one source's `CAST(NULL AS Nullable(UUID)) AS <col>`
against a sibling's `Nullable(String)` breaks the class, while a column that is
`Nullable(UUID)` in every source is fine.

### 3. Give the connector its own data checks (`connector_quality`)

A dbt data test that reads the connector's own tables runs in exactly one place,
and picking the wrong catalog means it runs NOWHERE or runs everywhere and
fails. There are two catalogs and they are not interchangeable:

| Tag | Runs | May read |
|-----|------|----------|
| `data_quality` | scheduled Argo CronWorkflow, install-wide, on its own clock | silver / gold ONLY |
| `connector_quality` | the `connector-checks` step at the end of THIS connector's pipeline, right after its transform | that connector's bronze and staging as well |

An **untagged** test runs nowhere at all: no cluster ever invokes a bare
`dbt test`, only these two selectors. A bronze-reading test tagged
`data_quality` is worse than useless — the scheduled catalog runs install-wide,
and on a tenant where your connector is absent the test errors on a missing
table.

The file goes in `src/ingestion/dbt/tests/<domain>/assert_<subject>_<rule>.sql`
next to the other checks of that domain (the connector's own directory when it
has one, e.g. `tests/jira/`, otherwise the domain's — `tests/task/`,
`tests/git/`, `tests/collaboration/`). Write the check with BOTH tags — the second is
the connector's slug:

```jinja
{{ config(
    severity='warn',
    tags=['connector_quality', '<connector-name>'],
    store_failures=true,
    meta={
        'title': '<the rule, as a statement that is true when the test passes>',
        'domain': '<task-tracking | ai | collab | hr | ...>',
        'category': '<completeness | consistency | coverage | grain | traceability | ...>',
        'tier': '<error | warn>',
        'remediation': '<what an operator does about it, and how to tell the causes apart>'
    }
) }}
```

The connector tag is **not optional decoration**. The step selects
`tag:connector_quality,tag:{{data_source}}`, an INTERSECTION, and `data_source`
is the connector slug (`data_source = args.connector` in
`render_cronworkflow.py`) — so the tag must equal the `name:` in your
descriptor. Miss it and your check matches nothing and runs on no sync.

No chart change is needed. The `connector-checks` step is generic: it depends on
`transform-jira-silver.Succeeded || transform-legacy.Succeeded`, and every
connector except jira takes the `transform-legacy` path.

The step is **non-blocking by construction** — bronze has landed and silver is
rebuilt by the time it runs, so failing the workflow would undo nothing.
Findings travel as structured log lines carrying `meta.tier`; alerting reads
those. Write the test so it returns the violating rows (zero rows = pass) and
`LIMIT` the output, since a systemic fault would otherwise emit every row.

**Write at least one check whenever the source states a fact the connector
could silently fail to honour.** The recurring shapes, in the order they are
worth reaching for:

- **A capped collection whose true size the vendor reports.** A nested GraphQL
  connection read with a fixed `first:` and no cursor loses its tail in
  silence. Collect the vendor's `totalCount` alongside the page and compare the
  two — this is the strongest kind of check, because both numbers come from the
  same response and cannot disagree for timing reasons.
- **A stream that must reach every row of another.** A child whose parent
  window can never yield it again is unreachable rather than merely late;
  compare the key sets across the two bronze relations.
- **A value the pipeline must parse rather than pass through.** A round-trip:
  re-derive the parsed form from the raw payload and assert they agree.
- **A field whose identity must hold across two of the connector's relations**
  — the same value named by different ids on the two sides cannot be joined.

Two counsels on what NOT to write. A check comparing numbers that come from
DIFFERENT streams (therefore different moments) fires on a healthy install
whenever the source changes between the two reads — collect the counterpart in
the same response, or ship the number as a column and leave it to a human. And
a check reporting a condition of the SOURCE that the pipeline cannot repair
belongs at `severity='warn'` with the reasons enumerated in `remediation`: a
gate that can never be made to pass stops being a signal and becomes noise
someone routes around.

Verify the selector resolves before you rely on it — both directions:

```bash
cd src/ingestion/dbt
# must list exactly your checks
dbt ls --profiles-dir . --select "tag:connector_quality,tag:<connector-name>"
# must list nothing — proves the check cannot run on another connector's sync
dbt ls --profiles-dir . --select "tag:connector_quality,tag:<other-connector>"
```

A space-separated selector is a UNION, not an intersection: it runs every
connector's checks on every connector's sync.

### 4. Run the wiring guard before you open the PR

```bash
python3 scripts/ci/connector_wiring.py
uv run --python 3.12 --with pydantic --with pyyaml python scripts/ci/connector_catalog.py
```

The second command writes `src/backend/services/connectors/connector-catalog.json`.
Commit that file with the connector. CI runs `connector_catalog.py --check` and
fails when the committed catalog is not current.

The generator compiles each served `pattern` with Node.js 20 or later, as a
browser compiles the `pattern` attribute of an input (the `v` flag). Put
Node.js on `PATH` before you run it. Inside a character class, escape
`( ) [ ] { } / - |`: write `[a-z0-9\-]`, not `[a-z0-9-]`.

Checks strict semver on image-bearing descriptors, `connectors-config.yaml`
registration, the `class_<X>.sql` `depends_on` edge, and cross-source column-type
agreement. Exit 0 = clean; warnings are allowed (an empty `images.*.image` on a
brand-new connector is expected — the first `main` build patches it). This runs
in CI as a step of the `guards` job in `.github/workflows/ci.yml`, so a
failure here blocks the PR — which is the point: it is the only one of these
checks that fires *before* merge.

## Phase 4: Validate Package Structure

After creating all files, run:
```
/connector validate <name>
```

## Phase 5: Local Testing (MANDATORY before Airbyte)

All testing MUST happen locally first before uploading to Airbyte: through `source.sh` for a nocode connector.

A CDK connector has no `connector.yaml`, so `source.sh` and `generate-catalog.sh` refuse it. It runs this phase through the executable its `pyproject.toml` names under `[project.scripts]`, as `uv run --project <connector dir> <executable> <command>`:
- `spec` must print a `SPEC` message. It replaces the two validators of §5.2.
- `check --config <file>`, `discover --config <file>` and `read --config <file> --catalog <file> --state <file>` replace `source.sh check`, `discover` and `read`. The config file holds what `source.sh` builds from the Secret and the tenant file, with each value of the JSON type `spec.json` declares.
- The catalog is the `discover` output, wrapped the way `generate-catalog.sh` wraps it.
- The schemas are the `json_schema` of each stream in the `discover` output. Every cursor field exists in them, as §5.5 requires of a manifest. `generate-schema.sh` (§5.4) and §5.5 serve a nocode manifest.
- The tests are the connector's own suite in `tests/`, covering every stream `discover` returns. §5.7's shared harness and file layout load a manifest. Run the suite from the connector directory with `uv run --locked --extra dev python -m pytest`.

**Airbyte Builder note**: after importing/exporting via Builder, expect these changes to the manifest:
- `username` and `password` fields added to `spec.connection_specification` (Builder artifact from `BasicHttpAuthenticator`). Delete them when the connector does not use them. Otherwise mark `password` with `airbyte_secret: true`: the catalog generator refuses a plain credential field.
- Schema `$schema` normalized to `http://json-schema.org/schema#`
- Field types reordered to `[type, "null"]`
- `metadata.testedStreams` section added with stream hashes

The other changes are normal Builder behaviors, not errors.

### 5.1 Create K8s Secret with credentials

```bash
cp src/ingestion/secrets/connectors/<name>.yaml.example src/ingestion/secrets/connectors/<name>.yaml
# Edit with real credential values
kubectl apply -f src/ingestion/secrets/connectors/<name>.yaml
```

### 5.2 Validate manifest structure (no API call)

Run **both** validators, in order — never skip `validate-strict`. **Working directory** for every command in §5.2–§5.5: `src/ingestion/` (path arguments like `<category>/<name>` are resolved relative to `src/ingestion/connectors/`):

```bash
# cd src/ingestion
./tools/declarative-connector/source.sh validate-strict <category>/<name>   # Builder-UI compat
./tools/declarative-connector/source.sh validate        <category>/<name>   # CDK runtime
```

If `validate-strict` fails, do NOT proceed. Fix per-path errors first — the Builder UI will reject the manifest otherwise. Common `validate-strict` errors and fixes are listed in `src/ingestion/tools/declarative-connector/README.md` §"Debugging strict-validation errors".

If `validate-strict` passes but `validate` fails, there is a runtime problem — usually a bad Jinja expression, a template reference to an undefined config key, or a `$ref` pointing at a path that does not exist.

### 5.3 Check credentials against API

```bash
./tools/declarative-connector/source.sh check <category>/<name> <tenant>
```

### 5.4 Discover streams and generate schema from real data

```bash
./tools/declarative-connector/source.sh discover <category>/<name> <tenant>
./tools/declarative-connector/generate-schema.sh <name> <tenant>
```

This saves real JSON schemas to `connectors/<category>/<name>/schemas/`.

### 5.5 Update manifest with real schema

Replace InlineSchemaLoader schemas in `connector.yaml` with the generated ones from `schemas/`.
Verify that all cursor fields exist in the schema (this prevents ClickHouse destination NPE).

### 5.6 Read data locally — per-stream smoke test (MANDATORY)

Working directory: `src/ingestion/`.

```bash
# cd src/ingestion
./tools/declarative-connector/generate-catalog.sh <category>/<name> <tenant>
```

Then read **each stream in isolation** — not just one combined read. `validate` and `validate-strict` are purely structural; **only a real `read` against the real API catches runtime pitfalls** that the Builder-UI (or Airbyte production) would otherwise hit. Known runtime-only landmines:

| Landmine | Symptom at `read` time | Fix |
|---|---|---|
| `step` without `cursor_granularity` in `DatetimeBasedCursor` | `ValueError: If step is defined, cursor_granularity should be as well and vice-versa` | Add `cursor_granularity: PT1S` (or appropriate ISO duration) alongside `step`. |
| `format_datetime(...)` inside `AddedFieldDefinition.value` for a cursor transformation | `ValueError: No format in [...] matching {{ format_datetime(record['x']/1000, ...) }}` — literal Jinja template stored as record value | Do not transform the cursor field. Use the native `%ms` / `%s` / `%s_as_float` / `%epoch_microseconds` tokens in `cursor_datetime_formats` to parse epoch values directly. |
| `record.get('X', {}).get('Y')` when `record['X']` is present but `null` | `jinja2.exceptions.UndefinedError: 'None' has no attribute 'get'` — defaults on `.get()` only apply to **missing** keys, not `None` values | Replace with `(record.get('X') or {}).get('Y')`. Use the same pattern for every chain that may hit a nullable parent object. |
| Source API query syntax (e.g. YouTrack `updated:`, Jira JQL, Salesforce SOQL) does not match your template | HTTP 400 `invalid_query` from the source | Never trust documentation alone — run `check` against a live tenant and inspect the generated URL. Each API has its own datetime dialect. See `src/ingestion/tools/declarative-connector/README.md` §"Datetime syntax pitfalls". |
| Heavy `SubstreamPartitionRouter` parent (multi-MB responses, e.g. `fields=*all`) | `read` stalls **silently**: CPU stays busy, 0 records emitted for minutes/hours, no error. The parent's SQLite requests-cache (`/tmp/tmp*/<parent_stream>.sqlite` inside the runner) grows to hundreds of MB, then freezes | Split roles: lightweight key-enumeration parent (minimal `fields` request param) + full-payload emitter that is not a parent. Diagnose by watching the cache file size and records-emitted count during `read` — healthy parents stay in the KB range. |
| Some records arrive without a value in the stream's `cursor_field` (system-defined objects, rows never modified) | `read` succeeds; the first real sync then fails on every attempt in the destination: `An attempt to write null into not nullable column '<cursor>'` | Stamp a fallback cursor in the connector (CDK) or an `AddFields` coalesce (nocode); the per-stream script below reports `null_cursor`. |
| `cursor_field` nested in the API response (e.g. Jira `fields.updated`) and not hoisted to the top level | No crash; first read looks fine, but no `STATE` cursor progress — every sync re-reads the full window (resume read returns the same count as the first read) | Add an `AddFields` hoist for the cursor field; include it in the inline schema (`required` if always present). |

**Per-stream `read` pattern** (for thorough testing — saves the full catalog, swaps in single-stream catalog, resets state, runs `read`, captures the emitted `STATE`, then runs `read` a second time to verify cursor advancement). **Working directory: repo root** — the `INGESTION` variable below makes the script independent of `cd` location:

```bash
# cd <repo root>
INGESTION=src/ingestion
CONNECTOR_PATH=<category>/<name>            # e.g. task-tracking/youtrack
CONN=$INGESTION/connectors/$CONNECTOR_PATH
CONNECTOR_NAME=$(basename "$CONN")
TENANT=<tenant>                              # e.g. example-tenant

cp "$CONN/configured_catalog.json" "$CONN/configured_catalog.json.bak"
for stream in $(jq -r '.streams[].stream.name' "$CONN/configured_catalog.json.bak"); do
  # Build single-stream catalog
  jq --arg s "$stream" '.streams |= map(select(.stream.name == $s))' \
     "$CONN/configured_catalog.json.bak" > "$CONN/configured_catalog.json"
  echo '[]' > "$CONN/state.json"

  echo "=== $stream ==="
  log=/tmp/${CONNECTOR_NAME}_${stream}.log

  # First read: from empty state.
  ( bash $INGESTION/tools/declarative-connector/source.sh read "$CONNECTOR_PATH" "$TENANT" > "$log" 2>&1 ) &
  pid=$!; ( sleep 120; kill -TERM $pid 2>/dev/null ) & killer=$!
  wait $pid 2>/dev/null; kill -TERM $killer 2>/dev/null

  # Capture last emitted STATE message and write to state.json so the next read resumes from it.
  python3 - "$log" "$CONN/state.json" <<'PY'
import json, sys
states = []
with open(sys.argv[1]) as f:
    for line in f:
        try: msg = json.loads(line)
        except json.JSONDecodeError: continue
        if msg.get("type") == "STATE":
            states.append(msg.get("state", msg))
if states:
    with open(sys.argv[2], "w") as out:
        json.dump([states[-1]], out)
PY

  # Count records, errors and records the destination would reject for a null cursor.
  python3 - "$log" "$CONN/configured_catalog.json" <<'PY'
import json, sys
stream = json.load(open(sys.argv[2]))["streams"][0]
cursor = stream.get("cursor_field") or stream["stream"].get("default_cursor_field") or []
recs = 0; errs = []; null_cursor = []
for line in open(sys.argv[1]):
    try: o = json.loads(line)
    except json.JSONDecodeError: continue
    if o.get("type") == "RECORD":
        recs += 1
        data = o["record"]["data"]
        for key in cursor:
            data = data.get(key) if isinstance(data, dict) else None
        if cursor and data in (None, ""):
            null_cursor.append(o["record"]["data"].get("unique_key"))
    elif o.get("log", {}).get("level") in ("ERROR", "FATAL"): errs.append(o["log"]["message"][:300])
print(f"  first read:  records={recs}, errors={len(errs)}, null_cursor={len(null_cursor)}")
for e in errs[:2]: print(f"    {e}")
for k in null_cursor[:3]: print(f"    null {'.'.join(cursor)}: {k}")
PY

  # Second read: with persisted state — for incremental streams this must produce a strict subset
  # (often zero records). For full-refresh streams the count typically stays the same.
  log2=/tmp/${CONNECTOR_NAME}_${stream}_resume.log
  ( bash $INGESTION/tools/declarative-connector/source.sh read "$CONNECTOR_PATH" "$TENANT" > "$log2" 2>&1 ) &
  pid=$!; ( sleep 60; kill -TERM $pid 2>/dev/null ) & killer=$!
  wait $pid 2>/dev/null; kill -TERM $killer 2>/dev/null
  python3 -c "
import json
recs = 0; errs = 0
for line in open('$log2'):
    try: o = json.loads(line)
    except: continue
    if o.get('type') == 'RECORD': recs += 1
    elif o.get('log',{}).get('level') in ('ERROR','FATAL'): errs += 1
print(f'  resume read: records={recs}, errors={errs}')
"
done
cp "$CONN/configured_catalog.json.bak" "$CONN/configured_catalog.json"
rm "$CONN/configured_catalog.json.bak"
```

A CDK connector runs the same loop with its own `read`, config file and catalog, as the start of Phase 5 describes.

Acceptance criteria for each stream:
- [ ] First-read record count > 0 (unless source genuinely has no data — rare).
- [ ] Error count = 0 in both runs (any `ERROR` / `FATAL` log message is a runtime bug — fix before deploy).
- [ ] Every emitted record has `tenant_id`, `insight_source_id`, `unique_key`.
- [ ] `null_cursor=0` for every stream that has a cursor field. The destination creates the cursor column NOT NULL, exactly like `unique_key`, so a single record without a cursor value fails every sync attempt (`An attempt to write null into not nullable column '<cursor>'`). Declaring the field in the schema is not enough — the API may omit it on some records (system-defined objects, never-modified rows). Stamp a fallback in the connector (e.g. `createdAt`, else a fixed sentinel that staging maps back to NULL) or pick a cursor every record carries.
- [ ] For substreams, parent records are enumerated first and child records reference valid parent ids (use the parent's stable internal id field — e.g. `youtrack_id` from `record['id']` — for routing, NOT a nullable `record.get('idReadable')`-style field, since YouTrack/Jira can return `null` for human-readable IDs in some payloads).
- [ ] Every `SubstreamPartitionRouter` parent requests a minimal field set; during a substream's `read`, the parent's SQLite requests-cache stays in the KB range (a cache growing to tens/hundreds of MB means a heavy parent — restructure before deploy, see MUST NOT list above).
- [ ] For an incremental stream that reads only changes (the next item covers the rest), the **resume read** (second run, with the captured STATE persisted in `state.json`) returns a strict subset of the first-read records — usually zero. The cursor the first read saved is no older than the newest cursor value among its records. The count test means something only when the first read returned records older than where the resume read starts: the saved cursor, minus any lookback window. A stream with a lookback window re-reads the last days before its cursor on every sync, so set its start date at least a week before those days. When such older records exist and the resume read returns the same count as the first read, the cursor is not advancing and the stream is broken.
- [ ] Some streams read the whole source on every sync, whatever their resume read returns: a full-refresh stream, and an incremental one whose requests neither filter by change nor stop paging at the saved cursor. Give such a stream a cursor and one of those two when reading only changes keeps its meaning; a census that finds deleted records has to read everything. Otherwise the README's Streams section names the stream, gives the reason, and states what one sync costs in requests and records for a source of a size it names, such as 1,000 issues.

If any stream fails, do NOT deploy. Fix the manifest or the CDK code and re-run §5.2 and the per-stream `read`.

### 5.7 Write mock-server tests (MANDATORY before deploy)

L1 of the connector test ladder. Mock tests are credential-free pytest suites that load `connector.yaml` in-process through the pinned `airbyte-cdk`, intercept HTTP with `HttpMocker`, and run a full protocol `read` — they are the only deterministic, CI-runnable check of pagination, cursors, error handling, and transformations.

Create `CONNECTOR_DIR/tests/`:

```
tests/
  conftest.py          # sys.path for local modules + `from connector_tests.plugin import *`
  config.py            # ConfigBuilder extending the shared base (always carries insight_tenant_id / insight_source_id)
  test_<stream>.py     # one module per stream
  fixtures/*.json      # response bodies: shapes from real API, values synthetic (MANDATORY — same approach for big and small responses)
```

Shared harness: `src/ingestion/tests/connectors/` (`get_source`, `read_stream`, `HttpMocker` re-exports, schema-conformance asserter, the `http_mocker` pytest fixture). Reference suite to copy from: `src/ingestion/connectors/task-tracking/jira/tests/`.

**Fixture rules**: every response body lives in `fixtures/*.json` — no inline bodies, regardless of size; tests load them with `load_fixture(__file__, "name.json", **overrides)` and override only the fields the case exercises. Take the response *shape* from the real payloads captured in the §5.6 read logs; replace every value (ids, emails, hostnames, tokens) with synthetic ones. NEVER commit real customer data.

For every stream, cover each row of the coverage matrix whose precondition the manifest satisfies:

| Case | Required when |
|---|---|
| `full_refresh_single_page`, `schema_conformance`, `tenant_source_stamping`, `empty_page`, `error_retry` (429) | always |
| `pagination_multi_page` | stream declares a paginator |
| `incremental_state` (state emitted + resume read filters from cursor) | stream declares `incremental_sync` |
| `substream_partition` (one child request per parent partition) | stream has a parent stream |
| `record_filter` / `transformations` | manifest declares them |
| `error_ignore` (ignored status → 0 records, no ERROR log) | manifest ignores status codes |

A matrix row skipped despite a satisfied precondition MUST carry an explicit skip reason in the test module.

Skeleton (`http_mocker` is a pytest fixture from the harness; on a passing test, every registered matcher must have been hit):

```python
import json
from freezegun import freeze_time
from config import MyConfigBuilder

from connector_tests import (
    ANY_QUERY_PARAMS, HttpMocker, HttpRequest, HttpResponse,
    assert_records_conform, load_fixture, read_stream,
)

@freeze_time("2026-01-01T00:00:00Z")          # mandatory when the stream has a cursor or datetime params
def test_users_full_refresh(http_mocker: HttpMocker):
    config = MyConfigBuilder().build()
    user = load_fixture(__file__, "user.json", id="2", email="b@example.com")  # record from fixtures/, case fields overridden
    http_mocker.get(
        HttpRequest("https://api.example.com/v1/users", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"users": [user]}), status_code=200),
    )
    output = read_stream("<category>/<name>", "users", config)
    assert len(output.records) == 1
    rec = output.records[0].record.data
    assert rec["tenant_id"] == config["insight_tenant_id"]
    assert rec["unique_key"].startswith(f'{config["insight_tenant_id"]}-{config["insight_source_id"]}-')
    assert_records_conform(output.records, "<category>/<name>", "users")
```

Gotchas:
- Use exact `query_params` matchers when the request content IS the assertion (pagination offsets, resume-read cursor filters); `ANY_QUERY_PARAMS` otherwise. Matching is exact-equality, not subset.
- CDK interpolation literal-evals rendered Jinja values: `{{ record['id'] }}` over a numeric-string id emits an **int** (schemas generated from real data reflect this — e.g. `jira_projects.project_id: number`).

Run (deterministic — no credentials, no Docker, no network; an unmatched HTTP request fails the test). Install the harness from the committed lock, then run pytest:

```bash
cd src/ingestion/tests/connectors
uv sync --locked --extra dev
uv run --locked python -m pytest ../../connectors/<category>/<name>/tests/    # one suite
uv run --locked python -m pytest                                              # harness meta + all nocode suites
uv run --locked python -m pytest --cov=connector_tests --cov-report term      # with the CI coverage measure
```

Coverage counts toward the `connector-mock-tests` component (`scripts/ci/components.py`) via the shared 80% gate; when adding a suite for a connector not yet listed there, append the connector's package dir to that component's `paths`.

Acceptance:
- [ ] Every stream from `descriptor.yaml` has a `test_<stream>.py` covering all applicable matrix rows (or explicit skip reasons)
- [ ] Suite is green from a fresh checkout without credentials

### 5.8 Only then deploy to Airbyte

```bash
/connector deploy <name>
```

## Phase 6: Summary

```
Connector package created and tested: src/ingestion/connectors/<category>/<name>/

Completed:
  ✓ Package structure validated
  ✓ K8s Secret created and applied
  ✓ Credentials checked against API
  ✓ Streams discovered, schema generated from real data
  ✓ Data read locally — all mandatory fields present
  ✓ Mock-server tests written in tests/ and green (coverage matrix satisfied)

Repo-wide wiring (EVERY connector — per Phase 3.8):
  ✓ `descriptor.yaml` `version:` is strict semver MAJOR.MINOR.PATCH
       (three components — "1.0" is FATAL and only fails AFTER merge)
  ✓ Entry added to scripts/bootstrap-db/connectors-config.yaml via
       `./generate-connectors-config.sh '<category>/<name>'` (fragment only)
  ✓ If contributing a `silver:class_<X>` model: column types identical to the
       sibling sources (Code 386 NO_COMMON_TYPE otherwise) AND the
       `-- depends_on:` edge added to class_<X>.sql
  ✓ At least one data check for the facts this source states about its own
       data, tagged `['connector_quality', '<connector-name>']` — NOT
       `data_quality`, which is install-wide and may not read bronze, and not
       untagged, which runs nowhere. Selector verified in both directions with
       `dbt ls` (resolves for this connector, resolves to nothing for another)
  ✓ `python3 scripts/ci/connector_wiring.py` exits 0
  ✓ `uv run --python 3.12 --with pydantic --with pyyaml python scripts/ci/connector_catalog.py --check` exits 0

If your connector ships a Dockerfile (CDK or enrich sidecar), also verify
the descriptor wiring (per Phase 3.7):
  ✓ `images:` map-style block added to descriptor.yaml (key per Dockerfile,
       4 fields each: name/dockerfile/context/image)
  ✓ NO top-level `cdk_image:` or `enrich_image:` fields in descriptor.yaml
  ✓ No edit to .github/workflows/build-images.yml — its `discover-images`,
       `build-image` and `bump-descriptors` jobs pick the connector up from `images:`

Next: /connector deploy <name>
```
