# Metric passports

Generated from `registry.yaml` by `analytics passports`. Do not edit by hand —
regenerate and commit. A drift test (`metric_definitions::passport`) fails when
this file and the registry disagree.

`median(x)` is the textbook median: on an even sample the two middle values are
averaged, so the answer need not be a value any observation took. A percentile
is an order statistic instead, and always answers with one that did.

## ci.runs — CI runs

- Source: ci (ci_metric_observations)
- Reads: runs
- Formula: sum(runs)
- Shape: integer, higher_is_better
- Notes: Every CI pipeline run that finished, whatever its trigger or its result, dated by the day the run started. A run still in progress does not count until it finishes. A run that waits for a manual approval can count. A GitLab run that was cancelled or skipped before it started does not count. History starts at the start date in the connector configuration, and the first read of GitHub runs goes back at most 90 days.

## ci.gate_pass_rate — Gate pass rate

- Source: ci (ci_metric_observations)
- Reads: gate_passed, gate_runs
- Formula: 100 * (gate_passed / gate_runs)
- Shape: percent, higher_is_better
- Notes: Gate runs that passed, as a share of all gate runs. A gate run is a run that a push, a pull request or the merge queue started, and that passed, failed or timed out. Cancelled and skipped runs do not count. A run that waits for a manual approval does not count, but on Bitbucket a paused run counts as passed.

## ci.gate_first_try_pass_rate — First-try pass rate

- Source: ci (ci_metric_observations)
- Reads: gate_first_try_passed, gate_runs
- Formula: 100 * (gate_first_try_passed / gate_runs)
- Shape: percent, higher_is_better
- Notes: Gate runs that passed on the first attempt, as a share of all gate runs. GitLab does not report a retry as a new attempt, so for GitLab this equals the gate pass rate.

## ci.gate_retry_share — Retried gate runs

- Source: ci (ci_metric_observations)
- Reads: gate_retried, gate_runs
- Formula: 100 * (gate_retried / gate_runs)
- Shape: percent, lower_is_better
- Notes: Gate runs whose last attempt was not the first, as a share of all gate runs. A retried run counts once, at its last attempt. GitLab does not report a retry as a new attempt, so its runs never count as retried.

## ci.run_duration_min — Gate run duration

- Source: ci (ci_metric_observations)
- Reads: run_duration_min
- Formula: median(run_duration_min)
- Shape: decimal, lower_is_better, unit min
- Notes: Median wall-clock minutes from a gate run's start to its decision, over decided runs dated by the day they started. Wall clock, not billable compute. Instant failures that never really ran are excluded from durations while still counting toward rates.

## ci.run_duration_min_p90 — Gate run duration p90

- Source: ci (ci_metric_observations)
- Reads: run_duration_min
- Formula: p90(run_duration_min)
- Shape: decimal, lower_is_better, unit min
- Notes: The 90th percentile of gate run duration, in minutes. One gate run in ten takes longer.

## ci.run_duration_min_stddev — Gate run duration spread

- Source: ci (ci_metric_observations)
- Reads: run_duration_min
- Formula: stddev(run_duration_min)
- Shape: decimal, lower_is_better, unit min
- Notes: Sample standard deviation of gate run durations. A small value means that gate runs take almost the same time.

## ci.run_hours — CI hours

