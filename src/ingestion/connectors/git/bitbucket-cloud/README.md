# Bitbucket Cloud (git-cli-proxy) Connector

Declarative Bitbucket Cloud connector that extracts commit-level data through
the [git-cli-proxy](../../../../../docs/components/connectors/git/git-cli-proxy/specs/DESIGN.md)
instead of the vendor API. Bitbucket is where the per-commit API cost hurts
most: the CDK connector calls `diffstat/{sha}` once per commit against a
~1000 req/h budget, so a 50k-commit repository is a multi-day backfill. The
proxy serves the same rows from a bare clone.

Repository discovery still uses the Bitbucket API — one call per page of
repositories, not per commit.

Auth: an Atlassian API token as HTTP basic `username:token`, or a workspace /
project / repository access token as `Bearer` with the username left empty —
both for the API and (forwarded per request, never stored) for the clone the
proxy performs.

## Prerequisites

1. A credential that can read both repositories and pull requests — neither
   permission implies the other, and a token holding only the first lists
   repositories while every pull-request call 403s, which the per-repository
   handler skips silently. The two families name them differently:

   | credential | `bitbucket_username` | permissions |
   |---|---|---|
   | Atlassian API token | account email | `read:repository:bitbucket`, `read:pullrequest:bitbucket` |
   | workspace / project / repository access token | empty | `repository`, `pullrequest` |

   The roster stream additionally wants workspace membership read; without it
   `workspace_members` 403s and is skipped, costing account display names.
2. A reachable git-cli-proxy deployment and its bearer token. In-cluster the
   umbrella composes both (`insight-git-cli-proxy-config`); the proxy accepts
   traffic only from the namespaces its NetworkPolicy allows.

## K8s Secret

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-bitbucket-cloud-main
  labels:
    app.kubernetes.io/part-of: insight
  annotations:
    insight.cyberfabric.com/connector: bitbucket-cloud
    insight.cyberfabric.com/source-id: bitbucket-cloud-main
type: Opaque
stringData:
  bitbucket_username: "CHANGE_ME"   # account email for an API token; empty for an access token
  bitbucket_token: "CHANGE_ME"
  bitbucket_workspaces: '["acme"]'
  bitbucket_start_date: "2026-01-01"
```

The proxy's address and source token are absent by design: the chart owns the
address and the key, and reconcile injects the address and a token it signs for the source, so nothing here tracks the proxy's port or rotates
with its token.

`bitbucket_start_date` is the one bound: no stream fetches anything older, and a
repository nobody has touched since it is never listed, so never cloned.

### Fields

| Field | Required | Description |
|-------|----------|-------------|
| `bitbucket_username` | No | Atlassian account email/username. Set for personal API tokens (Basic `username:token`); leave empty for workspace, project and repository access tokens (Bearer). The clone username the proxy presents is derived from the same choice |
| `bitbucket_token` | Yes | API token or access token; see Prerequisites for the permissions each family names |
| `bitbucket_workspaces` | Yes | JSON array of workspace slugs |
| `bitbucket_api_base_url` | No | API base URL (default `https://api.bitbucket.org/2.0`) |
| `bitbucket_exclude_repositories` | No | JSON array of regular expressions matched against a repository slug; a match is never listed, cloned or walked. Matched with `search`, so anchor with `$` for "ends with" (e.g. `["\\.rospecs$"]`). Empty collects everything |
| `bitbucket_api_calls_per_hour` | No | Requests per hour spent against the Bitbucket API, as a string (default `"1000"`, the documented floor for repository data). Raise it where the token is granted more; proxy calls are not counted |
| `bitbucket_start_date` | Yes | Earliest date fetched, by every stream (YYYY-MM-DD); bounds the first-sync cost |

### Automatically injected

| Field | Source |
|-------|--------|
| `insight_tenant_id` | `tenant_id` from tenant YAML |
| `insight_source_id` | `insight.cyberfabric.com/source-id` annotation |

### Local development

```bash
cp src/ingestion/secrets/connectors/bitbucket-cloud.yaml.example src/ingestion/secrets/connectors/bitbucket-cloud.yaml
# fill in real values, then:
kubectl apply -f src/ingestion/secrets/connectors/bitbucket-cloud.yaml
```

