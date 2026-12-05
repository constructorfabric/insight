# Claude Team chat and Cowork: design

PRD: [CHAT-AND-COWORK-PRD.md](CHAT-AND-COWORK-PRD.md).

One dashboard request serves both surfaces. Both land in `class_ai_assistant_usage`, as Enterprise does. Gold does not change.

## Source

`GET /api/organizations/{claude_org_id}/analytics/activity/users` through `proxy_url`, the prefix the existing streams use.

| Parameter | Value | Reason |
|---|---|---|
| `start_date`, `end_date` | the same day | The response then covers that day only. |
| `sort`, `order` | `days_active`, `desc` | Every other accepted sort drops members whose sorted field is zero. |
| `page`, `page_size` | from 1, 100 | 100 is the maximum. |

`members[]` holds one row per member active that day: `account_uuid`, `email`, `name`, `role`, `seat_tier`, and counters for chat, Cowork, Claude Code, projects, artifacts and spend. The envelope carries `total`, the members the vendor counts as active that day, plus `total_basis`, `page`, `has_more`, `truncated` and `data_as_of`.

`total` can exceed the members the pages return, because the vendor counts accounts it does not return, such as members who have left. `artifacts_created_count` totals chat, Claude Code and Cowork.

The endpoint holds no data before 2026-01-01 and answers an earlier day with HTTP 400 `Data is only available from <date> onwards.` It answers 403 unless the session belongs to an organisation Owner or Primary Owner.

## Bronze

- `claude_team_member_activity`: one row per member per read with every field the row carries. Primary key `metric_date`, `account_uuid`, `email`, `collected_at`. `unique_key` `{tenant}-{source}-{metric_date}-{member}-{read time}`, so a later read of a day never replaces an earlier read's rows. The member is the gate's identity: `account_uuid`, else the lowercased trimmed email, so two members without a uuid keep a row each.
- `claude_team_member_activity_org`: one envelope per page per read. It walks the same pages with the same paginator, stores every envelope field and `members_returned`, the members that page returned. Primary key `metric_date`, `page`, `collected_at`. `unique_key` `{tenant}-{source}-{metric_date}-{page}-{read time}`. It stores a page that returned members or whose `total` is above zero, so a day the vendor counts and does not serve is visible. An empty day stores nothing.
- Both streams use `DatetimeBasedCursor` on `metric_date` with `step: P1D`, `lookback_window: P2D`, `min_datetime` 2026-01-01 and an `end_datetime` of yesterday (UTC). The Claude Code streams keep their own floor.
- The member stream sends `page=1` on its first request and stops when `has_more` is false, not on a short page.
- An answer whose JSON error message names the data floor reads as an empty day, so a floor the vendor moves later cannot fail a sync. It is matched after the retryable statuses and on the parsed message only, so the same words in an HTML page or a retried status do not skip a day. Any other 400 fails the read.
- A 429 is rate-limited, and 408, 409, 425, 499 and every 5xx are retried. A 401 or 404 fails with the setting to check, and any other 400 with the vendor's reason. Every other answer without a `members` list fails the read rather than reading as an empty day. A response filter cannot see the status, so every status with its own handling must be matched before that last check.

## Staging

A read is one sync, `_airbyte_meta.sync_id`, of one day on one instance. The macro `claude_team_member_activity_reads` judges each read, and `staging.claude_team__ai_assistant_usage` emits the rows of admitted reads only. A read is admitted when all of these hold:

1. Its envelope pages run from 1 with no gap, and the last one has `has_more` false. A page stored twice by a retried attempt of the same sync must agree with itself.
2. Every page reports the same `total`, which shows the list did not change during the walk.
3. No page reports `truncated`.
4. Every member row has an identity: its `account_uuid`, else its lowercased trimmed email. A row with neither cannot be told apart from a repeat, so it rejects the read.
5. The distinct members stored for the read equal the sum of `members_returned` over its pages. For a fixed list, a member an unstable sort skips comes with one it repeats, so this catches a skip without trusting `total`.

`total` minus the members a served day serves is a vendor shortfall. It no longer withholds the day; `assert_ai_assistant_usage_vendor_counts_are_served` records it.

Bronze keeps every read, and staging emits the rows of every admitted read, each versioned by its extraction time and keyed by member, day and surface. Each member is therefore served from the newest admitted read that holds that member, in an incremental run and in a full rebuild alike. A newer read that is rejected, or that has no envelope, changes nothing. The model stays in `REBUILDABLE_APPEND_MODELS`.

Residual: a member that a later sound read drops keeps the row of the earlier read, and a later admitted read that returns no one leaves the earlier rows served. Downward revisions are out of scope, as in the Enterprise model.