- Source: ci (ci_metric_observations)
- Reads: run_hours
- Formula: sum(run_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: The time that finished runs took, cancelled runs included, whatever the trigger. Jobs that run in parallel count as the elapsed time of the run, not as their sum, so this is not the billed compute time. For a retried run, only the last attempt counts. Filter by outcome to see the hours of failed runs.

## ci.runs_matched_commit — Runs matching a collected commit

- Source: ci (ci_metric_observations)
- Reads: runs_matched_commit
- Formula: sum(runs_matched_commit)
- Shape: integer, higher_is_better
- Notes: The CI runs whose head commit is among the collected git commits. A pull request run can use a temporary merge commit or a fork commit that Insight does not collect. Compare this with CI runs to see how many runs an analysis can link to a commit.

## ci.commits_observed — Commits collected

- Source: ci (ci_metric_observations)
- Reads: commits_observed
- Formula: sum(commits_observed)
- Shape: integer, neutral
- Notes: All collected commits, merge commits included, dated at their commit time. To see how many CI runs have a collected commit, compare CI runs with Runs matching a collected commit.

## ci.deployments — Deployments

- Source: ci (ci_metric_observations)
- Reads: deployments
- Formula: sum(deployments)
- Shape: integer, higher_is_better
- Notes: Every deployment created in the period, dated by its creation. The outcome is the latest status of the deployment, and a deployment without a status is pending. On GitHub a newer deployment can change an older one to inactive, so include inactive when you count successful deployments.

## ai.accepted_lines — AI-added lines

- Source: ai_usage (ai_metric_observations)
- Reads: accepted_lines
- Formula: sum(accepted_lines)
- Shape: integer, higher_is_better, unit lines
- Notes: Lines from Cursor, Claude Code and Codex, as each vendor counts them. Codex does not report acceptance, so its number is all the lines it added.

## ai.removed_lines — AI-removed lines

- Source: ai_usage (ai_metric_observations)
- Reads: removed_lines
- Formula: sum(removed_lines)
- Shape: integer, higher_is_better, unit lines
- Notes: Only Cursor and Claude Code on the Enterprise plan report this number. Claude Code on the Team plan and Codex contribute no value.

## ai.active_days — AI active days

- Source: ai_usage (ai_metric_observations)
- Reads: active_day
- Formula: sum(active_day)
- Shape: integer, higher_is_better, unit days
- Notes: Distinct days with person-attributed AI activity across dev and assistant tools.

## ai.cost — AI potential cost

- Source: ai_usage (ai_metric_observations)
- Reads: cost_usd
- Formula: sum(cost_usd)
- Shape: currency, lower_is_better
- Notes: The cost of the usage as if the vendor billed all of it by use. It includes usage that the seat already covers and leaves out seat fees, so it is not the invoiced amount. Only Cursor and Claude Code on the Team plan report a cost per person. Do not add it to AI extra cost: for Claude Code, the two can cover the same usage.

## ai.seat_cost — AI seat cost

- Source: ai_cost (ai_cost_metric_observations)
- Reads: seat_cost_usd
- Formula: sum(seat_cost_usd)
- Shape: currency, lower_is_better
- Notes: The price of one seat for a billing month, before any extra usage. Insight reads seat prices only from Claude Team invoices. It is dated at the first day of the month, so a period without that day shows no value. A seat shows no value when it has no spending ceiling, or when the invoice has several prices and none is for its tier.

## ai.extra_usage_cost — AI extra cost

- Source: ai_cost (ai_cost_metric_observations)
- Reads: extra_usage_usd
- Formula: sum(extra_usage_usd)
- Shape: currency, lower_is_better
- Notes: For Claude, the amount the vendor billed after the included usage ran out, exact as of the last reading of the month. For Codex, an estimate from the credits used and the price in the Insight configuration. It is dated at the first day of the month, so a period without that day shows no value. Do not add it to AI potential cost.

## ai.daily_approximate_extra_usage_cost — AI extra cost, spread by day

- Source: ai_cost (ai_cost_metric_observations)
- Reads: daily_extra_usage_usd
- Formula: sum(daily_extra_usage_usd)
- Shape: currency, lower_is_better
- Notes: Claude reports only a month-to-date total, so a day is the increase since the last reading and can cover several days. Codex reports each day, and its cost is an estimate from the credits used. The days of a month add up to AI extra cost for that month. A day without a reading shows no value.

## ai.extra_usage_utilisation — Extra-usage ceiling used

- Source: ai_cost (ai_cost_metric_observations)
- Reads: extra_usage_usd, extra_usage_limit_usd
- Formula: 100 * (extra_usage_usd / extra_usage_limit_usd)
- Shape: percent, lower_is_better
- Notes: At 100% the vendor stops the seat. The value can go above 100% when one charge crosses the ceiling, or when the ceiling was lowered. A person without any ceiling shows no value, not zero. When a person has a ceiling on one seat, the extra usage of the other seats counts too, Codex included. It is dated at the first day of the month, so a period without that day shows no value.

## ai.accepted_edit_actions — Accepted AI edits

- Source: ai_usage (ai_metric_observations)
- Reads: accepted_edit_actions
- Formula: sum(accepted_edit_actions)
- Shape: integer, higher_is_better, unit actions
- Notes: Accepted Cursor Tab completions, and accepted tool actions in Claude Code on the Enterprise plan. Claude Code on the Team plan and Codex do not report this number, so they contribute no value.

## ai.tool_acceptance_rate — AI tool acceptance

- Source: ai_usage (ai_metric_observations)
- Reads: accepted_edit_actions, tool_use_offered
- Formula: 100 * (accepted_edit_actions / tool_use_offered)
- Shape: percent, higher_is_better
- Notes: Accepted suggestions divided by offered suggestions, for Cursor Tab completions and for tool actions in Claude Code on the Enterprise plan. Claude Code on the Team plan and Codex do not report these numbers, so they contribute no value.

## ai.assistant_messages — AI assistant messages

- Source: ai_usage (ai_metric_observations)
- Reads: assistant_messages
- Formula: sum(assistant_messages)
- Shape: integer, higher_is_better, unit messages
- Notes: Messages in ChatGPT and in Claude chat, Cowork, Excel and PowerPoint, as each vendor counts them. Only the Claude Enterprise plan reports Excel and PowerPoint. Messages in coding tools do not count.

## ai.assistant_actions — AI assistant actions

- Source: ai_usage (ai_metric_observations)
- Reads: assistant_actions
- Formula: sum(assistant_actions)
- Shape: integer, higher_is_better, unit actions
- Notes: Only Claude Cowork on the Enterprise plan reports actions. The other AI assistants contribute no value.

## ai.dev_conversations — AI coding sessions

- Source: ai_usage (ai_metric_observations)
- Reads: dev_conversations
- Formula: sum(dev_conversations)
- Shape: integer, higher_is_better, unit sessions
- Notes: Sessions or threads per day, as each vendor counts them. A Codex thread that continues on another day can count again. Messages in a session do not count. Cursor does not report sessions, so it contributes no value.

## ai.chat_assistant_conversations — AI chat conversations

- Source: ai_usage (ai_metric_observations)
- Reads: chat_assistant_conversations
- Formula: sum(chat_assistant_conversations)
- Shape: integer, higher_is_better, unit conversations
- Notes: Conversations in Claude chat, as the vendor counts them. ChatGPT reports messages but not conversations, so it contributes no value.

## ai.prs_with_assistant — PRs with AI assistance

- Source: ai_usage (ai_metric_observations)
- Reads: prs_with_assistant
- Formula: sum(prs_with_assistant)
- Shape: integer, higher_is_better, unit PRs
- Notes: Pull requests where Claude Code was active at least once, as Anthropic attributes them. Only the Claude Team plan reports this number, and it needs the Claude GitHub app. An organization without that app shows 0, not an empty value. The number does not show how much of the change Claude Code wrote.

## ai.prs_total — PRs seen by the AI vendor

- Source: ai_usage (ai_metric_observations)
- Reads: prs_total
- Formula: sum(prs_total)
- Shape: integer, neutral, unit PRs
- Notes: Use it only together with PRs with AI assistance, as the total for that number. Anthropic counts it over its own period and only through the Claude GitHub app, so it can differ from the git metrics. An organization without that app shows 0.

## git.commits — Commits, any branch

- Source: git (git_metric_observations)
- Reads: commit_count
- Formula: sum(commit_count)
- Shape: integer, higher_is_better, unit commits
- Notes: Different commits on any branch across the connected git sources. Merge commits do not count. A squash commit, a rebased copy or a cherry-pick does not count when Insight already has all the original commits. On GitLab a squash commit still counts when GitLab also makes a merge commit.

## git.default_branch_commits — Commits

- Source: git (git_metric_observations)
- Reads: default_commit_count
- Formula: sum(default_commit_count)
- Shape: integer, higher_is_better, unit commits
- Notes: A commit joins this metric when its branch merges, so the number for a past period can rise. Dated by the commit, not by the merge. Merge commits do not count. After a squash merge the original branch commits count, not the squash commit. The squash commit counts too when Insight does not have all the original commits, or when GitLab also makes a merge commit. A rebased copy or a cherry-pick of a collected commit does not count.

## git.non_default_branch_commits — Commits, other branches

- Source: git (git_metric_observations)
- Reads: non_default_commit_count
- Formula: sum(non_default_commit_count)
- Shape: integer, neutral, unit commits
- Notes: Work in progress, or abandoned work. A commit leaves this metric when its branch merges, so the number for a past period can fall. Dated by the commit, not by the merge. A commit counts here when its source does not report the branch. Merge commits do not count. A squash commit, a rebased copy or a cherry-pick does not count when Insight already has all the original commits. On GitLab a squash commit still counts when GitLab also makes a merge commit.

## git.code_lines — Code lines, any branch

- Source: git (git_metric_observations)
- Reads: code_lines_added
- Formula: sum(code_lines_added)
- Shape: integer, higher_is_better, unit lines
- Notes: Lines added to files classified as code — tests, configuration, and documentation excluded. A commit whose diff was never collected has no classification, so its commit-level size stays out. Each change counts once: when the same change content appears in more than one commit, the lines belong to the first such commit.

## git.default_branch_code_lines — Code lines

- Source: git (git_metric_observations)
- Reads: default_code_lines_added
- Formula: sum(default_code_lines_added)
- Shape: integer, higher_is_better, unit lines
- Notes: Code lines whose commit is reachable from the repository's default branch, or was carried onto it by a merged pull request. Lines follow their commit, so this rises as work merges. Dated by the commit, not by the merge. Tests, configuration and documentation excluded.

## git.non_default_branch_code_lines — Code lines, other branches

- Source: git (git_metric_observations)
- Reads: non_default_code_lines_added
- Formula: sum(non_default_code_lines_added)
- Shape: integer, neutral, unit lines
- Notes: Code lines whose commit has not reached the repository's default branch — work in flight, or abandoned. Lines follow their commit, so this falls as work merges. Dated by the commit, not by the merge. Tests, configuration and documentation excluded.

## git.lines_added — Lines added, any branch

- Source: git (git_metric_observations)
- Reads: lines_added
- Formula: sum(lines_added)
- Shape: integer, higher_is_better, unit lines
- Notes: Includes data files, documentation, configuration, third-party code and generated code. For code only, use Code lines, any branch. A commit whose diff was never collected counts with its total size, in the category Unknown. Each change counts once: when more than one commit holds the same change, the lines belong to the first commit.

## git.default_branch_lines_added — Lines added

- Source: git (git_metric_observations)
- Reads: default_lines_added
- Formula: sum(default_lines_added)
- Shape: integer, higher_is_better, unit lines
- Notes: Includes data files, documentation, configuration, third-party code and generated code. For code only, use Code lines. The lines follow their commit and join this metric when its branch merges, so the number for a past period can rise. Dated by the commit, not by the merge. A commit whose diff was never collected counts with its total size, in the category Unknown. Each change counts once: when more than one commit holds the same change, the lines belong to the first commit.

## git.non_default_branch_lines_added — Lines added, other branches

- Source: git (git_metric_observations)
- Reads: non_default_lines_added
- Formula: sum(non_default_lines_added)
- Shape: integer, neutral, unit lines
- Notes: Includes data files, documentation, configuration, third-party code and generated code. For code only, use Code lines, other branches. The lines follow their commit and leave this metric when its branch merges, so the number for a past period can fall. Dated by the commit, not by the merge. A commit whose diff was never collected counts with its total size, in the category Unknown. Each change counts once: when more than one commit holds the same change, the lines belong to the first commit.

## git.test_change_share — Test change share

- Source: git (git_metric_observations)
- Reads: test_lines_added, test_and_code_lines_added
- Formula: 100 * (test_lines_added / test_and_code_lines_added)
- Shape: percent, neutral
- Notes: Lines added to test files divided by lines added to code and test files. Documentation, configuration, and generated files do not affect the percentage. A result near zero can identify changes where tests are not evolving with implementation, but expected levels vary by repository and change type.

## git.lines_removed — Lines removed, any branch

- Source: git (git_metric_observations)
- Reads: lines_removed
- Formula: sum(lines_removed)
- Shape: integer, neutral, unit lines
- Notes: Includes data files, documentation, configuration, third-party code and generated code. A commit whose diff was never collected counts with its total size, in the category Unknown. Each change counts once: when more than one commit holds the same change, the lines belong to the first commit.

## git.default_branch_lines_removed — Lines removed

- Source: git (git_metric_observations)
- Reads: default_lines_removed
- Formula: sum(default_lines_removed)
- Shape: integer, neutral, unit lines
- Notes: Includes data files, documentation, configuration, third-party code and generated code. The lines follow their commit and join this metric when its branch merges, so the number for a past period can rise. Dated by the commit, not by the merge. A commit whose diff was never collected counts with its total size, in the category Unknown. Each change counts once: when more than one commit holds the same change, the lines belong to the first commit.

## git.non_default_branch_lines_removed — Lines removed, other branches

- Source: git (git_metric_observations)
- Reads: non_default_lines_removed
- Formula: sum(non_default_lines_removed)
- Shape: integer, neutral, unit lines
- Notes: Includes data files, documentation, configuration, third-party code and generated code. The lines follow their commit and leave this metric when its branch merges, so the number for a past period can fall. Dated by the commit, not by the merge. A commit whose diff was never collected counts with its total size, in the category Unknown. Each change counts once: when more than one commit holds the same change, the lines belong to the first commit.

## git.prs_created — PRs opened, any branch

- Source: git (git_metric_observations)
- Reads: pr_created
- Formula: sum(pr_created)
- Shape: integer, higher_is_better, unit PRs
- Notes: Pull requests opened into any branch, dated by creation.

## git.default_branch_prs_created — PRs opened

- Source: git (git_metric_observations)
- Reads: default_pr_created
- Formula: sum(default_pr_created)
- Shape: integer, higher_is_better, unit PRs
- Notes: Pull requests that the person opened against the default branch, dated by the day they were opened. A later merge does not change this number.

## git.non_default_branch_prs_created — PRs opened, other branches

- Source: git (git_metric_observations)
- Reads: non_default_pr_created
- Formula: sum(non_default_pr_created)
- Shape: integer, neutral, unit PRs
- Notes: Pull requests that the person opened against another branch, for example a release branch or a feature branch. Dated by the day they were opened. A request counts here when its source does not report the target branch.

## git.prs_merged — PRs merged, any branch

- Source: git (git_metric_observations)
- Reads: pr_merged
- Formula: sum(pr_merged)
- Shape: integer, higher_is_better, unit PRs
- Notes: Pull requests of the person that merged into any branch, dated by the merge in UTC. A request counts in the period it merged, so its commits can be older. The branch split shows the target branch of the request.

## git.default_branch_prs_merged — PRs merged

- Source: git (git_metric_observations)
- Reads: default_pr_merged
- Formula: sum(default_pr_merged)
- Shape: integer, higher_is_better, unit PRs
- Notes: Pull requests of the person that merged into the default branch, dated by the merge. After the merge, the commits and lines of the request count in the default-branch metrics. A request counts in the period it merged, so its commits can be older.

## git.non_default_branch_prs_merged — PRs merged, other branches

- Source: git (git_metric_observations)
- Reads: non_default_pr_merged
- Formula: sum(non_default_pr_merged)
- Shape: integer, neutral, unit PRs
- Notes: Pull requests of the person that merged into another branch, for example a release branch, dated by the merge. This merge does not put their commits on the default branch. A request counts here when its source does not report the target branch. A request counts in the period it merged, so its commits can be older.

## git.merge_rate — PR merge rate, any branch

- Source: git (git_metric_observations)
- Reads: pr_created_merged, pr_created
- Formula: 100 * (pr_created_merged / pr_created)
- Shape: percent, higher_is_better
- Notes: Of the pull requests created into any branch in the period, the share that have merged. Requests opened near the end of the period may not have merged yet, which lowers the rate at period edges.

## git.default_branch_merge_rate — PR merge rate

- Source: git (git_metric_observations)
- Reads: default_pr_created_merged, default_pr_created
- Formula: 100 * (default_pr_created_merged / default_pr_created)
- Shape: percent, higher_is_better
- Notes: Of the pull requests created into the default branch in the period, the share that have merged. Requests opened near the end of the period may not have merged yet, which lowers the rate at period edges.

## git.pr_abandonment_rate — PR abandonment rate

- Source: git (git_metric_observations)
- Reads: pr_abandoned, pr_created
- Formula: 100 * (pr_abandoned / pr_created)
- Shape: percent, lower_is_better
- Notes: Of pull requests created in the period, the share now closed without merging. Open requests are not abandoned. Requests created near the period end can still change outcome later.

## git.review_coverage — Review coverage

- Source: git (git_metric_observations)
- Reads: pr_reviewed, pr_created
- Formula: 100 * (pr_reviewed / pr_created)
- Shape: percent, higher_is_better
- Notes: Of the pull requests opened in the period, the share that at least one person reviewed. On GitHub each submitted review counts. On GitLab only an approval or a request for changes counts. On Bitbucket any action of an assigned reviewer counts, a comment included, but Insight knows only the last one. A review by the author or by a bot counts too. A reviewer who is assigned but does not act does not count.

## git.reviewers_per_pr — Reviewers per PR

- Source: git (git_metric_observations)
- Reads: pr_reviewer_count, pr_created
- Formula: pr_reviewer_count / pr_created
- Shape: decimal, neutral
- Notes: Different reviewers per pull request, averaged over the pull requests opened in the period. On GitHub each submitted review counts. On GitLab only an approval or a request for changes counts. On Bitbucket any action of an assigned reviewer counts, a comment included, but Insight knows only the last one. A review by the author or by a bot counts too. A pull request without a review counts as zero, so read this with review coverage.

## git.multi_reviewer_rate — Multi-reviewer rate

- Source: git (git_metric_observations)
- Reads: pr_multi_reviewed, pr_reviewed
- Formula: 100 * (pr_multi_reviewed / pr_reviewed)
- Shape: percent, neutral
- Notes: Of the pull requests with at least one review, the share that two or more people reviewed. On GitHub each submitted review counts. On GitLab only an approval or a request for changes counts. On Bitbucket any action of an assigned reviewer counts, a comment included, but Insight knows only the last one. A review by the author or by a bot counts too. A pull request without a review does not count.

## git.merges_without_approval_rate — Merges without approval

- Source: git (git_metric_observations)
- Reads: pr_merged_without_approval, pr_merged
- Formula: 100 * (pr_merged_without_approval / pr_merged)
- Shape: percent, lower_is_better
- Notes: Of pull requests merged in the period, the share with no approval reported by the connected source. This can reveal missing approval gates, but source configuration and incomplete review history can also affect it.

## git.active_days — Active commit days, any branch

- Source: git (git_metric_observations)
- Reads: commit_day
- Formula: distinct_count(commit_day)
- Shape: integer, neutral, unit days
- Notes: Each calendar day counts once, also when the person has commits in more than one repository. Merge commits do not count. A squash commit, a rebased copy or a cherry-pick does not count when Insight already has all the original commits. On GitLab a squash commit still counts when GitLab also makes a merge commit.

## git.default_branch_active_days — Active commit days

- Source: git (git_metric_observations)
- Reads: default_commit_day
- Formula: distinct_count(default_commit_day)
- Shape: integer, neutral, unit days
- Notes: Each calendar day counts once, also when the person has commits in more than one repository. A day joins this metric when the branch of the commit merges, so the number for a past period can rise. Merge commits do not count. A squash commit, a rebased copy or a cherry-pick does not count when Insight already has all the original commits. On GitLab a squash commit still counts when GitLab also makes a merge commit.

## git.commits_per_active_day — Commits per active day, any branch

- Source: git (git_metric_observations)
- Reads: commit_count, commit_day
- Formula: commit_count / distinct_count(commit_day)
- Shape: decimal, higher_is_better
- Notes: Commits on any branch divided by the number of days with at least one commit.

## git.default_branch_commits_per_active_day — Commits per active day

- Source: git (git_metric_observations)
- Reads: default_commit_count, default_commit_day
- Formula: default_commit_count / distinct_count(default_commit_day)
- Shape: decimal, higher_is_better
- Notes: Commits that reached the default branch, divided by the number of days with at least one such commit. A commit joins when its branch lands, so a past period's figure rises as work merges.

## git.commit_size — Commit size

- Source: git (git_metric_observations)
- Reads: commit_change_size
- Formula: median(commit_change_size)
- Shape: integer, lower_is_better, unit lines
- Notes: Median diff size of authored commits (lines added plus removed), counting only content a commit is the first to introduce — a commit that repeats content already in the repository has a size of zero. Smaller commits are easier to review.

## git.pr_size — PR size

- Source: git (git_metric_observations)
- Reads: pr_change_size
- Formula: median(pr_change_size)
- Shape: integer, lower_is_better, unit lines
- Notes: Lines added plus lines removed, for all pull requests opened in the period (UTC), merged or not. Smaller requests are easier to review. A request that only renames files counts as zero lines. A source that does not report line counts contributes no value.

## git.pr_commits — Commits per PR

- Source: git (git_metric_observations)
- Reads: pr_commit_count
- Formula: median(pr_commit_count)
- Shape: decimal, neutral, unit commits
- Notes: Median count of commits linked to authored pull requests, over requests merged in the period. A merged request whose commits the source does not link contributes no value.

## git.pr_cycle_time_h — PR cycle time

- Source: git (git_metric_observations)
- Reads: pr_cycle_hours
- Formula: median(pr_cycle_hours)
- Shape: decimal, neutral, unit h
- Notes: Clock time from the opening of a pull request to its merge, for requests merged in the period (UTC). Nights and weekends count. It includes the wait for a review, a build and the merge, so it does not measure the person who opened the request. A source that does not report a merge time contributes no value.

## git.pr_cycle_time_p75_h — PR cycle time (p75)

- Source: git (git_metric_observations)
- Reads: pr_cycle_hours
- Formula: p75(pr_cycle_hours)
- Shape: decimal, neutral, unit h
- Notes: The 75th percentile of the clock time from open to merge, for pull requests merged in the period (UTC). Nights and weekends count. It does not measure the person who opened the request.

## git.first_review_time_h — Time to first review

- Source: git (git_metric_observations)
- Reads: pr_first_review_hours
- Formula: median(pr_first_review_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Hours from the opening of a pull request to its first review, for first reviews in the period. On GitHub each submitted review counts. On GitLab only an approval or a request for changes counts. On Bitbucket any action of an assigned reviewer counts, a comment included, but Insight knows only the last one. A review by the author or by a bot counts too. A pull request without a review does not count. A source that does not report review times contributes no value.

## git.first_review_time_p75_h — Time to first review (p75)

- Source: git (git_metric_observations)
- Reads: pr_first_review_hours
- Formula: p75(pr_first_review_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: The 75th percentile of hours from the opening of a pull request to its first review, for first reviews in the period. On GitHub each submitted review counts. On GitLab only an approval or a request for changes counts. On Bitbucket any action of an assigned reviewer counts, a comment included, but Insight knows only the last one. A review by the author or by a bot counts too. A pull request without a review does not count. A source that does not report review times contributes no value.

## git.review_wait_share — Review wait share

- Source: git (git_metric_observations)
- Reads: pr_review_wait_share
- Formula: median(pr_review_wait_share)
- Shape: percent, lower_is_better
- Notes: Median percentage, for pull requests merged in the period. On GitHub each submitted review counts. On GitLab only an approval or a request for changes counts. On Bitbucket any action of an assigned reviewer counts, a comment included, but Insight knows only the last one. A review by the author or by a bot counts too. A pull request without a review does not count. A source that does not report review times contributes no value. A high value means that the wait for the first review takes most of the time.

## git.review_to_merge_time_h — Review-to-merge time

- Source: git (git_metric_observations)
- Reads: pr_review_to_merge_hours
- Formula: median(pr_review_to_merge_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Hours from the first review to the merge, for pull requests merged in the period. On GitHub each submitted review counts. On GitLab only an approval or a request for changes counts. On Bitbucket any action of an assigned reviewer counts, a comment included, but Insight knows only the last one. A review by the author or by a bot counts too. A pull request without a review does not count. A source that does not report review times contributes no value. Compare it with time to first review to see if the delay is before or after the review starts.

## git.approval_to_merge_time_h — Approval-to-merge time

- Source: git (git_metric_observations)
- Reads: pr_approval_to_merge_hours
- Formula: median(pr_approval_to_merge_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Hours from the latest approval to the merge, for pull requests merged in the period. A high value means that approved pull requests wait for the merge. A pull request without an approval does not count. A source that does not report approval times contributes no value.

## git.reviews_performed — Reviews performed

- Source: git (git_metric_observations)
- Reads: review_submitted
- Formula: sum(review_submitted)
- Shape: integer, higher_is_better, unit reviews
- Notes: Every review the person submitted, dated by the day of the review. On GitHub each submitted review counts. On GitLab and Bitbucket only an approval or a request for changes counts, and a comment does not. On GitLab a withdrawn approval counts as one more review. Reviews on the person's own pull requests count too.

## git.pr_comments — PR comments

- Source: git (git_metric_observations)
- Reads: pr_comment
- Formula: sum(pr_comment)
- Shape: integer, neutral, unit comments
- Notes: Comments the person wrote on pull requests — conversation and inline review comments alike — dated by posting. The comment target dimension splits comments on the person's own requests from comments on other people's; a comment whose request author cannot be determined counts under others, so the two halves always add up to the total.

## git.pr_comments_on_others — PR comments on others' PRs

- Source: git (git_metric_observations)
- Reads: pr_comment_on_others
- Formula: sum(pr_comment_on_others)
- Shape: integer, neutral, unit comments
- Notes: Comments the person wrote on pull requests that other people opened — conversation and inline review comments alike — dated by posting. A comment whose request author cannot be determined counts here, so the value equals the others half of PR comments.

## collab.messages_sent — Chat messages sent

- Source: collab (collab_metric_observations)
- Reads: total_chat_messages
- Formula: sum(total_chat_messages)
- Shape: integer, neutral, unit messages
- Notes: Chat messages a person sent across messaging tools. Counts are not directly comparable between tools: Slack includes thread replies, and Microsoft Teams combines private-chat and channel messages.

## collab.channel_posts — Channel messages

- Source: collab (collab_metric_observations)
- Reads: channel_posts
- Formula: sum(channel_posts)
- Shape: integer, neutral, unit messages
- Notes: Posts and thread replies in shared channels. Zulip reports only one total for all messages, so it contributes no value here. Its messages count in Chat messages sent.

## collab.dm_ratio — Private chat share

- Source: collab (collab_metric_observations)
- Reads: direct_and_group_messages, split_chat_messages
- Formula: 100 * (direct_and_group_messages / split_chat_messages)
- Shape: percent, neutral
- Notes: Private-chat messages divided by all chat messages. Private chat is one-to-one and group chats in Microsoft Teams, and everything outside channels in Slack, so it is not limited to one-to-one conversations. Counted only in tools that tell private chat and channels apart; messages from tools without that split, such as Zulip, are left out, and a person with only those tools has no value. A lower share means more communication happens in open channels.

## collab.msgs_per_active_day — Chat messages per active day

- Source: collab (collab_metric_observations)
- Reads: total_chat_messages, chat_active_day
- Formula: total_chat_messages / distinct_count(chat_active_day)
- Shape: decimal, neutral, unit messages/day
- Notes: Chat messages sent divided by the distinct days with chat messages in any tool, so a day spent in two tools counts once.

## collab.chat_active_days — Chat active days

- Source: collab (collab_metric_observations)
- Reads: chat_active_day
- Formula: distinct_count(chat_active_day)
- Shape: integer, neutral, unit days
- Notes: Distinct days on which a person sent at least one chat message in any tool, so a day spent in two tools counts once. Email, meetings and files do not count; Active days counts those too.

## collab.active_days — Active days

- Source: collab (collab_metric_observations)
- Reads: active_day
- Formula: distinct_count(active_day)
- Shape: integer, higher_is_better, unit days
- Notes: Days on which the person sent a message or an email, opened, edited or shared a file, or attended a meeting or a call. One action is enough. Received and read email does not count.

## collab.emails_sent — Emails sent

- Source: collab (collab_metric_observations)
- Reads: emails_sent
- Formula: sum(emails_sent)
- Shape: integer, neutral, unit emails
- Notes: Emails a person sent. Replies and forwards count; a message to several recipients counts once.

## collab.emails_received — Emails received

- Source: collab (collab_metric_observations)
- Reads: emails_received
- Formula: sum(emails_received)
- Shape: integer, neutral, unit emails
- Notes: Includes mailing lists and automated notifications, so it shows the size of the inbox and not the work. Do not compare it with Email read events.

## collab.emails_read — Email read events

- Source: collab (collab_metric_observations)
- Reads: emails_read
- Formula: sum(emails_read)
- Shape: integer, neutral, unit events
- Notes: Counts every time a message is marked read, as Exchange reports it: reopening a message or marking a whole folder read counts each message again. Not the number of distinct emails read, so it can exceed emails received.

## collab.files_engaged — Files viewed or edited

- Source: collab (collab_metric_observations)
- Reads: files_engaged
- Formula: sum(files_engaged)
- Shape: integer, neutral, unit files
- Notes: Files a person viewed, edited, uploaded or downloaded in OneDrive and SharePoint, counted once per file per day and summed over the period. A bulk upload or download counts every file, so one such day can outweigh weeks of ordinary work. Files the OneDrive sync client syncs are reported separately and do not count.

## collab.files_shared_internal — Files shared, internal

- Source: collab (collab_metric_observations)
- Reads: files_shared_internal
- Formula: sum(files_shared_internal)
- Shape: integer, neutral, unit files
- Notes: Files a person shared with people inside the organization, counted once per file per day and summed over the period, so a file shared on several days counts once for each of those days. A share with a group counts as inside even when the group has outside members.

## collab.files_shared_external — Files shared, external

- Source: collab (collab_metric_observations)
- Reads: files_shared_external
- Formula: sum(files_shared_external)
- Shape: integer, neutral, unit files
- Notes: Files a person shared with people outside the organization, counted once per file per day and summed over the period, so a file shared on several days counts once for each of those days.

## collab.files_shared — Files shared

- Source: collab (collab_metric_observations)
- Reads: files_shared
- Formula: sum(files_shared)
- Shape: integer, neutral, unit files
- Notes: Files a person shared with recipients inside or outside the organization, counted once per file per day in each scope and summed over the period, so a file shared on several days counts once for each of those days. A file shared both inside and outside on the same day counts twice, once in each scope, and a share with a group counts as inside even when the group has outside members.

## collab.meeting_hours — Meeting hours

- Source: collab (collab_metric_observations)
- Reads: meeting_hours
- Formula: sum(meeting_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Hours spent in meetings and calls; Microsoft Teams includes one-to-one calls. Microsoft Teams reports audio, video and screen-share time only as daily totals, so a Teams day counts the longest of the three, an estimate rather than exact meeting time. Zoom time counts only while someone else was in the meeting, so a room left open or a pause with nobody else adds nothing.

## collab.calendar_meeting_hours — Calendar Meeting Hours

- Source: collab (collab_metric_observations)
- Reads: calendar_meeting_hours
- Formula: sum(calendar_meeting_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Hours a person's calendar is taken up by meetings, whether or not they joined, counted on UTC days. A meeting is one they accepted, or organized with someone else invited, and that shows them as busy; tentative and unanswered invitations, cancelled and all-day events, and events longer than eight hours are left out, and overlapping meetings count once. Ad-hoc calls that were never on the calendar do not appear here; Meeting Hours counts time actually spent in calls. Stays empty until reading calendars is switched on for Microsoft 365.

## collab.meetings_count — Meetings

- Source: collab (collab_metric_observations)
- Reads: meetings_attended
- Formula: sum(meetings_attended)
- Shape: integer, lower_is_better, unit meetings
- Notes: Distinct meetings a person attended across meeting tools. Microsoft Teams one-to-one calls count as meetings, as two-person Zoom meetings do. The kind breakdown tells Teams scheduled meetings, Teams ad hoc meetings (Meet Now from a chat) and Teams calls apart; Zoom reports no such split, so Zoom meetings are one kind.

## collab.meeting_free_days — Meeting-free days

- Source: collab (collab_metric_observations)
- Reads: meeting_free_day
- Formula: sum(meeting_free_day)
- Shape: integer, higher_is_better, unit days
- Notes: Days with a message, an email or file work, but no time in meetings or calls. Weekend days count. A person whom no meeting tool reports has no value.

## collab.focus_time_pct — Time outside meetings

- Source: collab (collab_metric_observations)
- Reads: workday_meeting_hours, working_hours
- Formula: 100 * (workday_meeting_hours / working_hours) -> -1*x + 100, clamped to [0, 100]
- Shape: percent, higher_is_better
- Notes: Share of the workday not spent in meetings or calls, over the days a person was active: 100 minus meeting hours as a share of scheduled working hours. Meeting time counts up to the working hours of the day and address it was recorded under. Scheduled hours default to a nominal eight-hour day where an HR source does not provide them. Only addresses some meeting source reports on count, so a person no meeting tool knows has no value.

## collab.meetings_organized — Meetings organized

- Source: collab (collab_metric_observations)
- Reads: meetings_organized
- Formula: sum(meetings_organized)
- Shape: integer, neutral, unit meetings
- Notes: Meetings a person organized in Microsoft Teams or Zoom. A Zoom meeting counts for its host on the day it started, and only if someone besides the host attended.

## tasks.closed — Issues closed

- Source: task (task_metric_observations)
- Reads: tasks_closed
- Formula: sum(tasks_closed)
- Shape: integer, higher_is_better, unit issues
- Notes: Issues that are closed now and whose last close is in the period. Each issue counts for its current assignee, whoever closed it. Bugs, duplicates and won't-fix issues are included, and bugs are listed separately by type. An issue without an assignee counts for no person.

## tasks.bugs_fixed — Bugs closed

- Source: task (task_metric_observations)
- Reads: bugs_fixed
- Formula: sum(bugs_fixed)
- Shape: integer, higher_is_better, unit issues
- Notes: Part of issues closed, limited to issues of a bug type. Each issue counts for its current assignee, whoever closed it. Bugs closed as duplicate or won't-fix count too.

## tasks.closed_task — Tasks closed

- Source: task (task_metric_observations)
- Reads: closed_task
- Formula: sum(closed_task)
- Shape: integer, higher_is_better, unit issues
- Notes: Part of issues closed, limited to issues whose type is mapped to task. Each issue counts for its current assignee, whoever closed it. An issue with an unmapped type counts here only when task is the configured default type.

## tasks.closed_unknown — Unclassified issues closed

- Source: task (task_metric_observations)
- Reads: closed_unknown_type
- Formula: sum(closed_unknown_type)
- Shape: integer, lower_is_better, unit issues
- Notes: These issues count in issues closed, but not in bugs closed or tasks closed. Each issue counts for its current assignee, whoever closed it. An operator can map the type, or set a default for unmapped types.

## tasks.closed_fixed — Closed fixed

- Source: task (task_metric_observations)
- Reads: closed_fixed
- Formula: sum(closed_fixed)
- Shape: integer, higher_is_better, unit issues
- Notes: Part of issues closed, limited to issues whose resolution is mapped to fixed. Each issue counts for its current assignee, whoever closed it. An issue without a resolution does not count here. An unmapped resolution counts here only when fixed is the configured default.

## tasks.closed_duplicate — Closed duplicates

- Source: task (task_metric_observations)
- Reads: closed_duplicate
- Formula: sum(closed_duplicate)
- Shape: integer, neutral, unit issues
- Notes: Part of issues closed, limited to issues whose resolution is mapped to duplicate. Each issue counts for its current assignee, whoever closed it. An issue without a resolution does not count here. An unmapped resolution counts here only when duplicate is the configured default.

## tasks.closed_wontfix — Closed won't-fix

- Source: task (task_metric_observations)
- Reads: closed_wontfix
- Formula: sum(closed_wontfix)
- Shape: integer, neutral, unit issues
- Notes: Part of issues closed, limited to issues whose resolution is mapped to won't-fix. Each issue counts for its current assignee, whoever closed it. An issue without a resolution does not count here. An unmapped resolution counts here only when won't-fix is the configured default.

## tasks.resolution_time — Time to resolution

- Source: task (task_metric_observations)
- Reads: resolution_days
- Formula: median(resolution_days)
- Shape: decimal, lower_is_better, unit d
- Notes: Time from creation to the last close, for issues whose last close is in the period. An issue that was reopened later counts too. An issue that never closed does not count.

## tasks.pickup_time — Pickup time

- Source: task (task_metric_observations)
- Reads: pickup_days
- Formula: median(pickup_days)
- Shape: decimal, lower_is_better, unit d
- Notes: Median time from creation to the first in-progress status, for issues whose last close is in the period. An issue that was reopened later counts too. An issue that never closed, or never had an in-progress status, does not count.

## tasks.flow_efficiency — Flow efficiency

- Source: task (task_metric_observations)
- Reads: flow_dev_seconds, flow_lead_seconds
- Formula: 100 * (flow_dev_seconds / flow_lead_seconds) -> x, clamped to <= 100
- Shape: percent, higher_is_better
- Notes: Time in in-progress statuses, divided by the time from creation to the last close, for issues whose last close is in the period. An issue that was reopened later counts too. A review or test status counts when the tracker maps it to in progress. Nights and weekends count. An issue that never had an in-progress status does not count. The value stops at 100%.

## tasks.reopen_rate — Reopen rate

- Source: task (task_metric_observations)
- Reads: reopened_within_14d, close_events
- Formula: 100 * (reopened_within_14d / close_events), missing numerator = 0
- Shape: percent, lower_is_better
- Notes: An issue counts once for each time it closes. A move from a closed status to a status that is not closed, within 14 days, counts as a reopen. A move between two closed statuses does not count.

## tasks.due_date_compliance — Due date compliance

- Source: task (task_metric_observations)
- Reads: due_date_on_time, due_date_with_due
- Formula: 100 * (due_date_on_time / due_date_with_due)
- Shape: percent, higher_is_better
- Notes: Share of issues that had a due date and were closed on or before it.

## tasks.on_time_delivery — On-time delivery

- Source: task (task_metric_observations)
- Reads: due_date_on_time, tasks_closed
- Formula: 100 * (due_date_on_time / tasks_closed)
- Shape: percent, higher_is_better
- Notes: Issues closed on or before their due date, as a share of all closed issues. An issue without a due date counts as not on time. These issues do not count in Due date compliance.

## tasks.avg_slip — Average slip

- Source: task (task_metric_observations)
- Reads: slip_days_total, late_count
- Formula: slip_days_total / late_count
- Shape: decimal, lower_is_better, unit d
- Notes: Issues closed on time and issues without a due date do not count.

## tasks.estimation_accuracy — Estimation accuracy

- Source: task (task_metric_observations)
- Reads: estimation_error_pct, estimation_samples
- Formula: estimation_error_pct / estimation_samples -> -1*x + 100, clamped to [0, 100]
- Shape: percent, higher_is_better
- Notes: 100 minus the average deviation between original estimates and time spent, over days whose estimated work stayed within twice the estimate. 100 means estimates matched reality; over- and under-estimation count equally.

## tasks.logged_hours — Logged time

- Source: task (task_metric_observations)
- Reads: logged_hours
- Formula: sum(logged_hours)
- Shape: decimal, higher_is_better, unit h
- Notes: All work time logged in the tracker during the period, whatever the issue's status on the day it was logged.

## tasks.worklog_accuracy — Logged share of in-progress time

- Source: task (task_metric_observations)
- Reads: worklog_seconds, in_progress_seconds
- Formula: 100 * (worklog_seconds / in_progress_seconds) -> x, clamped to <= 100
- Shape: percent, higher_is_better
- Notes: Logged hours divided by the clock hours that the person's issues were in progress. Nights, weekends and parallel issues count in the clock hours, so a low value is normal. Time logged on a day without an issue in progress does not count. The value stops at 100%.

## tasks.bugs_ratio — Bug share

- Source: task (task_metric_observations)
- Reads: bugs_fixed, tasks_closed
- Formula: 100 * (bugs_fixed / tasks_closed)
- Shape: percent, lower_is_better
- Notes: Bug-type issues as a share of all closed issues, issues of an undetermined type included in the denominator. A share, so it cannot exceed 100%.

## tasks.stale_in_progress — Stale in progress

- Source: task (task_metric_observations)
- Reads: stale_in_progress
- Formula: sum(stale_in_progress)
- Shape: integer, lower_is_better, unit issues
- Notes: Issues that are in progress now and had no status change for more than 14 days. Each issue is dated by its last status change, so an issue that last changed before the period does not show. Comments and other edits do not count as a change.

## wiki.pages_created — Pages created

- Source: wiki (wiki_metric_observations)
- Reads: pages_created
- Formula: sum(pages_created)
- Shape: integer, higher_is_better, unit pages
- Notes: Wiki pages the person created during the period, counted on the page's creation date.

## wiki.edits — Page edits

- Source: wiki (wiki_metric_observations)
- Reads: edits
- Formula: sum(edits)
- Shape: integer, higher_is_better, unit edits
- Notes: Saves of the same page at most 30 minutes apart count as one edit, so autosaves do not raise the number. The first save of a new page counts too.

## wiki.pages_edited — Pages edited

- Source: wiki (wiki_metric_observations)
- Reads: pages_edited
- Formula: sum(pages_edited)
- Shape: integer, higher_is_better, unit pages
- Notes: A page counts once for each day on which the person edited it, so a page edited on five days counts five times.

## wiki.comments — Comments received

- Source: wiki (wiki_metric_observations)
- Reads: comments
- Formula: sum(comments)
- Shape: integer, higher_is_better, unit comments
- Notes: All comments and replies on these pages, the person's own included, dated by the day of the comment.