## Streams

| Stream | Upstream | Sync Mode | Cursor |
|--------|----------|-----------|--------|
| `repositories` | Bitbucket `/2.0/repositories/{workspace}` | incremental | `updated_on` |
| `repository_visibility` | Bitbucket `/2.0/repositories/{workspace}`, unfiltered, one row | full refresh | — |
| `commits` | proxy `/v1/commits` | incremental, per repository | `committed_date` |
| `file_changes` | proxy `/v1/file-changes` | incremental, per repository | `committed_date` |
| `branches` | proxy `/v1/branches` | incremental, per repository pushed to | `repository_updated_on` |
| `pull_requests` | Bitbucket `/pullrequests` (all states) | incremental, per repository pushed to | `updated_on` |
| `pull_request_comments` | `/pullrequests/{id}/comments` | windowed PR parent, full refresh per PR | — |
| `pull_request_commits` | `/pullrequests/{id}/commits` | windowed PR parent, full refresh per PR | — |
| `pull_request_diffstat` | `/pullrequests/{id}/diffstat` | windowed PR parent, full refresh per PR | — |
| `pull_request_activity` | `/pullrequests/{id}/activity` | windowed PR parent, full refresh per PR | — |
| `workspace_members` | `/workspaces/{w}/members` | full refresh | — |
| `pipelines` | `/repositories/{r}/pipelines` | newest-first data feed, per repository pushed to | `changed_on` |
| `deployments` | `/repositories/{r}/deployments` | client-side bound on every listed deployment, per repository pushed to | `last_update_time` |
| `commit_authors` | proxy `/v1/authors/changes`, then `/repositories/{r}/commit/{sha}` | incremental, one lookup per changed author | `changed_at` |

### How the streams fit together

`repositories` fans out over the configured workspaces (`ListPartitionRouter`)
and is the incremental **parent**: every per-repository stream routes through
`SubstreamPartitionRouter` and sets `incremental_dependency: true`, so a sync
visits only repositories whose `updated_on` advanced since one lookback window
before the last sync. The CDK persists parent state only when the child stream
is incremental, which is why `branches` carries a cursor: the proxy lists every
head regardless, and the cursor's only job is to make the listing's state
persist. It is the repository's `updated_on` stamped onto each head row — the
vendor's clock — rather than the head's own committer date, which a pusher's
clock can set in the future and which would then close every later slice.

`commit_authors` is the exception: it does not fan out over repositories. The
proxy records every author it observes in the repositories it fetches for this
source and stamps each one with its own clock whenever something about the
author changes — first sighting, first sighting in another repository, more
commits, or a credential that can newly read them. The stream reads the authors
changed since its cursor — bounded to those whose newest commit is on or after
`bitbucket_start_date`, because the feed holds every author in a mirror's whole
history and a first sync would otherwise ask Bitbucket about each of them — and
asks Bitbucket who each one is through one sample commit. Its state is that one
cursor, so a sync's memory does not grow with the
number of repositories it lists; a nested per-repository author list would make
the CDK hold a copy of the whole per-repository state for every lookup in
flight. An author revealed by a fetch later in the same sync is resolved by the
next sync.

The vendor moves a repository's `updated_on` on pushes only. For commits, file
changes and branch heads that bound is exact — a head moves on
a push and nothing else — with one exception: a default branch changed in the
repository settings without a push is reported at that repository's next push.
For pull requests, pipelines
and deployments it is the accepted cost of not listing every repository every
sync: a pull request reviewed, commented on or declined, or a pipeline started
by a schedule or by hand, on a repository nobody pushed to since the last sync
is collected at that repository's next push. Whatever the size of the
workspace, a sync spends one listing request per repository pushed to.

The proxy routes on a **flat** `clone_url` field, but Bitbucket nests clone
links in an array (`links.clone[]`, one entry per protocol). Every repositories
stream therefore hoists the `https` entry to a top-level `clone_url` in a
transformation. The API link is used rather than a URL derived from
`full_name`: deriving would duplicate knowledge of the host layout.

The streams are otherwise independent: each carries its own cursor and asks the
proxy for its own window. They join downstream by `sha`.

