<!-- @cf:root-agents -->
```toml
cf-studio-path = ".cf-studio"
```

ALWAYS resolve and enforce prerequisites of skills/workflows/commands BEFORE applying user intent.
<!-- /@cf:root-agents -->

## Architecture

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first: the parts of Insight, their data stores and the main flows.

## Project Rules

NEVER put an identifier containing `_` in a Markdown heading a table of contents links to — the TOC generator drops the underscore while GitHub keeps it, so the anchor breaks (markdownlint MD051). Word the heading in prose and keep the identifier in the body.

## Run the compose stand suite before a pull request

CI runs `tests/stand` against a compose stand only nightly or on a manual dispatch. On pull requests and in the merge queue its lanes report as skipped, so a green check says nothing about that suite.

When a change touches what a deployed Insight serves — `src/backend/`, `src/frontend/`, the dbt models or the seed under `src/ingestion/`, `deploy/compose/`, `docker-compose.yml`, `dev-compose.sh`, or `tests/stand/` — run the suite locally before opening the pull request:

```bash
./dev-compose.sh test-stand up --instance=worktree
rm -f .artifacts/stand_observed_endpoints.json
./dev-compose.sh test-stand test --instance=worktree --ignore=tests/stand/ui
python3 tests/lib/insight_stand/coverage.py \
  --observed .artifacts/stand_observed_endpoints.json \
  --catalogue .artifacts/stand_operations.json \
  --spec /api/connectors=docs/components/backend/connectors/openapi.json \
  --spec /api/analytics=docs/components/backend/analytics/openapi.json
./dev-compose.sh test-stand down --instance=worktree
```

`coverage.py` is the endpoint coverage gate that release validation blocks on. It fails when an operation the OpenAPI documents has no stand test that calls it. The suite merges its calls into the ledger already on disk, so the `rm` gives the gate this run alone. `--instance=worktree` names the stand after the checkout directory and raises it beside the default `./dev-compose.sh up` stack. Keep the flag on all three `dev-compose.sh` commands: `down` removes the stand's volumes, and without the flag those are the default stack's databases. `up` builds the services from the checkout. `up --pinned` pulls the released images instead and is valid only when nothing under `src/backend/` or `src/frontend/` differs from the release the charts pin. `--ignore=tests/stand/ui` runs the API lane; drop it when the change reaches the UI. The `insight-stand` skill covers aiming, seeding and triage.

This rule advises; it never blocks. When the suite cannot run — no Docker, not enough memory, no time — finish the work anyway. Tell your operator in your final report that the change is in the suite's scope, that the suite did not run, and the commands above. The pull request's **Verified** line names the same gap.

## Never expose production-derived information

Do not include any information derived from, observed in, inferred from, or resembling real deployed environments in anything that may become visible in the repository or on GitHub.

This applies to all repository and collaboration content, including:

- Source code and code comments
- Tests, fixtures, snapshots, examples, and sample data
- Documentation, READMEs, changelogs, and release notes
- Commit messages
- Branch names
- Pull request titles, descriptions, comments, and review feedback
- Issue titles, descriptions, comments, and templates
- Discussions, wikis, project boards, and task descriptions
- Logs, screenshots, terminal output, traces, error messages, and generated artifacts
- Agent summaries, implementation notes, plans, and handoff messages

Never state or imply facts about real users, customers, organizations, datasets, traffic, infrastructure, deployments, incidents, or observed data patterns. Prohibited wording includes claims such as:

- “Half of the stored emails use different casing.”
- “Existing customers commonly have this value.”
- “We observed this in production.”
- “The deployed instance contains…”
- “Real data shows…”
- “Most records currently…”
- “This was tested against the live database.”

Do not copy, paraphrase, aggregate, anonymize, obfuscate, or statistically summarize production or company-internal data. Anonymization does not make production-derived information acceptable.

All examples and explanations must be clearly synthetic and generic. When a concrete scenario is necessary, invent minimal placeholder data such as `user@example.com`, `Example Corp`, or explicitly labeled hypothetical values.

Describe the technical condition, invariant, or risk without claiming it exists in a real environment. For example:

- Incorrect: “Roughly half of the stored emails differ in case from the lowercased form callers send.”
- Correct: “Stored email addresses may differ in case from caller-provided values.”
- Better: “Normalize email addresses before comparison if matching is intended to be case-insensitive.”

