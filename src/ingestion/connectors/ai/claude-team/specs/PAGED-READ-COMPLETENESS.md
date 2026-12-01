# Paged read completeness

An open problem, recorded so it can be fixed once for every stream that has it. Nothing here changes behaviour.

## The problem

Both daily per-member reads of this connector page through a sort on which members tie. The vendor offers no stable sort and no snapshot token. A member can therefore land on no page, or on two, while every request succeeds and nothing in the responses says so.

## Where it applies

- `claude_team_code_metrics`, served by the staging model `claude_team__ai_dev_usage`. It pages an offset window sorted by accepted lines, on which everyone with none ties.
- `claude_team_member_activity`, served by `claude_team__ai_assistant_usage`. It pages a one-day read sorted by active days, on which every member ties.

One other connector carries the same kind of gate: `chatgpt_team_codex_user_daily` in chatgpt-team, served by `chatgpt_team__ai_dev_usage`. It pages a leaderboard sorted by credits, on which users with equal credits tie, and judges each read against `total_users` from a separate one-row request. No other connector judges a paged read this way.

## What we do today

A read, one sync of one day, is judged whole or rejected, and a rejected read never becomes the day's state. The cost is plain: when every read of a day is rejected, the organisation shows no data from that stream for that day, for every member, not only for the one a page walk missed. The completeness check reports such a day.

## Where the two Claude Team streams now differ

- Member activity keeps every read in bronze, with the read in `unique_key`, and stores one envelope per page. A read is admitted when its pages run 1..n ending on `has_more` false, report one `total`, none is truncated, and its distinct members equal the members its pages returned. `total` alone decides nothing, so a vendor that counts accounts it does not return no longer withholds the day. A rejected read changes nothing: each member stays served from the newest admitted read that holds them, in an incremental run and in a full rebuild.
- Code metrics still judges a read against the vendor's headcount, `total_users`, read by a separate request for the first page only. It still keys a user row on day and email, so bronze keeps only the newest read of a member-day. A later rejected read therefore replaces an earlier sound one, and a staging rebuild then loses the day.

## Known residual in member activity

The page counts come from the envelope stream's walk and the member rows from the member stream's walk, two separate sets of requests. A list that changes between them usually makes the counts disagree, so the read is rejected. A change that exactly offsets a skip would pass, such as a member who becomes active between the walks while the member walk skips another.

## Directions to try later

- Bring code metrics, and the chatgpt-team leaderboard, to the per-read design member activity now uses.
- Serve a short read with a visible warning instead of withholding the whole day.
- Read a multi-page day twice in opposite sort orders and compare the two.
- Ask the vendor for a stable sort or a snapshot token.