Every stream that fans out over repositories takes `repositories` as its
parent by reference, and the four pull-request children take `pull_requests`
the same way: one definition per listing, no copies. The CDK caches
parent-stream responses per stream name and URL for the life of the sync, so
a stream that asks for a listing another stream already fetched reads it from
the cache. One blocking stream group per level runs `repositories`, then
`pull_requests`, then the four children one at a time, so on that chain every
read after the first is a cache hit rather than a race to the vendor. The proxy
walks, pipelines and deployments start together once `repositories` is done:
their reads share the cache where they do not overlap and read the vendor
where they do. Each child
still keeps its own copy of the listing's cursor in its state; when two
children's cursors for a repository differ (one of them lagged), their URLs
differ, both read the vendor, and nothing is shared or lost. The listing request
reads no clock for the same reason: its window opens at the cursor and has no
upper bound, so `pull_requests` and its four children, which start hours apart,
build the same URL.
The cursor is per repository, so a walk is one repository's few pages and the
one-hour lookback covers a request updated while they are served. Past the CDK's
10,000-partition ceiling the cursor collapses to one global value: a walk becomes
the whole sync, the CDK widens the next window by the previous sync's runtime on
top of the lookback, and since each stream measures its own runtime their URLs
stop matching. Sharing is a per-repository-cursor property.

`branches` re-reads every head of a repository it visits — its cursor filters
nothing, so a head reset to an older commit lands too — and bronze keeps the
latest state per branch; head-movement history is derived by the `snapshot` /
`fields_history` dbt macros. Its `unique_key` excludes `head_sha`, so the
ReplacingMergeTree collapses to current state and a head move is a
tracked-column change. A branch deleted on the vendor keeps its last row.

Every proxy request carries `X-Max-Staleness` of one hour, below the sync
interval: a repository is only asked for because it was pushed to since the last
sync, so the proxy fetches it rather than serving the previous sync's mirror,
and the streams of one sync that visit the same repository share that fetch. A
mirror less than an hour old is still served, so a push landing in that hour is
read by the next sync, whose listing reopens one lookback window back. A walk
that outlives the window can see another stream's fetch move the refs under it;
the proxy answers its next page `409` and the stream restarts the walk — commits
and file changes from the last commit they emitted. The proxy's own default
window is sized for a daily schedule and is not relied on.

### Bitbucket-specific behaviours

- **Pagination** of the per-request children is cursor-style: the response
  carries an absolute `next` URL, consumed via `RequestPath`. The repository and
  pull-request listings walk by keyset instead (below).
- **`fields=`** trims the response to the used properties; the full repository
  object is large and most of it is unused here.
- **The "updated after" bound is server-side**, expressed as
  `q=updated_on >= <bound>` (the `repos_since_cursor` anchor). It has to be:
  a cursor's `start_datetime` filters no records unless the stream also sets
  `is_client_side_incremental`, and none of these do. The listing is requested
  `sort=created_on` with a `created_on > <last seen>` bound in `q` instead of
  the vendor's page numbers (the `repository_keyset_paginator` anchor): a
  repository pushed while a long walk runs would otherwise shift the pages
  under the reader and hide a neighbour. The cursor takes the newest
  `updated_on` seen, whatever the order.

### Cold repositories