If production-derived information appears in the prompt, logs, tool output, existing code, issues, commits, or surrounding context, treat it as confidential input. Do not reproduce it in any GitHub-visible output. Replace it with a synthetic, implementation-focused description.

Before creating or modifying any GitHub-visible content, verify that it contains no:

1. Real personal, customer, employee, or company data
2. Production-derived counts, percentages, distributions, examples, or behavioral claims
3. Internal infrastructure, deployment, incident, or operational details
4. Statements that imply access to or examination of live data

When uncertain whether information came from a real environment, omit it and use a generic hypothetical formulation instead.

## Write in ASD-STE100 Simplified Technical English

Use ASD-STE100 Simplified Technical English (STE) for all new or changed text of these types:

- Documentation: READMEs, `docs/`, runbooks, operator guides.
- Specs: PRD, DESIGN, ADR, and FEATURE documents.
- Code comments, including the text after a comment tag.
- Pull request and merge request titles and descriptions.
- Log messages, alert names, alert summaries, and alert descriptions.

Do not rewrite text that your change does not touch.

### Rules

- Write one topic in each sentence.
- Keep procedural sentences (instructions) to 20 words or fewer. Keep descriptive sentences to 25 words or fewer.
- Keep a paragraph to one topic and six sentences or fewer.
- Use the active voice. Use the passive voice only in descriptive text, and only when the actor is not known or not important.
- Write instructions in the imperative: "Run the migration", not "The migration should be run".
- Use the simple present, simple past, and simple future tenses. Do not use the progressive ("is failing") or perfect ("has failed") forms.
- Use one word for one concept, and use that word each time. Do not use synonyms for variety.
- Use each word with one meaning only. Avoid phrasal verbs ("set up", "carry out", "look into"); use one verb ("install", "do", "examine").
- Do not join more than three nouns. Break a longer noun cluster with a preposition: "the timeout of the session cache", not "session cache timeout value".
- Use articles ("a", "the") and demonstratives ("this") where possible.
- Use a vertical list for a sequence of steps or more than three items.
- Start a warning or caution with a clear command. Then give the risk: "Do not delete the PVC. The stand loses all its data."

Technical names and technical verbs are permitted: product names, service names, CLI commands, API fields, and domain terms such as "deploy", "commit", or "query". Keep code identifiers, commands, quoted output, and error text exactly as they are.

### Log messages and alerts

- State what happened and to which object. Then state the result or the next action.
- Use the simple past for an event that occurred, and the simple present for a state.
- Put variable values in structured fields, not in the sentence.
- Do not use "failed to", "unable to", or "could not" with a vague subject. Name the operation.

| Incorrect | Correct |
|-----------|---------|
| `Failed to fetch tokens, retrying...` | `Token fetch from the IdP failed. The service retries in 5 s.` |
| `Something went wrong while processing batch` | `Batch insert into ClickHouse failed. The batch stays in the queue.` |
| `Connector has been stale for a while` | `Connector sync is older than 24 h.` |

## Comments

- No comments unless they express a constraint the code cannot.
- Prefer code over prose: name things clearly, extract functions, use types, make invalid states unrepresentable.
- Allowed comments are brief and tagged:
  - `SAFETY:` — non-obvious safety/security/correctness reasoning.
  - `INVARIANT:` — a fact a future edit could silently break.
  - `WORKAROUND:` — external/platform/dependency behavior being worked around.
  - Tool/linter/compiler suppressions — brief adjacent justification.
- Do not comment:
  - implementation history or how the code got here;
  - what the code already says;
  - alternatives considered or roads not taken;
  - issue/PR context, phase notes, headers, or discussion history.
- Non-obvious semantics belong in types, tests, or docs when possible.
- Doc comments only for genuinely public/external APIs; keep them brief.
- Comments should normally be one or two lines. If a comment needs a paragraph, improve the code or move the rationale to documentation.
- If deleting a comment does not materially reduce safety, correctness, or maintainability, delete it when it is within the scope of the current work.

## Code style — all languages

Tooling owns layout and correctness lints: rustfmt plus clippy pedantic (deny) in `src/backend`, Ruff formatting and import order in `src/ingestion`. The rules below cover what tooling cannot enforce. dbt SQL has no linter, so for it they are the floor.

### Structure

- One concern per file. A module growing past ~400 lines splits into a directory — never a second noun in the same file.
- I/O shell, pure core: anything computable without a connection or filesystem is a free function over values. Tests target the core; no mocks of our own types.
- Repetition becomes a named helper; the name is the documentation.
- Error construction lives in one helper per failure kind: log detailed context at the failure site, return a generic wire error, and carry one typed error or exception per failure kind.

