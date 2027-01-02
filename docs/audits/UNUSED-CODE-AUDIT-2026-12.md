# Unused, Forgotten and Unfinished Code: Audit of December 2026

This document lists the code, configuration, data models and documents in this repository that have no reader. It also lists the features that started but did not finish. Each item has a location, the evidence and a suggested action. The audit changed no code.

## Table of Contents

- [Scope and method](#scope-and-method)
- [Confidence levels](#confidence-levels)
- [1. Urgent items](#1-urgent-items)
- [2. Infrastructure that does no work](#2-infrastructure-that-does-no-work)
- [3. Helm chart values and schema](#3-helm-chart-values-and-schema)
- [4. Backend services](#4-backend-services)
  - [4.1 Unused Cargo dependencies](#41-unused-cargo-dependencies)
  - [4.2 Routes that only tests call](#42-routes-that-only-tests-call)
  - [4.3 Unfinished backend features](#43-unfinished-backend-features)
  - [4.4 Dead columns and functions](#44-dead-columns-and-functions)
- [5. Frontend](#5-frontend)
- [6. Ingestion connectors](#6-ingestion-connectors)
- [7. Warehouse models and the deploy hook](#7-warehouse-models-and-the-deploy-hook)
  - [7.1 Heals that the floor allows to retire](#71-heals-that-the-floor-allows-to-retire)
  - [7.2 Models with no reader](#72-models-with-no-reader)
  - [7.3 Macros, variables and tests](#73-macros-variables-and-tests)
- [8. CI, tests and tooling](#8-ci-tests-and-tooling)
- [9. Documentation and agent configuration](#9-documentation-and-agent-configuration)
- [10. Areas that the audit found clean](#10-areas-that-the-audit-found-clean)
- [11. Suggested order of work](#11-suggested-order-of-work)

## Scope and method

- **Baseline.** The audit reads commit `4647bb9f0` of `main` (umbrella chart 0.7.249). Line numbers are not given where they change often. Symbol names and file paths are given instead.
- **Areas.** The audit covers seven areas: the Rust backend, the frontend, the connectors, the dbt models and the ClickHouse deploy hook, the Helm chart and compose, CI and documentation, and the contracts between components.
- **Readers.** A reader is any committed code, chart template, workflow, script or test in this repository that uses the item.
- **Tools.** The audit used grep, an import graph for the TypeScript sources, `dbt parse` with a ref graph that includes tag-based discovery, and `helm template` renders.
- **Limit.** `insight-v3-core` and the MCP explorer show every ClickHouse table to metric authors. "No reader" for a warehouse relation therefore means "no committed reader". A metric that a user writes can still read it.

## Confidence levels

| Level | Meaning |
|---|---|
| CONFIRMED | A grep or a render shows that the item has no reader. |
| LIKELY | The audit found no reader, but a dynamic path can exist. |
| UNFINISHED | A feature started and stopped. Some parts exist and others do not. |
| DECISION | The owner must decide whether to keep, finish or remove the item. |

## 1. Urgent items

These items can break a deploy, hide code from git, or let a change ship without a build.

| Item | Location | Evidence | Level | Action |
|---|---|---|---|---|
| From 0.7.242, the chart fails the render when the values contain `authenticator.oidc.tenantClaim`. An upgrade from an older chart with this key stops at the render. | `charts/insight/templates/_helpers.tpl:389` | The `fail` call names the key. | CONFIRMED | Remove the key from the values before an upgrade past 0.7.242. State this in the upgrade notes. |
| The pattern `access` in `.gitignore` ignores every path with that name. A new file in `insight-v3-core/src/domain/access/` does not go into a commit. | `.gitignore` | `git check-ignore` matches a new file in that folder. | CONFIRMED | Anchor the pattern to the folder that holds the secrets. Do the same for `local`. |
| The path filters for image builds omit shared libraries. A change in only a library does not rebuild the services that link it. | `.github/workflows/build-images.yml` | The filters for analytics, identity-resolution, insight-v3-core, git-cli-proxy and authenticator omit `insight-http-client`, `insight-http-metrics`, `insight-log-context`, `insight-openapi` and `insight-migration`. | CONFIRMED | Add each linked library to the filter of each image. |
| Three libraries are not CI components. Their fmt, clippy and unit tests do not run in CI. | `scripts/ci/components.py` | No entry for `insight-http-client`, `insight-http-metrics`, `insight-log-context`. | CONFIRMED | Add the three components. |
| `cleanup.sh` deletes `workflows/onetime`, which `run-sync.sh` needs. | `src/ingestion/cleanup.sh` | It skips only `templates` and `schedules`. | CONFIRMED | Delete the script. |
| `run-sync.sh` calls `resolve_source_id`, which no file defines. The two-argument form in the README fails. | `src/ingestion/run-sync.sh` | No definition in the repository. | CONFIRMED | Define the function or remove the form from the README. |
| `down.sh` scales the old `argo`, `data` and `airbyte` namespaces. | `src/ingestion/down.sh` | These namespaces no longer exist. | CONFIRMED | Delete the script. |
| `testdisk.log` at the root is a log of a disk-recovery tool. A commit added it by mistake. | `testdisk.log` | No file refers to it. | CONFIRMED | Delete the file. |
| `REFERENCE-ORGS.md` says that its figures come from measured installations. AGENTS.md forbids production-derived information. | `docs/testing/REFERENCE-ORGS.md` | The introduction states the source. | CONFIRMED | Restate the figures as synthetic test standards. |

## 2. Infrastructure that does no work

- **Redpanda has a producer but no consumer.**
  - The chart requires `redpanda.brokers` (`charts/insight/templates/_helpers.tpl`).
  - No service reads `REDPANDA_BROKERS`.
  - The authenticator is the only producer. It writes the `insight.audit.events` topic (`src/backend/services/authenticator/src/audit.rs`). Its design document says that the Audit Service is not built.
  - Because of this one producer, compose always starts Redpanda, the CI harness uses a placeholder broker, and the backend image builds librdkafka, cmake and libcurl.
  - Level: UNFINISHED / DECISION. Action: make the broker optional until a consumer exists.
- **Audit events reach the authenticator only in one secret mode.** The chart writes the audit brokers into the authenticator Secret only when `credentials.autoGenerate=true` (`charts/insight/templates/secrets.yaml`). With `autoGenerate=false`, the authenticator sends no audit events. Level: CONFIRMED.
- **Eleven keys in the platform ConfigMap have no reader.** The keys are `REDIS_HOST`, `REDIS_PORT`, `REDPANDA_BROKERS`, `AIRBYTE_API_URL`, `AIRBYTE_JWT_SECRET_NAME`, `AIRBYTE_JWT_SECRET_KEY`, the five `INSIGHT_*_HOST` keys and `INSIGHT_LOG_FORMAT` (`charts/insight/templates/platform-config.yaml`). The `OTEL_*` keys in the same file are LIKELY dead. The reconcile tool reads `AIRBYTE_URL`, but its README gives the wrong name. Level: CONFIRMED. Action: delete the keys.
- **`airbyte.jwtSecret` feeds only dead keys.** The schema requires it. Level: CONFIRMED. Action: remove the requirement and the value.
- **`redis.passwordSecret.name` and `.key` are required but not used.** The password always comes from `insight-db-creds`. Level: CONFIRMED.
- **The `presentation` ClickHouse database stays empty.** `create-databases.sh` creates it, and no model writes to it. Level: UNFINISHED.
- **The compose file `docker-compose.enrich.yml` has no caller.** Its consumer, the Jira enrich step, is retired. Level: CONFIRMED. Action: delete the file.
- **`CSP_REMOTE` has no reader.** `docker-compose.yml` and `.env.compose.example` still set it. Level: CONFIRMED.

## 3. Helm chart values and schema

- **Three conditions cannot be false.** `keycloak.deploy`, `keycloakConfig.enabled` and `identityResolution.deploy` are `condition:` keys in `Chart.yaml`, but validators in `_helpers.tpl` fail when they are false. The defaults of `keycloak.deploy` and `keycloakConfig.enabled` are `false`, so the chart defaults do not render. Level: CONFIRMED. Action: remove the knobs and the stale comments that call them optional.
- **`values.schema.json` is stale.**
  - It describes keys that no longer exist: `apiGateway`, `identity`, `global.imageRegistry`, `global.imagePullPolicy`, `infraDep.deploy`.
  - It does not describe `gateway`, `authenticator`, `keycloak`, `gitCliProxy` or `identityResolution`.
  - It has no root `additionalProperties: false`, so a dead override passes without an error.
  - Level: CONFIRMED. Action: add `false` tombstones for the retired keys, as the schema already does for some keys.
- **`global.security.allowInsecureImages` has no reader,** and the Bitnami comments near it are stale. Level: CONFIRMED.
- **`global.insightV3Core.deploy` defaults to `false`, but the SPA always calls `/api/v3`.** With the chart defaults, dashboards, alerts and chat return 404. The authenticator also advertises `/mcp/v3` metadata when v3 is off. Level: LIKELY. Action: default it to `true` or give the SPA a capability flag.
- **Chart values that have no effect when `credentials.autoGenerate=false`.**
  - In that mode the chart skips the whole block of config Secrets in `secrets.yaml`. The sample script `deploy/gitops/scripts/compose-app-secrets.sh` writes them instead.
  - The script does not write these keys, so they do not reach the services: `analytics.aiAssist.*`, the visibility policy, `redpanda.brokers` for audit, and `authenticator.experimentsEnabled`.
  - Level: CONFIRMED / DECISION. Action: move the Secret composition into the chart.
- **Overriding `gateway.routes` freezes the route list.** A values file that sets the list replaces the chart list, so it does not get new routes from a chart upgrade, such as `/api/connectors`, `/api/v3`, `/api/core` and `/mcp/v3`. Level: CONFIRMED. Action: give the chart a way to add routes without a full copy.
- **The `ingestion.tenantCutover.*` values are retired.** A `--set` of `ingestion.tenantCutover.helmTimeoutSeconds` in the sample Makefile does nothing. Level: CONFIRMED.
- **Unfinished features that are off by default:**
  - `analytics.aiAssist.enabled`;
  - `authenticator.networkPolicy` and `tokenPort`. The umbrella values do not expose them. When enabled, the policy also blocks the JWKS port.
  - Level: UNFINISHED.
- **`deploy/gitops` is a sample that CI uses in part.**
  - CI uses its `functional-ci` and `test-stand` environments and its scripts (functional-k3s, deploy-test-stand, release-helm, the keycloak workflows). The `local` environment is a sample for developers.
  - No environment or workflow in this repository installs its observability values: grafana, loki, tempo, alloy, alloy-metrics, victoriametrics, kube-state-metrics and redpanda-console.
  - Level: DECISION. Action: mark the parts that CI does not use as sample-only, or remove them.
- **Stale toggle in a README.** `deploy/gitops/system/README.md` describes a `mariadb.deploy` toggle that no longer exists. Level: CONFIRMED.

## 4. Backend services

### 4.1 Unused Cargo dependencies

| Crate | Dependency | Level |
|---|---|---|
| workspace (`src/backend/Cargo.toml`) | `toolkit-auth`, `authn-resolver-sdk`, `types-registry-sdk`, `figment`: no crate uses them | CONFIRMED |
| analytics | `futures-util`; the workspace comment that gives its reason is stale | CONFIRMED |
| insight-v3-core | `chrono-tz` | CONFIRMED |
| authenticator | `futures`, and the `tower` dev-dependency | CONFIRMED |
| authenticator, git-cli-proxy | `tracing-subscriber` | LIKELY |
| authenticator-sdk | `serde_json` | CONFIRMED |
| insight-http-client | `tokio` dev-dependency | CONFIRMED |
| insight-clickhouse | `serde_json` | LIKELY |

Action: remove each dependency, then run `cargo build` and `cargo clippy` for the workspace.

### 4.2 Routes that only tests call

The routes below have no caller in the frontend, in another service, or in an MCP tool. Only the stand tests call them.

Keep these routes. The product roadmap is the source of truth for each route. Do not remove a route before the roadmap states its future. This table is an input for the roadmap only.

| Service | Routes | Note |
|---|---|---|
| analytics | `/v1/metrics` CRUD, import and export (7 operations) | The frontend metric screens use insight-v3-core. |
| identity-resolution | `POST /v1/profiles`, `/v1/roles`, `/v1/visibility`, `/v1/subchart`, `persons-seed`, `persons-sync`, `GET /v1/visible-persons` | The frontend client `listVisiblePersons` and two MSW handlers have no caller. |
| insight-v3-core | `GET /v1/tables`, `GET /v1/tables/{db}/{table}` | A document says that the editor uses them. It does not. MCP tools read the catalogue in-process. |
| insight-v3-core | `POST /v1/metrics/{id}/drilldown` | No caller. |
| insight-v3-core | `GET /v1/dashboards/{id}/dependents` | Nothing can depend on a dashboard, so the answer is always empty. |
| authenticator | `/auth/csrf`, `/auth/sessions` (list and revoke), `/auth/sessions/{id}` | The PRD describes "log out everywhere" in the SPA. No UI exists. |
| authenticator | `DELETE /auth/admin/users/{id}/sessions` | It needs the `session_admin` role, which only a compose service token has. The gateway `/auth/` proxy does no JWT exchange, so the route cannot work through the gateway. |

`deploy/RAW_DATA_INGEST.md` documents `PUT /api/core/v1/tables/{table}`. No service serves it. The real route is `PUT /v1/datasets/{name}`. Level: CONFIRMED. Action: correct the document.

### 4.3 Unfinished backend features

- **Per-measure schema status.** The analytics baseline migration creates `metric_source_measures.schema_status`, `schema_checked_at` and `schema_error_code`. No code writes them, so the status stays `unchecked`. The availability check in the analytics repository that blocks on this status never fires. Level: UNFINISHED.
- **Pagination of identity lists.** Five list endpoints (`roles`, `person_roles`, `visibility`, `seed`, `sync`) always return `next_cursor: None`. `person_roles` and `visibility` also cap `limit` at 500, so rows after the cap are not reachable. Level: UNFINISHED.
- **Prices for AI seat cost.** Gold ai-cost models read `config.ai_seat_tier_map` and `config.ai_credit_pricing`. Only datapath fixtures write them. Without a loader, the seat-cost metrics have no price. Level: DECISION.
- **Chat in insight-v3-core.** The service reads `anthropic_token`, but only compose sets it. No Helm value sets it. Level: UNFINISHED.
- **Two admin models.** The JWT `roles` claim value `admin` gates both MCP servers. The identity role UUID gates analytics, connectors and insight-v3-core. The `user` and `service` roles are not checked anywhere, and a custom identity role grants nothing. Level: DECISION.
- **Bind address check.** The authenticator `bind_addr` is used only to check that `token_bind_addr` is different. The real REST port comes from the API gateway gear, so the check does not catch a clash with the real port. Level: CONFIRMED.
- **Alerts `credential_key`.** The alerts DESIGN document specifies it. No code reads it. Level: UNFINISHED.

### 4.4 Dead columns and functions

| Item | Location | Level |
|---|---|---|
| `dashboards.folder_id` and its foreign key; migration 011 moved the data to `folder_entries` | `insight-v3-core` migration `003_folders.sql` | CONFIRMED |
| `persons.value_hash`; the service computes a SHA-256 for each row and never reads it | `identity-resolution` baseline migration | LIKELY |
| `alert_rules.created_by`, `org_chart.author_person_id`, `org_chart.reason` | insight-v3-core, identity-resolution | LIKELY |
| `ServiceTokenClient::with_assertion_ttl_seconds` | `libs/authenticator-sdk/src/service_client.rs` | CONFIRMED |
| `CloneUrlPolicy::with_file_origins`; public, permits `file://` origins, used only by tests | `git-cli-proxy/src/engine/url.rs` | CONFIRMED; move it under `#[cfg(test)]` |
| `list_persons_unnarrowed`; used only by tests | `identity-resolution` person listing | CONFIRMED |
| `name_the_first_migration`; an upgrade path from before #3488 with no retirement date | `insight-v3-core` migration module | DECISION |
| The test-only `MetricTransform::apply` copies production SQL in Rust, so tests through it do not test the production path | `insight-v3-core` | DECISION |

## 5. Frontend

- **Dead exports (CONFIRMED):**
  - `listVisiblePersons` in `src/api/identity-client.ts`;
  - `HEATMAP_COLLECTION` in `src/lib/insight/groups.ts`;
  - `groupHeadlineKey` in `src/lib/insight/group-data.ts`;
  - `worstEntry` in `src/lib/metrics/peer-story.ts`.
- **Production exports that only tests use (CONFIRMED):**
  - `useMetricDefinitions`;
  - `useUpdateAiContext` and its client `updateAiContext`; the UI cannot edit an AI context;
  - `KpiTilePlaceholder`, which shows a fixed "Coming soon" text;
  - `usePeriod` in `src/hooks/use-period.ts`;
  - `withinTeamPeer`, `unreachableParts`, `tenantSectionMetricKeys`, `groupCoverage`.
- **Placeholder screens that show as live navigation entries (UNFINISHED / DECISION):**
  - 8 of 11 items in the AI and Cost zone open only a "coming soon" card (`src/lib/portal/aicost-configs.ts`). They are not marked `unbuilt`.
  - The `sales` and `support` directions show placeholder notes in every lens.
  - The developer lenses Activity, Continuity and Elements show placeholder notes (`src/lib/portal/lens-configs.ts`). For Activity, the metric `git.default_branch_active_days` already exists.
  - The README says that an entry not in `nav.planned` is live. An install with an empty `nav` value therefore shows all of these dead ends.
- **Navigation ids that match nothing.** The `frontend.nav` parser checks only the syntax of an id. A values file can name an id that does not exist, and the parser ignores it without a warning. Level: CONFIRMED. Action: make the parser reject an unknown id.
- **Unreachable branch.** `src/components/portal/people-view.tsx` handles `median-by-role`, but no item or URL resolves to it. It also renders a fixed English string. Level: CONFIRMED.
- **Speculative field.** `OrgScope.attrFilter` ("Phase 2", no UI). Nothing sets it. Level: LIKELY.
- **Unused i18n keys.** 44 keys have no reader. 18 of them are `common.metrics.*` names, and AGENTS.md says that metric semantics are server-owned. Level: CONFIRMED / LIKELY.
- **Dependencies and tooling:**
  - `@vitest/ui`: no script uses it (LIKELY).
  - `i18next-browser-languagedetector`: it has one language to choose from (DECISION).
  - `public/mockServiceWorker.js` is version 2.14.6, and `msw` is 2.15.0 (LIKELY). Regenerate the worker.
  - `eslint.config.js` ignores `.old` and `.v2-extras`, which do not exist (CONFIRMED).
  - `pnpm-workspace.yaml` ends with a comment about transitive pins that are in `package.json` (CONFIRMED).
  - No tsconfig includes `vitest.config.ts`, `vite.ui-kit-layer.test.ts` or `.storybook/*`, so `tsc -b` does not check them (LIKELY).
  - `src/lib/query-console/` holds a generic error helper. The query console no longer exists, so the folder name is wrong (LIKELY).
- **Environment overrides that nobody sets.** `VITE_API_BASE`, `VITE_API_BASE_V3`, `VITE_CONNECTORS_BASE` and `VITE_IDENTITY_BASE` are read, but no Dockerfile, compose file, chart or workflow sets them. `VITE_CONNECTOR_SCHEDULE_SCENARIOS` is read only by mocks and has no documentation. Level: DECISION.
- **Mocks:**
  - 13 `vi.mock` targets point at modules that the subject does not reach. One target, `@/queries/team-view`, does not exist.
  - The MSW handler for `POST /api/identity/v1/profiles` serves a route that the SPA never calls.
  - The MSW layer has no handlers for alerts, datasets, catalogues, reports or the drilldown export, so the README claim that "all screens render synthetic data" is false.
- **The "thin routes" rule is broken.** `src/routes/_shell.dashboards.$name.tsx` has about 470 lines of logic, and `vitest.config.ts` excludes `src/routes/**` from coverage. Level: DECISION.
- **Stale documents:**
  - `src/frontend/README.md`: the Docker recipe for mock mode cannot work, and it names files that do not exist;
  - `src/frontend/docs/testing/storybook-component-tests.md`;
  - `src/frontend/docs/release-notes.md`, which stops at 0.4.69.
- **Leftovers of removed connectors.** `src/lib/series-colors.ts` keeps colors for connectors that no longer exist. Level: LIKELY.

## 6. Ingestion connectors

- **Pipelines that end with no consumer (DECISION):**
  - **Allure.** All staging models have no consumer, and the connector README confirms it. A heal in the deploy hook still maintains them.
  - **Compass.** `compass__components` has no consumer, and 5 of its 6 streams are not read. The specification defers silver.
  - **HubSpot (CRM) and Zendesk (support).** They reach silver, but no gold model reads any `class_crm_*` or `class_support_*` model.
  - **GitHub Projects.** `github__project_items_snapshot` and `github__project_fields_history` have no consumer, and the `projects_v2` stream is not read. Only a DESIGN document mentions them. Level: UNFINISHED.
- **Cursor has no identity output.** The chain of Cursor member models ends without `cursor__identity_inputs`, unlike every other directory-style connector. Level: UNFINISHED.
- **Descriptor fields that nothing reads:**
  - `dbt_select` is used for 1 of 24 connectors. `ingestion-pipeline.yaml` builds `tag:<data_source>+` and ignores the parameter.
  - `workflow: sync` is in every descriptor, but the templates use `ingestion-pipeline` directly.
  - `secret.optional_fields` has no reader.
  - Level: CONFIRMED. Action: remove the fields or make the pipeline read them.
- **Reconcile tool:**
  - `python/diff_connection_tags.py`, `python/diff_source_config.py` and `python/parse_secret_yaml_example.py` have no caller (CONFIRMED).
  - `lib/secrets.sh` is sourced by `main.sh` and `run-sync.sh`, but none of its functions is called (CONFIRMED).
  - `env_in_cluster_p` in `lib/env.sh` has no caller (CONFIRMED).
  - `tools/audit-cdk-image.sh`, `tools/audit-dry-run-coverage.sh` and `tools/test-state-envelope.md` have no reference (LIKELY).
- **Files with no reference:**
  - `src/ingestion/config/`, which holds Airbyte values and ClickHouse XML from the earlier Kind setup (CONFIRMED);
  - `secrets/clickhouse.yaml.example` and its README steps; `apply.sh` applies only `secrets/connectors/` (CONFIRMED);
  - `scripts/wait-for-services.sh`, which refers to the removed `up.sh` (CONFIRMED).
- **Leftovers of the Jira enrich step.** The enrich crate is removed, but these remain:
  - the CI cache paths in `.github/workflows/ci.yml`;
  - "enrich" comments in `charts/insight/values.yaml`, `run-sync.sh` and `ingestion-pipeline.yaml`;
  - a Jira-only branch in `ingestion-pipeline.yaml` that now differs from the generic branch only by its selector;
  - the unused `insight_source_id` parameter.

  Level: CONFIRMED / LIKELY.
- **Bronze streams that sync but that no model reads (LIKELY / DECISION):**
  - claude-enterprise: 4 of 5 streams;
  - chatgpt-team: `account_settings`, `subscription_balance`, `subscription_usage`;
  - claude-team: `invites`;
  - cursor: `audit_logs`;
  - Jira: `boards`, `board_configuration`, `priorities`, `resolutions`; only a dbt test reads them;
  - YouTrack: `issue_keys`, `issue_links`, `issue_sprints`, `project_fields`;
  - gitlab: `jobs`;
  - bitbucket-cloud: `repository_visibility`;
  - github: `projects_v2`;
  - bamboohr: `meta_fields`;
  - slack: `usergroup_members`.
- **Superseded or diagnostic staging models:**
  - `youtrack__projects.sql`: `youtrack__task_projects` replaces it, and its header comment is stale (CONFIRMED).
  - `jira__project_visibility_history`: no consumer (LIKELY).
  - `chatgpt_team__codex_reconciliation`, `jira__task_field_unclassified`, `youtrack__field_type_history`: only a note or a dbt test reads them (DECISION: keep and label as diagnostics, or remove).
- **No L1 test suite** for 7 nocode connectors: claude-enterprise, cursor, m365, zulip-proxy, ms-entra, confluence, outline. Level: CONFIRMED.
- **Dead code in the stand seed generator:** `_task_data_source`, the `zendesk-placeholder` branch with a stale comment, `_fh_row`, `MariaDb.with_database` and `write_profile`. Level: CONFIRMED.
- **Two drifting copies of Secret templates.** m365, zoom and zulip-proxy each have a `credentials.yaml.example` with keys that differ from `secrets/connectors/<name>.yaml.example`. YouTrack and mock have no example in `secrets/connectors`. Level: LIKELY.
- **Open TODO.** Zendesk `connector.yaml` has `TODO(INSIGHT-459)`: `group_name` is always NULL. Level: UNFINISHED.
- **Production-derived wording.** The changelog in the Slack descriptor states a fact about the data of a named deployment. AGENTS.md forbids this. Level: CONFIRMED. Action: rewrite it in generic terms.

## 7. Warehouse models and the deploy hook

### 7.1 Heals that the floor allows to retire

`src/ingestion/scripts/lib/warehouse-floor.sh` sets `CH_FLOOR_RELEASES="umbrella 0.7.232"`. The heals below exist with the same body in the deploy hook of release 0.7.232, and their INVARIANT names a change that shipped at or before the floor. Level: LIKELY.

- `heal_allure_test_results_staging`
- the `DROP TABLE IF EXISTS staging.jira__task_field_history` block (#3498)
- `heal_task_field_history_event_order`, `heal_task_field_history_class_event_order`
- `heal_crm_class_columns`, `heal_crm_activities_timestamp`
- `heal_collab_meeting_table`, `heal_collab_chat_account_table`, `heal_collab_document_visited_page_count`
- `heal_git_pr_close_time_reported` and `backfill_git_pr_reported_close`
- `heal_task_parent_id`, `heal_task_link_ids`
- `heal_focus_metrics`
- `heal_worklog_snapshot_is_deleted`
- `heal_ai_dev_usage_counters`, `heal_ai_overage_placeholder_shape`
- `heal_zoom_participant_device_columns`, `heal_slack_users_snapshot_columns`
- `heal_jira_catalogue_first_seen`

Before you delete a heal, do these steps:

1. Make sure that no current creator can make the old shape again.
2. Make sure that `heal-jira-catalogue-first-seen.sh` has the same effect as the copy at the floor. Its text changed after the floor.
3. Record each outcome as a fact in `warehouse-floor.sh`.
4. Add a row to `docs/operations/CLICKHOUSE-UPGRADE-FLOOR.md`.

Keep these heals: `heal_jira_substream_issue_id` (its condition is about the data), `drop_superseded_gold_backup` and `drop_orphaned_inner_tables` (they can fire at the floor), `heal_collab_meeting_external_keys` and `heal_tenant_not_nullable` (newer than the floor).

Some INVARIANT lines are wrong:

- The line for #4178 still says "main before the release that ships it". That change shipped in 0.7.188.
- The heals for #4426, #4320, #4328 and #267 use the same unfilled text.
- Four heal blocks cite releases 0.3.x or 0.5.x, but these heals exist only since 0.7.180 (#4127).

### 7.2 Models with no reader

- **The legacy git chain (CONFIRMED).** `silver/git/fct_git_commit.sql`, `fct_git_pr.sql`, `fct_git_file_change.sql`, `fct_git_review.sql`, `mtr_git_person_totals.sql` and `mtr_git_person_weekly.sql` have no reader in gold, the backend, the frontend or tests. Every git sync still builds them. `src/ingestion/tests/cluster-rig/check.py` still lists one of them. Action: delete them and add them to the retired-relation drop.
- **`class_focus_metrics` is superseded (CONFIRMED).** The focus metric now comes from `collab_metric_evidence`. The class still gets a `mutations_sync=2` UPDATE from `heal_focus_metrics`, a seed and a datapath full refresh.
- **`gold/account_attribute_values.sql` has no consumer (UNFINISHED).** It also keeps `class_person_attribute_claims` and three `*__person_attribute_claims` staging models alive.
- **Silver domains with no gold or backend reader (DECISION):**
  - CRM: 13 `class_crm_*` models and 13 HubSpot staging models;
  - support: 14 `class_support_*` models;
  - `class_hr_events`;
  - task tracking: `class_task_comments`, `class_task_field_text`, `class_task_field_current_text`, `class_task_field_metadata`, `class_task_links`, `class_task_projects`, `class_task_references`, `class_task_sprints`, and about 20 staging models that feed them;
  - git: `class_git_item_events`, `class_git_pull_requests_comments`, `class_git_repositories`.

  Together with the models upstream of them, about 115 of 579 models have no committed reader. The owner must decide if these models are a base for planned metrics or dead weight. The deploy hook spends work on some of them, for example the CRM, Allure, focus and task heals.
- **Silver columns that no reader uses (LIKELY):**
  - `class_collab_chat_activity`: the direct, group and urgent message counters;
  - `class_wiki_engagement`: four comment counters;
  - `class_wiki_pages`: eight metadata columns;
  - `class_ai_dev_usage`: eight counters; `heal_ai_dev_usage_counters` still retypes some of them;
  - `class_ai_assistant_usage`: nine counters;
  - `class_ai_overage`: `overage_cents`, `is_over_limit`;
  - `class_hr_working_hours`: `working_hours_per_week`.
- **Bronze sources declared but not transformed (LIKELY / DECISION).** 29 sources, for example 10 `bronze_hubspot.*_archived`, 5 `bronze_claude_enterprise.*` and 4 `bronze_compass.*`.
- **Metrics in specifications that do not exist.** `ai.token_cost` (the design gives 5 keys and 4 exist), `ai.seat_underuse` and `collab.links_shared`. 14 catalog metrics, such as `ai.seat_cost` and `ai.extra_usage_*`, are available only through the API. Level: UNFINISHED / DECISION.

### 7.3 Macros, variables and tests

- **Macros with no caller (CONFIRMED):**
  - `event_measure` in `metric_observation_measures.sql`;
  - `materialised_models_for_tag` (the whole file);
  - `collapsed_value`, `resolved_person_id_by_account_join`, `resolved_person_id_join`, `canonical_entity_id` and `resolved_only` in `resolve_person_id.sql`. They appear only in a documentation example.
- **The dbt variable `task_issue_type_field_names` has no reader (CONFIRMED).**
- **Singular tests that run on no installation:**
  - the 7 tests in `UNSELECTED_ALLOWLIST` (`tests/datapath/meta/test_singular_tests_run_somewhere.py`);
  - `dbt/tests/gold/assert_git_file_category_vendored.sql`, which has no tag and no model dependency. The guard exempts `gold/`, and no CI job runs a plain `dbt test`.
- **`dbt/audit_rmt_read_dedup.py` is obsolete (LIKELY).** It assumes that the default engine is ReplacingMergeTree, but `dbt_project.yml` now uses `MergeTree()`. It reports false gaps and exits 1. CI does not run it.
- **Other dbt items:**
  - `dbt/tests/jira/transform/requirements.txt` does not declare `pyyaml`, which its conftest imports;
  - 51 generic tests use the deprecated syntax without `arguments:`.

## 8. CI, tests and tooling

- **Image cleanup targets the wrong account.** `.github/workflows/ghcr-cleanup.yml` and `.github/workflows/scripts/ghcr-orphan-sweep.py` clean `constructorfabric`, but the images publish to `ghcr.io/hello1101n`. The cleanup list also omits `insight-v3-core` and `insight-ui-tests`. Level: CONFIRMED.
- **The nightly image scan list is stale.** `.github/workflows/trivy-images.yml` omits `insight-v3-core`, `insight-git-cli-proxy`, `insight-ui-tests`, `source-bamboohr-insight` and `source-claude-team-invoices-insight`. Level: CONFIRMED.
- **CI refers to removed code:**
  - `ci.yml` caches the removed `connectors/task-tracking/jira/enrich` path;
  - `scripts/ci/changed.py` lists `src/backend/plugins/`, which does not exist;
  - `release-helm.yml` handles `docs/deploy/.insight-version`, which does not exist on main.

  Level: CONFIRMED.
- **Orphan script.** `scripts/dev/patch-coredns-wsl.sh` says that `dev-up.sh` calls it, but `dev-up.sh` is removed (#1431). Level: CONFIRMED.
- **Half-built cache feature.** In `.github/actions/ci-cache`, the `buildkit` input and `buildx-args.sh` have no user. `action.yml` refers to a README that the folder does not have. Level: CONFIRMED.
- **Small CI items:**
  - `e2e-stand.yml` has a dispatch input with one option ("Only 'compose' is implemented");
  - `ci.yml` has a TODO about a deprecated diff-cover option;
  - `deploy-test-stand.yml` prints the wrong path for `recreate-test-stand.sh`;
  - `.github/copilot-instructions.md` is an empty stub.

  Level: UNFINISHED.
- **Unused test dependency.** `tests/pyproject.toml` declares `openpyxl` to read xlsx exports, but nothing imports it. `test_drilldown.py` reads xlsx by hand with `zipfile` and `ElementTree`. Level: CONFIRMED.
- **Dead test code:**
  - `declares_only_200` in `tests/generate_schemas.py`;
  - the fixture `stand_endpoint` in `tests/stand/conftest.py`;
  - `subchart_emails` in `tests/stand/api/identity/views.py`.

  Level: CONFIRMED.
- **Open test items:**
  - `test_ai_seat_extra_usage.py` has a strict xfail for a known wrong value, with no issue reference (UNFINISHED);
  - the docstring of `test_ai_invoice_silver.py` says `ai.seat_cost` did not land, but it did (CONFIRMED);
  - the `skip:` field of the spec files has no user (LIKELY).
- **Ignore-file leftovers:**
  - `.gitignore` ignores `charts/*/Chart.lock`, but the file is tracked;
  - `.gitignore` lists `up-orb.sh` and `cypilot/.plans`, which do not exist;
  - `.gitignore` lists `.venv-cov/` two times.

  Level: CONFIRMED.

## 9. Documentation and agent configuration

- **Broken evidence links in the rules.** `.cf-studio/config/rules/architecture.md`, `conventions.md` and `patterns.md` have 26 "Evidence:" lines that link the deleted `docs/CONNECTORS_REFERENCE.md`. The `check-dbt-conventions` skill uses these rules. Level: CONFIRMED.
- **Stale skill text:**
  - `stand-api-test/SKILL.md` says that the `api-test` skill remains as a redirect, but it is deleted;
  - `scope-feature-tests/SKILL.md` mentions "cypilot specs", which are removed;
  - `probe-merged-change` refers to `insight-stand-validate` and `verify-fix`, and `scope-feature-tests` refers to `github-task`. These skills are not in the repository. They can come from an organization plugin (DECISION).
- **`inbox/`:**
  - `inbox/stats/*` holds ADR and PRD files of 2024 for a different "Git Stats" product (Django, SQLite, Create React App). Nothing links to them. Level: CONFIRMED.
  - `inbox/architecture/*` holds about 17,000 lines of design written before the implementation. The identity-resolution DESIGN document still cites it. Level: DECISION. Action: archive it.
- **Broken links and stale references:**
  - in `docs/domain/insight-v3/specs/ADR/0005…md`, the `mcp.sh` link has one `..` too few;
  - `docs/domain/identity-resolution/README.md` and its `specs/DESIGN.md` link folders that do not exist;
  - `docs/shared/glossary/README.md` lists the removed `claude-admin` connector;
  - the identity-resolution DESIGN document cites old `.sql` migrations, which are now Rust.
- **Stale status of specifications:**
  - `feature-manual-resolution/FEATURE.md` says `status: proposed`, but bind, merge, detach and exclude are implemented and tested;
  - `docs/components/backend/README.md` lists its own open drift between specification and code;
  - `multi-dataset-metrics.md` says "Nothing here is built" (DECISION).
- **Unreferenced images.** Two `ingestion-lens-*.png` files (about 470 KB) have no reference. Level: LIKELY.

## 10. Areas that the audit found clean

- Every production API call of the SPA goes to a route that a service serves.
- The committed OpenAPI documents agree with the registered routes.
- No `todo!`, `unimplemented!` or commented-out code blocks are in the backend.
- All 111 measure keys agree between the metric registry, the gold models and the `accepted_values` in `schema.yml`.
- Every Argo WorkflowTemplate in the chart has a reference.
- CI builds every CDK connector image, and `connector_wiring.py` guards the connector catalog.
- Every composite action and every script in `.github/` and `scripts/ci/` has a caller.
- Every module in `tests/lib` is imported.
- Every `paths:` filter in the workflows points at a path that exists.
- Every compose service, profile and `.env.compose.example` variable has a reader.
- Every numbered ClickHouse migration creates or drops a relation that has a reader.
- No duplicate connectors. The pairs github and github-directory, ms-entra and active-directory, zoom and zoom-joined, and the three Claude connectors are intentional.

## 11. Suggested order of work

1. State in the upgrade notes that `authenticator.oidc.tenantClaim` must be removed from the values before an upgrade past 0.7.242.
2. Anchor the `access` and `local` patterns in `.gitignore`.
3. Add the shared libraries to the image path filters and to `scripts/ci/components.py`.
4. Delete `testdisk.log`, `src/ingestion/cleanup.sh` and `src/ingestion/down.sh`. Fix `run-sync.sh`.
5. Rewrite `docs/testing/REFERENCE-ORGS.md` and the Slack descriptor changelog with synthetic values.
6. Remove the dead ConfigMap keys, the dead values and the stale schema entries. Add `false` tombstones to `values.schema.json`.
7. Retire the heals in section 7.1 and drop the legacy git chain.
8. Make decisions on the DECISION items: Redpanda, the silver domains with no reader, the placeholder screens and `inbox/`.
9. Give the routes in section 4.2 to the roadmap owner. Change them only after the roadmap decides.
10. Remove the unused Cargo and npm dependencies, the dead exports and the dead test code.

Changes to `src/backend/`, `src/frontend/`, the dbt models or `charts/` are in the scope of the compose stand suite. Run the suite before you open each pull request.