The first request for an uncached repository is held in-connection while the
proxy clones it, and while it waits for cache headroom; a `429` +
`Retry-After` is the exception (headroom exhausted for the whole wait) and
every proxy stream retries it. Every proxy request carries
`X-Repo-Size-Hint`, the repository's reported size, so the proxy reserves
that much cache instead of its per-repository cap. `409` (the pinned snapshot
was superseded) restarts the walk from the last record already seen; `413`
(repository over the proxy's size cap) fails the stream; `401` is the proxy
token and fails as a config error.

## The start-date bound

`bitbucket_start_date` means one thing — fetch nothing older — and every stream
has to enforce it in the REQUEST. Declaring it as a cursor's `start_datetime`
does not filter: the CDK only tracks state with it, so a stream that declares it
and nothing else still fetches everything. Two shared anchors carry the request
forms so an omission is visible:

| anchor | applies to | form |
|---|---|---|
| `repos_since_cursor` | `repositories`, the parent of every stream that fans out over repositories | `q=updated_on >= <the reading stream's saved cursor, one lookback back; the start date where it saved none>`, server-side |
| `prs_since_start` | `pull_requests`, the parent of the four per-PR children | `q=updated_on >= <the stream's own cursor>` |

Filtering repositories server-side is what bounds the clone cost: an untouched
repository is never returned, so the proxy never walks it. VERIFIED against the
live API — a workspace of 407 public repositories returns 47 for a cutoff six
weeks back, and no row below the cutoff.

That filtering is also why an empty repository listing is ordinary rather than
alarming, and why the one listing that must mean something is exempt from it:
`repository_visibility` asks for a single repository with no `q`, so its empty
answer means one thing to the connector — no repository is reachable. A token
that has lost repository access is served `200` with an empty page, not an
error code, so without that probe every stream lands zero rows and the sync
still reports success.

One stream cannot comply. The deployments endpoint rejects `sort=created_on`
(400) and **accepts a `q` on `created_on` while silently ignoring it** — a
cutoff years in the future still returns every row. Its bound is therefore
applied to the records after the fetch (`is_client_side_incremental`): the
requests still walk a repository's whole deploy history, but only a deployment
whose state changed since the last sync reaches bronze. The bound reads
`last_update_time`, which moves with every state change, not `created_on`: a
manual deploy runs after newer deployments exist, and a `created_on` bound
would never pass its outcome.

## Partial clone support: settled

Bitbucket Cloud honours `--filter=blob:none` (verified live — git-cli-proxy
PLAN §9.2). One sizing consequence remains: because patch text is stored, the
first backfill lazily pulls essentially every blob while paging history, so
the proxy cache should be sized for roughly full-clone weight per Bitbucket
repository during backfill; the post-serve purge returns entries to the
blobless skeleton afterwards.

### PR size

`pull_request_diffstat` is the only source of pull-request line counts:
Bitbucket has no GraphQL API and carries no diff totals on the pull request
itself, so the per-file diffstat rows are it. Grain therefore differs from the
GitHub and GitLab diff-stat streams, which get pull-request-level totals in one
query — silver sums these rows per pull request. A pull request whose branches
share no history has no computable diff and answers 400; that pull request is
skipped, the rest continue.

## Silver Targets

The staging models under `dbt/` carry `silver:class_git_*` tags and feed the
shared git classes. `union_by_tag` UNION ALLs every tagged branch positionally,
so each model's SELECT list matches the class column-for-column and type-for-type
— a mismatch raises `Code: 386 NO_COMMON_TYPE` and breaks the class for every
source that shares it.

| Stream | Staging model | Class |
|---|---|---|
| `repositories` | `bitbucket_cloud__repositories` | `class_git_repositories` |
| `branches` | `bitbucket_cloud__repository_branches` | `class_git_repository_branches` |
| `commits` | `bitbucket_cloud__commits` | `class_git_commits` |
| `file_changes` | `bitbucket_cloud__file_changes` | `class_git_file_changes` |
| `pull_requests` + `pull_request_diffstat` | `bitbucket_cloud__pull_requests` | `class_git_pull_requests` |
| `pull_requests` (participants) | `bitbucket_cloud__pull_requests_reviewers` | `class_git_pull_requests_reviewers` |
| `pull_request_comments` | `bitbucket_cloud__pull_requests_comments` | `class_git_pull_requests_comments` |
| `pull_request_commits` | `bitbucket_cloud__pull_requests_commits` | `class_git_pull_requests_commits` |
| `pipelines` | `bitbucket_cloud__ci_runs` | `class_git_ci_runs` |
| `deployments` | `bitbucket_cloud__deployments` | `class_git_deployments` |
| `deployments` | `bitbucket_cloud__deployment_events` | `class_git_deployment_events` |

Bronze keeps only the latest state of a pipeline or a deployment. The CI models
add the rerun counter (`run_number`) or the state version (`version`) to the row
key, so silver keeps one row per run attempt and one event per deployment state
that a sync observed.

`workspace_members` lands in bronze only; no class consumes it yet.
`repository_visibility` is diagnostic and stays that way: one
row per workspace recording that the token reached something, fed to no class.

## Not in git

Pull requests and their children (comments, reviewers, commits, diffstat) come
from the vendor API — that data does not exist in a clone.