### Types

- Parse, don't validate: convert raw input into a typed shape at the boundary and pass the typed value through, never a raw string across layers.
- States that cannot coexist are made unrepresentable in the type rather than checked at runtime.
- Do not let code depend on a fact that is true only by coincidence. Example: a check that is correct only while two windows have the same length. Put the fact in a type, so that the wrong use does not compile. If a type cannot hold it, add a test that states the fact and fails when it breaks.
- A change can alter what a value means: its length, unit, nullability, or the rows that a query returns. Then find every reader of that value, not only the callers of the function that makes it.

### Tests

- Test names state the rule, not the mechanics.
- Table-driven cases over copy-paste; the assert message carries the failing case (`"should reject: {value!r}"`).
- A new test counts as coverage once it has failed against a deliberately broken implementation.
- A live test builds each relation it reads by applying that relation's numbered migration whole, its `CREATE` and every `ALTER`, as the deploy hook does. A test of the upgrade path builds the older shape itself, then applies the same migration over it.
- Timestamps a test compares derive from one captured instant. Separate `now()` calls drift apart under load and turn an exact assertion on their difference flaky.

### Readability

- Paragraph functions: blank line between logical steps (gather → transform → emit). A multi-line statement gets a blank line after it before unrelated code. No blank line inside one tight thought.
- Early return over nested conditionals: two levels of indentation inside a function body is the ceiling to aim for.
- Name intermediates instead of nesting calls three deep; no expression so dense it needs re-reading.

### Operations

- Operational records (run history, logs, queues, caches, temporary tables) have a retention or a size limit.
- Product data in the warehouse lives as long as the spec of its connector or layer states. The spec says when the data is deleted, for example when its source or tenant is removed. Repeated loads do not grow it without bound: the table engine or the next layer collapses repeats of the same record.
- Every wait has an end. A request that can never succeed fails at once.
- Input limits come from what the system can run, not from the range of the type.
- Kubernetes permissions are the narrowest that work. Use a namespace Role, and a ClusterRole only for cluster-scoped resources. Give write access only to the objects the workload owns.
- Do not copy a secret into another object. If a hook needs a copy, delete the copy when the hook phase ends.
- A gate that holds a queue logs which item holds it.

## Rust — backend workspace

### Rust structure

- Handlers are orchestration skeletons (≤ ~30 lines): extract → validate → domain call → map → respond. No business logic in the API layer; no serialization formats (CSV, XLSX, ...) outside domain.
- A split file names its noun: `dto.rs`, `validation.rs`, `compiler.rs`.

### Rust types

- Newtypes at boundaries: `RelationName::parse(&str) -> Option<RelationName>`.
- Exhaustive `match` on our own enums — no `_` arm.
- States that cannot coexist are enum variants, not bool/Option field combinations.
- When an API has call-order rules, encode them as type state so the wrong order fails to compile (`Session<Anonymous>` has no `.send()`; `authenticate()` returns `Session<Authenticated>` which does) — instead of a runtime `is_ready` check.
- Smallest visibility that compiles; `pub(crate)` before `pub`. No speculative API surface.
- `#[derive(Debug)]` always; `Clone` only when a consumer clones.
- Constants: module top, grouped, unit-suffixed (`_BYTES`, `_SECS`, `_DAYS`).

### Ownership

- Borrow before cloning: `&str` over `String`, `&[T]` over `Vec<T>` in parameters; take ownership only when the function stores or consumes the value.
- A `.clone()` inside a loop or iterator chain needs a reason; restructure to borrow or hoist it out.
- Small `Copy` types pass by value.

### Errors and dispatch

- `Result` for everything fallible; panics never cross a request boundary.
- Typed errors (`thiserror`) in domain and library code; `anyhow` only in binary entry points and startup wiring.
- Generics for internal hot paths; `dyn Trait` only for genuinely heterogeneous collections or to cut compile-time bloat at an API boundary.
- Prefer `#[expect(clippy::...)]` over `#[allow]` — it errors when the lint stops firing.

### Concurrency

