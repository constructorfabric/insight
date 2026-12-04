# Claude Team Connector

Extracts claude.ai Team plan data (organization roster, pending invites, overage spend, per-user Claude Code metrics, and per-member daily activity across chat, Cowork and Claude Code) into the Bronze layer.

**Authentication model**: this connector talks to a **customer-deployed proxy** (not to claude.ai directly). The proxy holds the claude.ai sessionKey cookie inside the customer's environment; Insight authenticates to the proxy with a shared bearer token. The session cookie never enters Insight infrastructure.

Proxy source code, Dockerfile, and deployment docs:
**[gitlab.constr.dev/insight/secure-enclave → proxies/claude_team/](https://gitlab.constr.dev/insight/secure-enclave)**

## Specification

- [Chat and Cowork PRD](specs/CHAT-AND-COWORK-PRD.md) sets what Team tenants get from chat and Cowork usage.
- [Chat and Cowork design](specs/CHAT-AND-COWORK-DESIGN.md) sets how the streams read, gate and map that data.
- [Paged read completeness](specs/PAGED-READ-COMPLETENESS.md) records the open paging problem both daily per-member reads share.


## Prerequisites

1. The customer is on a **claude.ai Team plan** with an active organization.
2. The customer has deployed the **claude-team-proxy** Docker container from `secure-enclave/proxies/claude_team/` on their infrastructure and exposed it over the network (typically behind TLS + reverse proxy).
3. The customer has installed a valid sessionKey into the proxy via `POST /admin/session-key`. The proxy returns 503 from `/api/*` until this is done.
4. Insight and the customer have exchanged the bearer token (`proxy_auth_token`) out-of-band.
5. To collect `claude_team_code_metrics`, the account associated with the sessionKey must have access to Claude Code usage metrics within the org.
6. To collect `claude_team_overage_spend`, the sessionKey must have `billing:view` permission. If absent, the stream is silently skipped (sync stays GREEN, zero records).
7. To collect `claude_team_member_activity`, the sessionKey must belong to an organisation Owner or Primary Owner, who alone see Team plan usage analytics. Otherwise the endpoint returns 403, both member activity streams are skipped (sync stays GREEN, zero records), and the `assert_ai_assistant_usage_stream_not_silent` check reports the instance.

## K8s Secret

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-claude-team-main
  namespace: insight
  labels:
    app.kubernetes.io/part-of: insight
  annotations:
    insight.cyberfabric.com/connector: claude-team
    insight.cyberfabric.com/source-id: claude-team-main
type: Opaque
stringData:
  claude_org_id:    "<uuid-from-claude.ai>"
  proxy_url:        "https://claude-team-proxy.customer.example.com"
  proxy_auth_token: "<shared-bearer-token>"
  # start_date: "2025-11-24"  # optional; earliest code_metrics backfill date (YYYY-MM-DD)
```

### Fields

| Field | Required | Description |
|-------|----------|-------------|
| `claude_org_id` | Yes | UUID of the claude.ai organisation. Find via DevTools console: `fetch('/api/organizations').then(r=>r.json()).then(console.table)` |
| `proxy_url` | Yes | Base URL of the customer-deployed claude-team-proxy. No default — must be set per installation. |
| `proxy_auth_token` | Yes | Bearer token sent as `Authorization: Bearer <token>` on every request to the proxy. Must match the proxy's `PROXY_AUTH_TOKEN` env var. |
| `start_date` | No | Earliest date for the daily streams' backfill (YYYY-MM-DD): `claude_team_code_metrics`, `claude_team_member_activity` and their `_org` envelopes. Default: 7 days ago. Each stream starts no earlier than its floor: `2025-11-24` for the Claude Code streams, `2026-01-01` for the member activity streams. Has no effect on the three snapshot streams. |

> **The claude.ai sessionKey is NOT in this Secret.** It lives only on the customer's proxy container. Cookie rotation is the customer's responsibility — Insight never sees it.

### Automatically injected

These fields are added to every record by the connector — do **not** put them in the K8s Secret:

| Field | Source |
|-------|--------|
| `insight_tenant_id` | `tenant_id` from tenant YAML (`connections/<tenant>.yaml`) |
| `insight_source_id` | `insight.cyberfabric.com/source-id` annotation on the K8s Secret |
| `unique_key` | Composite primary key (varies per stream — see Streams below) |
| `data_source` | Always `insight_claude_team` |
| `collected_at` | UTC ISO-8601 timestamp at extraction time |

## Streams

| Stream | Endpoint (via proxy) | Sync Mode | Cursor | Step | Pagination | unique_key |
|--------|----------------------|-----------|--------|------|-----------|------------|
| `claude_team_members` | `GET /api/organizations/{org}/members` | Full refresh | — | — | None (plain array) | `{tenant}-{source}-{account.uuid}` |
| `claude_team_invites` | `GET /api/organizations/{org}/invites` | Full refresh | — | — | None (plain array) | `{tenant}-{source}-{uuid}` |
| `claude_team_overage_spend` | `GET /api/organizations/{org}/overage_spend_limits` | Full refresh | — | — | PageIncrement (100/page) | `{tenant}-{source}-{account_uuid}-{YYYY-MM-DD}` |
| `claude_team_code_metrics` | `GET /api/claude_code/metrics_aggs/users` | Incremental | `metric_date` | P1D | OffsetIncrement (100/page) | `{tenant}-{source}-{date}-{email}` |
| `claude_team_code_metrics_org` | `GET /api/claude_code/metrics_aggs/users` | Incremental | `metric_date` | P1D | None (envelope, not the `users` array) | `{tenant}-{source}-{date}` |
| `claude_team_member_activity` | `GET /api/organizations/{org}/analytics/activity/users` | Incremental | `metric_date` | P1D | `page` (100/page) until `has_more` is false | `{tenant}-{source}-{date}-{member}-{read time}`, the member being `account_uuid`, else the lowercased email |
| `claude_team_member_activity_org` | `GET /api/organizations/{org}/analytics/activity/users` | Incremental | `metric_date` | P1D | The same pages; each page's envelope, not the `members` array | `{tenant}-{source}-{date}-{page}-{read time}` |

### Notes

- **`claude_team_members` / `claude_team_invites`**: full snapshot — only the current state is returned. Historical invite events (accepted/expired) are not recoverable from this endpoint.
- **`claude_team_overage_spend`**: requires `billing:view` permission on the sessionKey. Returns HTTP 403 if absent; the error handler marks the stream as empty and continues the sync. The key carries the read day because the endpoint reports only the billing month in progress and keeps no history, so one API object is one reading of a seat: keyed on the seat alone Bronze held one row per seat and no closed month could be reproduced, and keyed on seat-and-month it held each month's closing figure but overwrote the readings inside the month, leaving the spend part way through a month nowhere. `snapshot_date` carries the same day in the record. A re-run on the same day replaces its own row rather than adding a second.
- **`claude_team_code_metrics`**: one API request per day in the backfill window (P1D step). The endpoint is the most expensive (~3–13 s per page due to API-side aggregation). The `metric_date` field is injected by the connector — the API omits it from per-user objects.
- **`claude_team_code_metrics_org`**: the same request as `claude_team_code_metrics`, but the record is the response envelope rather than its `users` array, so it captures the org-level `pr_attribution` and top-user rankings. One request and one row per day; the per-user array and the paging flag are stripped so the roster is not stored twice. No Silver target — the AI class contracts are per-person, and the vendor keeps no history of these values, so Bronze is where they are retained.
- **`claude_team_member_activity`**: one request per page per day, sorted by `days_active`, the one accepted sort that keeps members whose other counters are zero. Every field of the member row is kept, and every read keeps its own rows, so a later read never replaces an earlier one; `claude_team__ai_assistant_usage` maps its chat and Cowork counters into `class_ai_assistant_usage`. Every member ties on the sort, so a page walk can skip or repeat a member. Staging admits a read only when its envelope pages run 1..n ending on `has_more` false, report one `total`, none is `truncated`, every member row has an identity (its `account_uuid`, else its lowercased email), and its distinct members equal the members its pages returned. `total` decides nothing, because the vendor can count accounts it does not return. `assert_ai_assistant_usage_read_was_complete` reports every day no read of which was admitted, and `assert_ai_assistant_usage_vendor_counts_are_served` records a served day short of the vendor's count. Throttling is rate-limited, and 408, 409, 425, 499 and every 5xx are retried. A 401 or 404 fails with the setting to check, and any other 400 with the vendor's reason. Every other answer without a `members` list, such as an HTML page from the proxy's browser, fails the stream instead of reading as an empty day.
- **`claude_team_member_activity_org`**: the envelope of every page of the same walk, one row per page per read, carrying `total` (members the vendor counts as active that day), `truncated`, the paging fields and `members_returned`, the members that page returned. Stored for a page that returned members or counts any; an empty day stores nothing. The two streams walk the pages in separate requests.
- **Hard floor `2025-11-24`** for the Claude Code streams: their cursor starts no earlier than this date, whatever `start_date` says.
- **Hard floor `2026-01-01`** for the member activity streams: the vendor answers an earlier day with HTTP 400 `Data is only available from <date> onwards.` The connector reads that answer as an empty day, matched on the JSON error's message and only after the retryable statuses, so a floor the vendor moves later skips the days before it instead of failing the sync. The same words in an HTML page or a retried status do not match, and any other 400 still fails the read.
- **Last day is yesterday (UTC)** for the member activity streams: the vendor refuses today with HTTP 400 `Data is only available through yesterday (UTC)`, so the cursor ends at yesterday and never asks for it. That 400 is not read as an empty day; it still fails the read.

## Silver Targets

Silver transformations are out of scope for this MVP (Phase 6+). `dbt_select` in `descriptor.yaml` is intentionally empty. Once Silver models land they will be tagged `claude-team` and selected via `tag:claude-team+`.

## Operational Constraints

- **sessionKey expiry**: when the cookie expires (~30–90 days, no published TTL), the proxy `/api/*` calls start returning 502 with "transport not ready". The customer rotates the cookie via `POST /admin/session-key` on the proxy — no change required on the Insight side.
- **Cloudflare challenge**: the proxy solves the CF challenge during `setSessionKey`, not at startup. First call after a key rotation may take up to 60 s. Insight retries on transient 503/502.
- **Token rotation**: `proxy_auth_token` rotation requires updating both the K8s Secret here and the `PROXY_AUTH_TOKEN` env on the proxy container. Coordinate via the customer.
- **One proxy = one org**: the proxy container is bound to a single `CLAUDE_ORG_ID`. Multiple claude organisations require multiple proxy deployments and multiple Insight connector instances.
- **Reporting lag**: a day keeps being revised for a while after it closes. The daily streams read up to the newest day their endpoint serves, today for the Claude Code streams and yesterday (UTC) for member activity, and re-read that tail on every run (`lookback_window: P2D`) rather than waiting for it to settle: a revised day returns with a later `_airbyte_extracted_at`, and `ReplacingMergeTree(_version)` keeps it. Reading recent days late instead left them absent until they settled, which reads downstream as no activity rather than as no data (#2682).
- **Month-end reads**: a billing month's figure is whatever its last read inside that month said, and `claude_team_overage_spend` is Full refresh with no cursor and no `lookback_window`, so nothing re-reads a day that was missed — a single nightly run makes the final day of a month a single point of failure. The schedule therefore adds 09:00, 15:00 and 21:00 UTC on days 28-31. Standard cron cannot express "last day of month", so the window covers 28-31 and a short month simply takes extra readings. Those hours stay clear of both the UTC month rollover and every other connector's slot.

## Validation

```bash
./src/ingestion/tools/declarative-connector/source.sh validate-strict ai/claude-team
./src/ingestion/tools/declarative-connector/source.sh validate        ai/claude-team
```

## Related

- `claude-team` covers the claude.ai web UI side (Team plan roster + Code metrics for web-UI users).
- `claude-enterprise` — Anthropic Enterprise Analytics API for DAU/WAU/MAU summaries and engagement analytics.
