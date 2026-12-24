# silver/git

Git silver models. Two layers:

- **Class union** (`class_git_*`): per-source staging (GitHub, Bitbucket Cloud)
  unioned into source-neutral row-level tables. Contract relied on by every
  downstream git query.
- **Facts** (`fct_git_*`): row-level enrichment on top of class_git_*
  (one row in = one row out, adds `person_key`, `week`, derived flags).
- **Metrics** (`mtr_git_*`): aggregate tables ready for dashboards.

## Models

### Class union

| Model | Grain |
|---|---|
| `class_git_repositories` | one row per repo |
| `class_git_repository_branches` | one row per branch |
| `class_git_commits` | one row per commit |
| `class_git_file_changes` | one row per file change |
| `class_git_pull_requests` | one row per PR |
| `class_git_pull_requests_reviewers` | one row per reviewer action |
| `class_git_pull_requests_comments` | one row per PR comment |
| `class_git_pull_requests_commits` | one row per PR ↔ commit link |
| `class_git_pr_review_events` | one row per review verdict or PR comment (no body text) |

### Facts

| Model | Grain | Adds |
|---|---|---|
| `fct_git_pr` | one row per PR | `person_key`, `state_norm`, `cycle_time_h` |
| `fct_git_commit` | one row per commit | `person_key`, `week` |
| `fct_git_file_change` | one row per file change | `person_key` (via commit), `week`, `file_category` (vendored\|code\|spec\|config) |
| `fct_git_review` | one row per review | reviewer `person_key` |

### Metrics

| Model | Grain | Metrics |
|---|---|---|
| `mtr_git_person_totals` | `(insight_tenant_id, person_key)` | `prs_created`, `prs_merged`, `avg_pr_cycle_time_h`, `commits`, `loc`, `clean_loc` |
| `mtr_git_person_weekly` | `(insight_tenant_id, person_key, week)` | `commits`, `prs_merged`, `code_loc`, `spec_lines`, `config_loc` |

## Identity

`person_key` is the stable identifier exposed by every fact/metric. Current
implementation uses `lower(author_email)` with fallback to `author_name` when
email is empty (Bitbucket Cloud PR authors have no email).

Once identity resolution is wired end-to-end via `class_people.person_id`, the
facts will resolve `person_key → person_id` without changing downstream
metrics.

### Reviewer namespace (separate)

`fct_git_review.person_key = lower(reviewer_name)` — GitHub login or
Bitbucket display_name. This is a **different namespace** from the
email-based key on `fct_git_pr` / `fct_git_commit`, so the same human will
not match across reviews and commits until an identity bridge resolves
login ↔ email.

Consequence for now: `reviews_given` is **not** included in
`mtr_git_person_totals`. It returns once the bridge lands. `fct_git_review`
remains available for reviewer-scoped analysis.

## Running

```bash
# full chain from any git source to metrics (traverses via ref edges)
dbt run --select tag:github+         # or tag:bitbucket-cloud+
# all silver models (class + fct + mtr across every domain)
dbt run --select tag:silver
```

## Caveats

- Bitbucket Cloud reports no close time on a pull request, so `closed_on` is
  derived in staging. The terminal entry in the request's activity supplies it
  whenever there is one. A merge reached by pushing a commit that carries the
  request's head produces no merge action and so no such entry, and for those
  the merge commit the request names is what corroborates that the merge
  happened: with no such commit collected — or a reported prefix that names two
  commits in the repository — the request keeps NO close time and reaches no
  close-dated measure. With one, the time is the request's own last update when
  nothing in its activity accounts for that update (an unexplained update IS
  the silent state change), and the merge commit's own timestamp when a comment
  does account for it. Whichever is chosen is never earlier than the creation,
  and nothing is invented: if neither candidate qualifies there is no close
  time. All of this is MERGED-only — a declined or superseded request without a
  terminal entry keeps no close time whatever hash it carries.
- `closed_on_reported` carries the close time as the SOURCE stated it and
  nothing derived, so the two readings stay apart. The recovery above answers
  which DAY a merge landed on, which is what a count needs; a duration measured
  to a recovered time would report an interval nobody observed, so every
  interval measure in gold reads `closed_on_reported` and drops the request
  where it is null. GitHub and GitLab state the time themselves, so for them the
  two columns agree.
- `mtr_git_person_weekly` buckets every metric by **commit-date week**,
  including `prs_merged` (week is the PR's merge-commit week when
  `merge_commit_hash` resolves, else `closed_on` week). All CTEs share the
  same week semantic so the final join never splits a person across rows.
- `file_category` regex matches common test/spec/config path patterns.
  Vendored/generated content (deps, build output, generated/minified files) is
  classified `vendored` first — via the shared `git_vendored_path_regex` macro,
  configurable through the `git_vendored_path_patterns` dbt var — and so is
  excluded from `code_loc` / `clean_loc`.
- PR `state` values are source-case-preserved (`MERGED`, `OPEN`). Facts expose
  `state_norm = lower(state)` for downstream use.
- `pickup_time` and `rework_ratio` are excluded here because Bitbucket Cloud
  staging currently lacks the signals they need (`reviewed_at` NULL,
  `commit_order` zero). Both return once the Bitbucket Cloud stream-expansion
  PR lands.

## Unified metrics

The unified metrics runtime reads git observations from
`insight.git_metric_observations` (`src/ingestion/gold/`), which consumes
the class models directly. PR authors resolve account-first — the account
the source names, then the request's own address, and never an address
read off its commits, which belong to whoever wrote them rather than to
whoever opened the request (#3197). A request the source names neither
for is excluded, and an account nothing has bound stays unresolved
rather than reaching some other person (honest absence). File classification
for unified measures lives in the shared gold macro
`dbt/macros/git_file_category.sql` (`vendored | test | docs | config | code | other`),
computed at read time so taxonomy changes apply retroactively. `vendored`
(machine-produced deps/build/generated output, matched by the shared
`git_vendored_path_patterns` var) is excluded from the `code_lines_added`
measure and surfaced distinctly under the `vendored` category in the total
`lines_added` breakdown. The `git_test_path_patterns` var holds the test paths:
test folders and the usual test file names of JavaScript, TypeScript, Python,
Go, Rust, C#, Java and Kotlin. For Scala and Groovy, only the names that end in
Test, Tests or TestCase are tests. Spec and Suite files are code outside a test
folder.

`fct_git_*` and `mtr_git_*` have no reader in the serving path; new metric
work targets the gold observation model.