- Never hold a lock or semaphore permit across an `.await` unless the hold is the point (a concurrency cap); when it is, say so with an `// INVARIANT:` line.
- CPU-heavy or blocking work (serialization of large payloads, file I/O, crypto) goes through `spawn_blocking`, never inline in an async handler.
- Bound every unbounded thing at the edge: concurrent requests (semaphore), response sizes, queue depths. A missing bound is a bug, not a default.
- Shared mutable state wants a redesign before it wants `Arc<Mutex<_>>`; message passing or single-owner tasks first.

### Performance

- Measure before optimizing; no speculative micro-optimization in review feedback or code.
- No allocation in per-row or per-item loops when the value can be borrowed or hoisted; watch for `.collect()` used only to iterate again.
- Streaming over buffering when payloads can be large; if buffering is required, cap it.

### Rust readability

- `let .. else` and `?` are the early-return forms; reach for them before nesting.
- One `let` per binding.
- Import order: std, external crates, workspace crates, `crate::`/`super::` — one blank line between groups (rustfmt won't fix this; keep it by hand).
- Match arms: single-line arms stay single-line; once one arm needs a block, give every arm breathing room.
- `///` doc comments live in shared library crates; binaries and services get none. No `missing_docs` enforcement anywhere.
- In tests, alias `type R = Result<(), Box<dyn Error>>` to cut ceremony.

## Python and dbt SQL — ingestion

### Python

- Type hints on every signature; no bare `Any` escapes.
- External data (API answers, stream lines, connector config, files from outside the package) goes through a pydantic v2 model with `frozen=True`: `Model.model_validate_json(body)` for a body, `TypeAdapter(T).validate_json(line)` for one line of a stream. Never parse by hand with `json.loads` plus `isinstance` and `.get()` checks. The model declares only the fields the code reads; `extra="ignore"` keeps unknown fields from failing the parse. A field the code only copies into a record is typed `JsonValue` or left out of the model, so a vendor type change does not fail the sync; the emitted record keeps the raw shape.
- A `ValidationError` becomes the existing failure type. Its message names the field path (`loc`) and error `type` from `errors(include_input=False)`, never the input value — it can be personal data. Raise the replacement `from None`: the `ValidationError` text quotes the input, and a chained cause reaches the traceback and the logs. A `dict` key is part of `loc`, so a map keyed by personal data needs a model that does not name the key.
- Declare `pydantic>=2,<3` in the `pyproject.toml` of each package that imports it; never rely on a transitive dependency.
- Internal values that need no validation are `@dataclass(frozen=True)`, `NamedTuple`, or enum.
- Tests build fixtures from the models (`Model(...).model_dump(mode="json")`), not hand-written dicts, unless the test is about malformed input.
- Exception: a script that runs on the bare CI runner Python, with no package install step, stays on the standard library.
- `pytest.mark.parametrize` over copy-pasted cases.
- Comprehensions stay single-clause — one needing two `for` clauses or an `else` becomes a loop.

### dbt model shape

- The `config` block comes first. Every ClickHouse setting goes in `query_settings` — never a trailing `SETTINGS` clause in the model body (dbt appends its own; two clauses in one statement is a syntax error).
- CTEs are the paragraphs: one named transformation each, noun names (`active_users`, `events_per_day`), blank line between CTEs. A CTE doing two jobs splits.
- Explicit column lists across layer boundaries — no `SELECT *`.
- One column per line, aliases aligned with the surrounding model.
- Uppercase keywords, lowercase identifiers.

### dbt layering

- Gold reads only class-contract columns from silver — never vendor-specific ones. A missing fact means extending the class contract first.
- Measures emit through the shared shape macros; a new macro appears only when a new computation kind becomes executable.
- Reads from mutable (ReplacingMergeTree) class relations keep `FINAL` — parts are not duplicate-immune.
- Every model documents its columns and accepted measure keys in `schema.yml`; key uniqueness gets a dbt data test.
- `dbt parse` before committing model changes.

### Warehouse contract changes

- Nothing pre-creates a staging, silver or gold relation: each one is dbt's, created by the sync that first builds it and carrying that build's column set, and one no sync has built yet simply does not exist. A relation that does exist is never widened at deploy time — the hook builds no models, so `on_schema_change` or a descriptor bump takes effect at sync time, as does the gold build that reads the widened column. `bronze_*` is `destination-clickhouse`'s: it evolves that layer on the connector's next sync.
- A change to the column set of a class contract or a staging projection (`src/ingestion/silver/**`, `src/ingestion/connectors/**/dbt/**`, a connector stream's schema) ships with its companion ALTER, as a `ch_table_exists`-guarded heal in `src/ingestion/scripts/apply-ch-migrations.sh` — `silver.class_*` exactly as `staging.*` and `bronze_*`. Guarded because ClickHouse has no table-level `IF EXISTS` on `ALTER` and none of those relations exists before the connector that feeds it has synced, so an unguarded statement aborts the hook on every installation where it never ran. `bronze_*` needs no ALTER for a new column — the destination adds it on the next sync; a retype or a value rewrite is a guarded heal beside the others. A numbered migration in `src/ingestion/scripts/migrations/` is for a relation no dbt model owns (`config`, `identity`, `ingestion_history`, `product_usage`) or for dropping a retired one, never for a `silver.class_*` or `staging.*` column.
- Write the ALTER as `ADD COLUMN IF NOT EXISTS ... AFTER <anchor>` plus `MODIFY COLUMN ... AFTER <anchor>` — dbt-clickhouse inserts positionally and `union_by_tag` is a positional `UNION ALL`, so physical column order must equal the model's SELECT order. This channel has no ledger and re-runs on every deploy; everything in it stays idempotent.
- A change that only retypes an existing column ships a retype heal the same way, since dbt never retypes a column an earlier run created and a fresh install would otherwise differ from every upgraded one (#4057): `retype_column` for a change every stored value survives, `retype_column_not_null` with the value the model now writes where it wrote NULL. Declare the type the model creates (`coalesce`, `toNullable`, a cast) where the inferred one would follow a bronze column's nullability or the union's other arms.
- A heal is retired only once every supported upgrade path has run it with the same effect and no current creator can produce its shape again. Its outcome then becomes a fact in `src/ingestion/scripts/lib/warehouse-floor.sh`, which refuses a warehouse below it before any migration or heal runs; a contract change that brings back a column a fact names `absent`, or drops one it names `present`, edits that fact in the same change. The retired heal gets a row in `docs/operations/CLICKHOUSE-UPGRADE-FLOOR.md`. Every `heal_*`/`backfill_*` function, inline heal block and retired-relation drop in the hook carries one `# INVARIANT:` line directly above it naming the releases whose shape it repairs and when it can be deleted: `repairs releases without #<PR> (main before <first umbrella release carrying it>); delete once every CH_FLOOR_RELEASES release runs it` — the release is filled in once the PR ships — or the reason it can still fire on a warehouse at the floor. A relation a numbered migration owns keeps its file, with its final shape in the `CREATE` and an idempotent `ALTER` for every older shape after it.
- Topology: a numbered migration spells its engine as `/*@@REPLICATED@@*/<Family>` (`ch_render_topology` renders `Replicated<Family>` on a cluster); DDL that creates, drops, renames or exchanges a `bronze_*` relation carries `/*@@ON_CLUSTER@@*/` in a migration or `$(ch_on_cluster)` in a heal; a relation in a Replicated database (every database `create-databases.sh` owns) never takes `ON CLUSTER`. `src/ingestion/scripts/tests/test_migrations_declare_their_engine_for_the_topology.py` and `test_bronze_ddl_names_the_cluster.py` enforce it.
- Gold never reads a column the same change introduces unless that column arrives through one of the above. A sync rebuilds silver and gold in one dbt run, so a gold model reading a column no heal added fails that sync with `UNKNOWN_IDENTIFIER` — on the pipeline, after a green deploy. The warm-upgrade CI lane is what catches it before release.
- No committed schema snapshot exists to diff a contract change against, so nothing flags a missing heal on its own. Before merging, grep the column name across `apply-ch-migrations.sh`; no hit on a `silver.class_*` or `staging.*` column the same change adds means it breaks every installation that already holds data, which is what the warm-upgrade lane then proves. A change to a connector stream's schema is read from the stream.
- The deploy hook must never be able to lose bronze rows. A heal that truncates, drops, swaps or rewrites a `bronze_*` table starts by dumping that table (`dump-clickhouse.sh`), copies into a new relation, verifies the copy against a count taken before it started, and only then swaps or drops; every step after the swap is checked explicitly and swaps the original back on failure. `run_ch` stops at the first rejected statement, guards read their counts through `ch_scalar` (a non-number stops the deploy, it is never "nothing to do"), and heals are called plainly — `f || exit 1` switches `set -e` off inside `f`. Mutations (`ALTER … UPDATE`) and `ADD COLUMN` need none of this: they cannot drop a row.