- `staging.claude_team__ai_assistant_usage` emits `claude_enterprise__ai_assistant_usage`'s columns in the same order, one CTE per surface.
- `tool` `claude`, `source` `claude_team`, `surface` `chat` or `cowork`.
- Chat: `chat_count` to `conversation_count`, `message_count` to `message_count`.
- Cowork: `cowork_session_count` to `session_count`, `cowork_message_count` to `message_count`. The source has no Cowork action, dispatch or skills counter, so those stay NULL.
- Raw row to `surface_metrics_json`.
- Emit a surface row only when one of its counters is above zero and the row has an email and a date.
- `class_ai_assistant_usage.sql` gains `-- depends_on: {{ ref('claude_team__ai_assistant_usage') }}`, so dbt sees the `union_by_tag` dependency.
- `silver/ai/schema.yml`: add `claude_team` to the `source` accepted values and description, and add the model to the class description's list of staging models that gate emission.
- No new column, no warehouse heal. A MINOR `descriptor.yaml` bump per ADR-0015.

## Rules

1. No accepted sort is a total order, since every member ties on a one-day read. Page by 100 and let the gate reject a read whose walk is not proven whole (#3172).
2. Judge each read, per `_airbyte_meta.sync_id`, on its own pages and rows. Never on another read's, and never on `total` alone (#3172).
3. The member and `_org` streams share one cursor definition and walk the same pages in separate requests, so their cursors agree on an empty day and when a page keeps failing for both. They part on a day whose envelope counts members the vendor does not return, and when one stream's request fails while the other's succeeds. A day that only one stream re-reads is never admitted from that re-read. Where an earlier admitted read stands, that costs only the re-read. Where none stands, as when a request failed during the day's only full read, the day stays withheld until both streams read it in one sync: the next sync does when the day is still inside both lookback windows; otherwise the completeness check reports it until a re-sync from a `start_date` before it (#4296).
4. Read up to yesterday (UTC) and re-read the revision tail through `lookback_window`. The endpoint serves member activity only through yesterday and refuses a request for today with a 400 that fails the stream, so the cursor's `end_datetime` stops at yesterday. The `ai_usage` source's `revision` in the metric registry stays at least `lookback_window` (#2682).
5. Gate emission on activity, never on seat state.
6. Bound staging increments by extraction time per instance, never by business date (#752, #4297).
7. Treat a 403 as an empty stream. A 403 leaves no read and no envelope, so the completeness check never sees it. `assert_ai_assistant_usage_stream_not_silent` flags an instance that stored no `claude_team_member_activity_org` envelope in the seven days up to its newest `claude_team_members` read, which every sync fills. An organisation where nobody was active over that window looks the same, so the check is at the warning tier and its remediation names both causes. Storing envelopes for empty days would tell them apart, but it would move the envelope cursor past days whose data has not landed yet, and a day that lands late would never get an envelope.

## Known residual

The page counts come from the envelope stream's walk and the rows from the member stream's walk. They are separate requests, and the gate compares the two. A list that changes between them usually makes the counts disagree, so the read is rejected and the next sync re-reads the day. A change that exactly offsets a skip would pass: a member who becomes active between the two walks while the member walk skips another. [PAGED-READ-COMPLETENESS.md](PAGED-READ-COMPLETENESS.md) records this and the paging problem it comes from, for every stream that has it.

## Tests

- Connector: the date floor, a refused day before it, no request for a day after yesterday (UTC), a 400 for anything else, a 200 without a member list, a transient error retried, every page stored by the envelope stream, a page that counts members it does not return, a repeated member, each read keeping its own rows, and a failure on a later page stopping both streams.
- Data-path specs: each counter lands on its surface; a read that is incomplete, truncated, moving, mismatched, unidentified or unreferenced never becomes the day's state; a vendor shortfall is admitted and recorded; a rejected re-read of the same members keeps the day through a bronze merge and a full rebuild; the newer of two admitted reads is served; a later admitted read that returns no one leaves its members served; members without a uuid are identified by email; a one-sided re-read changes nothing.
- `connector_quality` check `assert_ai_assistant_usage_read_was_complete`, tier error: reports a day with no admitted read under its newest read's verdict.
- `connector_quality` check `assert_ai_assistant_usage_vendor_counts_are_served`, tier info: records a served day whose members, across its admitted reads, fall short of the `total` in its newest admitted read. A later admitted read that returns no one is no shortfall while an earlier one still serves those members.
- `connector_quality` check `assert_ai_assistant_usage_stream_not_silent`, tier warn: flags a silent source, as in rule 7.
- All three checks read bronze, so they carry `connector_quality` and `claude-team` and run after each claude-team sync. The install-wide `data_quality` catalog may read only silver and gold.
- `test_claude_team_stream_cursors_agree.py` covers the new pair.

## Open question

How long does the vendor revise a day's counts? If longer than `lookback_window`, raise it and the `ai_usage` source's `revision`.
