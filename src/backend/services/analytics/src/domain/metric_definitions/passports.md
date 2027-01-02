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
- Notes: CI pipeline runs that finished, with any trigger and any result, dated by the day on which the run started. A retried run counts once. A GitHub run that waits for approval to start also counts, and so does a Bitbucket run that is paused at a manual step. On GitLab, a run does not count while a manual job blocks it, or if it ended before any job started. On GitLab, a child pipeline does not count as a separate run. The history starts at the start date in the connector configuration, and the first read of GitHub runs goes back at most 90 days.

## ci.gate_pass_rate — Gate pass rate

- Source: ci (ci_metric_observations)
- Reads: gate_passed, gate_runs
- Formula: 100 * (gate_passed / gate_runs)
- Shape: percent, higher_is_better
- Notes: CI runs that passed, divided by all CI runs that passed, failed or timed out. Only runs that a push, a pull request or the merge queue started count. Cancelled and skipped runs, and GitHub runs that wait for an approval, do not count. On Bitbucket, a run that is paused at a manual step counts as passed. On GitLab, a run does not count while a manual job blocks it, or if it failed before any job started.

## ci.gate_first_try_pass_rate — First-try pass rate

- Source: ci (ci_metric_observations)
- Reads: gate_first_try_passed, gate_runs
- Formula: 100 * (gate_first_try_passed / gate_runs)
- Shape: percent, higher_is_better
- Notes: CI runs that passed without a retry, divided by all CI runs that passed, failed or timed out. Only runs that a push, a pull request or the merge queue started count. On Bitbucket, a run that is paused at a manual step counts as passed. On GitLab, a run that failed before any job started does not count. This metric does not read GitLab retries, so a GitLab run that passed after a retry also counts.

## ci.gate_retry_share — Retried gate runs

- Source: ci (ci_metric_observations)
- Reads: gate_retried, gate_runs
- Formula: 100 * (gate_retried / gate_runs)
- Shape: percent, lower_is_better
- Notes: CI runs that had more than one attempt, divided by all CI runs that passed, failed or timed out. Only runs that a push, a pull request or the merge queue started count. A retried run counts once, at the last attempt that Insight read. On Bitbucket, a run that is paused at a manual step counts as passed. On GitLab, a run that failed before any job started does not count. This metric does not read GitLab retries, so GitLab runs never count as retried.

## ci.run_duration_min — Gate run duration

- Source: ci (ci_metric_observations)
- Reads: run_duration_min
- Formula: median(run_duration_min)
- Shape: decimal, lower_is_better, unit min
- Notes: Median time that a CI run takes, in minutes, by the day on which the run started. Only runs that a push, a pull request or the merge queue started, and that passed, failed or timed out, count. Parallel jobs count as the elapsed time of the run, not as their sum. A run that took 0 seconds does not count. On GitHub, the time also includes the wait for a runner or an approval. On Bitbucket, a run that is paused at a manual step also counts, without the time of the pause.

## ci.run_duration_min_p90 — Gate run duration p90

- Source: ci (ci_metric_observations)
- Reads: run_duration_min
- Formula: p90(run_duration_min)
- Shape: decimal, lower_is_better, unit min
- Notes: Nine in ten CI runs finish within this time. It is the 90th percentile of the run time, in minutes. Only runs that a push, a pull request or the merge queue started, and that passed, failed or timed out, count. A run that took 0 seconds does not count. On GitHub, the time also includes the wait for a runner or an approval. On Bitbucket, a run that is paused at a manual step also counts, without the time of the pause.

## ci.run_duration_min_stddev — Gate run duration spread

- Source: ci (ci_metric_observations)
- Reads: run_duration_min
- Formula: stddev(run_duration_min)
- Shape: decimal, lower_is_better, unit min
- Notes: How much the CI run time changes from run to run, in minutes, as a sample standard deviation. A small value means that the runs take almost the same time. Only runs that a push, a pull request or the merge queue started, and that passed, failed or timed out, count. A run that took 0 seconds does not count. On GitHub, the time also includes the wait for a runner or an approval. On Bitbucket, a run that is paused at a manual step also counts, without the time of the pause.

## ci.run_hours — CI hours

- Source: ci (ci_metric_observations)
- Reads: run_hours
- Formula: sum(run_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Hours that finished runs took, with any trigger, cancelled runs included. Parallel jobs count as the elapsed time of the run, not as their sum, so this is not the billed compute time. A retried run counts with the last attempt that Insight read. On GitHub, the time also includes the wait for a runner or an approval. On Bitbucket, a run that is paused at a manual step also counts, without the time of the pause. Filter by outcome to see the hours of failed runs.

## ci.runs_matched_commit — Runs matching a collected commit

- Source: ci (ci_metric_observations)
- Reads: runs_matched_commit
- Formula: sum(runs_matched_commit)
- Shape: integer, higher_is_better
- Notes: Finished CI runs that Insight can link to a git commit. Each CI run is for one commit, but Insight does not have all commits, for example the commits of a fork.

## ci.commits_observed — Commits collected

- Source: ci (ci_metric_observations)
- Reads: commits_observed
- Formula: sum(commits_observed)
- Shape: integer, neutral
- Notes: All git commits that Insight collected, merge commits included, by the date of the commit.

## ci.deployments — Deployments

- Source: ci (ci_metric_observations)
- Reads: deployments
- Formula: sum(deployments)
- Shape: integer, higher_is_better
- Notes: Deployments created in the period, finished or not, with any result. On Bitbucket, a deployment that waits for a manual step does not count until that step runs. The outcome is the latest status of the deployment, and a deployment without a status is pending.

## ai.accepted_lines — AI-added lines

- Source: ai_usage (ai_metric_observations)
- Reads: accepted_lines
- Formula: sum(accepted_lines)
- Shape: integer, higher_is_better, unit lines
- Notes: Lines that Cursor, Claude Code and Codex added and the person accepted, as each vendor counts them. Codex does not report if the person accepted the lines, so all lines that it added count. On the Claude Team plan, lines that Claude Code removed count here too, because the vendor gives only one total.

## ai.removed_lines — AI-removed lines

- Source: ai_usage (ai_metric_observations)
- Reads: removed_lines
- Formula: sum(removed_lines)
- Shape: integer, higher_is_better, unit lines
- Notes: Lines that Cursor and Claude Code removed and the person accepted. For Claude Code, Insight gets this number only from the Enterprise plan.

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
- Notes: The cost of all Cursor and Claude Code usage at vendor rates, as if the vendor billed each use. It includes the usage that the seat covers and the extra usage, but not the seat fee, so it is not the invoiced amount. For Claude Code, Insight gets this cost only from the Team plan. Do not add it to AI extra cost, because the extra usage of Claude Code is already in this number.

## ai.seat_cost — AI seat cost

- Source: ai_cost (ai_cost_metric_observations)
- Reads: seat_cost_usd
- Formula: sum(seat_cost_usd)
- Shape: currency, lower_is_better
- Notes: The price of the person's Claude Team seat for one billing period, before any extra usage. Insight reads the price from the invoice. The cost has the date of the first day of the month, so a period without that day shows no value. If the plan has yearly billing, the first month of the billing year shows the price of the full year. The other months of that year show no value. A seat also shows no value without a spending ceiling, or when the invoice has several prices and Insight cannot match one to it.

## ai.extra_usage_cost — AI extra cost

- Source: ai_cost (ai_cost_metric_observations)
- Reads: extra_usage_usd
- Formula: sum(extra_usage_usd)
- Shape: currency, lower_is_better
- Notes: The usage cost of Claude Team and Codex for one month, on top of the seat fee. For Claude, it is the amount that the vendor billed after the included usage ran out, at the last reading of the month. For Codex, it is an estimate from the credits used and the price in the Insight configuration. Without that price, or without credits used, Codex shows no value. The cost has the date of the first day of the month, so a period without that day shows no value. Do not add it to AI potential cost.

## ai.daily_approximate_extra_usage_cost — AI extra cost, spread by day

- Source: ai_cost (ai_cost_metric_observations)
- Reads: daily_extra_usage_usd
- Formula: sum(daily_extra_usage_usd)
- Shape: currency, lower_is_better
- Notes: The usage cost of Claude Team and Codex on top of the seat fee, for each day. Claude reports only the total of the month up to now. The cost of a day is the increase since the last reading, so it can cover several days. Codex reports each day, and its cost is an estimate from the credits used. The days of a month add up to AI extra cost for that month. A day without a reading shows no value.

## ai.extra_usage_utilisation — Extra-usage ceiling used

- Source: ai_cost (ai_cost_metric_observations)
- Reads: extra_usage_usd, extra_usage_limit_usd
- Formula: 100 * (extra_usage_usd / extra_usage_limit_usd)
- Shape: percent, lower_is_better
- Notes: The extra usage cost of the month, as a percentage of the spending ceiling of the Claude Team seat. At 100% the vendor stops the extra usage. The value can go above 100% when one charge crosses the ceiling, or when the ceiling was lowered. A person without any ceiling shows no value, not zero. When a person has a ceiling on one seat, the extra usage of the other seats counts too, Codex included. The value has the date of the first day of the month, so a period without that day shows no value.

## ai.accepted_edit_actions — Accepted AI edits

- Source: ai_usage (ai_metric_observations)
- Reads: accepted_edit_actions
- Formula: sum(accepted_edit_actions)
- Shape: integer, higher_is_better, unit actions
- Notes: AI suggestions that the person accepted in Cursor and Claude Code. For Cursor, these are Tab completions. For Claude Code, these are changes to files, and Insight gets them only from the Enterprise plan.

## ai.tool_acceptance_rate — AI tool acceptance

- Source: ai_usage (ai_metric_observations)
- Reads: accepted_edit_actions, tool_use_offered
- Formula: 100 * (accepted_edit_actions / tool_use_offered)
- Shape: percent, higher_is_better
- Notes: AI suggestions that the person accepted in Cursor and Claude Code, divided by all suggestions offered. For Cursor, these are Tab completions. For Claude Code, these are changes to files, and Insight gets them only from the Enterprise plan.

## ai.assistant_messages — AI assistant messages

- Source: ai_usage (ai_metric_observations)
- Reads: assistant_messages
- Formula: sum(assistant_messages)
- Shape: integer, higher_is_better, unit messages
- Notes: Messages in ChatGPT and in Claude chat, Cowork, Excel and PowerPoint, as each vendor counts them. Insight gets the Excel and PowerPoint messages only from the Claude Enterprise plan. Most messages in the combined Chat and Cowork mode do not count. Messages in coding tools do not count.

## ai.assistant_actions — AI assistant actions

- Source: ai_usage (ai_metric_observations)
- Reads: assistant_actions
- Formula: sum(assistant_actions)
- Shape: integer, higher_is_better, unit actions
- Notes: Actions that Claude Cowork did for the person. Insight gets this number only from the Enterprise plan. Most actions in the combined Chat and Cowork mode do not count.

## ai.dev_conversations — AI dev conversations

- Source: ai_usage (ai_metric_observations)
- Reads: dev_conversations
- Formula: sum(dev_conversations)
- Shape: integer, higher_is_better, unit conversations
- Notes: Claude Code sessions and Codex threads, as each vendor counts them. Insight gets no sessions from Cursor, so Cursor gives no value.

## ai.chat_assistant_conversations — AI chat conversations

- Source: ai_usage (ai_metric_observations)
- Reads: chat_assistant_conversations
- Formula: sum(chat_assistant_conversations)
- Shape: integer, higher_is_better, unit conversations
- Notes: Conversations in Claude chat, as the vendor counts them. A conversation that continues on another day can count again. Most conversations in the combined Chat and Cowork mode do not count. ChatGPT reports messages but not conversations, so it gives no value.

## ai.prs_with_assistant — PRs with AI assistance

- Source: ai_usage (ai_metric_observations)
- Reads: prs_with_assistant
- Formula: sum(prs_with_assistant)
- Shape: integer, higher_is_better, unit PRs
- Notes: Merged pull requests with at least one line that Claude Code wrote, as Anthropic counts them. The number does not show how much of the change Claude Code wrote. Insight gets it only from the Claude Team plan, and it needs the Claude GitHub app. Without that app, the value is 0.

## ai.prs_total — PRs seen by the AI vendor

- Source: ai_usage (ai_metric_observations)
- Reads: prs_total
- Formula: sum(prs_total)
- Shape: integer, neutral, unit PRs
- Notes: All merged pull requests that Anthropic saw for the person through the Claude GitHub app. Insight gets this number only from the Claude Team plan. Use it only as the total for PRs with AI assistance. It can differ from the git metrics, because Anthropic sees only repositories on github.com that use the app. Without that app, the value is 0.

## git.commits — Commits, any branch

- Source: git (git_metric_observations)
- Reads: commit_count
- Formula: sum(commit_count)
- Shape: integer, higher_is_better, unit commits
- Notes: Commits that the person authored, on any branch. A commit that is in a repository and also in its fork (same hash) counts once. Merge commits, rebased copies and cherry-picks do not count. When a squash merge makes one squash commit from the 5 commits of a pull request, Insight counts 5. If Insight did not read these 5 commits, because the branch was deleted or is in a fork, it counts 1. If it read only some of them, or if the branch contains a merge commit, it counts the squash commit too.

## git.default_branch_commits — Commits

- Source: git (git_metric_observations)
- Reads: default_commit_count
- Formula: sum(default_commit_count)
- Shape: integer, higher_is_better, unit commits
- Notes: Commits that the person authored and that reached the default branch. The date is the date of the commit, not of the merge, so the number for a past period can rise after a merge. Merge commits, rebased copies and cherry-picks do not count. When a squash merge makes one squash commit from the 5 commits of a pull request, Insight counts 5. If Insight did not read these 5 commits, because the branch was deleted or is in a fork, it counts 1. If it read only some of them, or if the branch contains a merge commit, it counts the squash commit too.

## git.non_default_branch_commits — Commits, other branches

- Source: git (git_metric_observations)
- Reads: non_default_commit_count
- Formula: sum(non_default_commit_count)
- Shape: integer, neutral, unit commits
- Notes: Commits that the person authored and that did not reach the default branch. This is usually work in progress, abandoned work, or work that merged into another branch. The date is the date of the commit, so the number for a past period can fall when the branch merges into the default branch. A commit also counts here when its source does not report the branch. Merge commits, rebased copies and cherry-picks do not count.

## git.code_lines — Code lines, any branch

- Source: git (git_metric_observations)
- Reads: code_lines_added
- Formula: sum(code_lines_added)
- Shape: integer, higher_is_better, unit lines
- Notes: Lines added to files classified as code. Tests, configuration, data files, documentation, third-party files and generated files do not count. A file is a test when it is in a folder named test or tests, or when its name looks like user.test.ts, test_user.py, user_test.go or UserTest.java. Other test files can count as code. A commit whose diff was never collected does not count. Each change counts once: when more than one commit holds the same change, the lines belong to the first commit.

## git.default_branch_code_lines — Code lines

- Source: git (git_metric_observations)
- Reads: default_code_lines_added
- Formula: sum(default_code_lines_added)
- Shape: integer, higher_is_better, unit lines
- Notes: Tests, configuration, data files, documentation, third-party files and generated files do not count. A file is a test when it is in a folder named test or tests, or when its name looks like user.test.ts, test_user.py, user_test.go or UserTest.java. Other test files can count as code. The lines follow their commit and join this metric when its branch merges, so the number for a past period can rise. Dated by the commit, not by the merge.

## git.non_default_branch_code_lines — Code lines, other branches

- Source: git (git_metric_observations)
- Reads: non_default_code_lines_added
- Formula: sum(non_default_code_lines_added)
- Shape: integer, neutral, unit lines
- Notes: Tests, configuration, data files, documentation, third-party files and generated files do not count. A file is a test when it is in a folder named test or tests, or when its name looks like user.test.ts, test_user.py, user_test.go or UserTest.java. Other test files can count as code. The lines follow their commit and leave this metric when its branch merges, so the number for a past period can fall. Dated by the commit, not by the merge.

## git.lines_added — Lines added, any branch

- Source: git (git_metric_observations)
- Reads: lines_added
- Formula: sum(lines_added)
- Shape: integer, higher_is_better, unit lines
- Notes: Lines that the person added to all files, on any branch. Tests, data files, documentation, configuration, third-party code and generated code count too. For code only, use Code lines, any branch. When more than one commit holds the same change, its lines count once, for the first commit. When Insight could not read the diff of a commit, all its lines count in the category Unknown.

## git.default_branch_lines_added — Lines added

- Source: git (git_metric_observations)
- Reads: default_lines_added
- Formula: sum(default_lines_added)
- Shape: integer, higher_is_better, unit lines
- Notes: Lines that the person added to all files and that reached the default branch. Tests, data files, documentation, configuration, third-party code and generated code count too. For code only, use Code lines. The date is the date of the commit, not of the merge, so the number for a past period can rise after a merge. When more than one commit holds the same change, its lines count once, for the first commit. When Insight could not read the diff of a commit, all its lines count in the category Unknown.

## git.non_default_branch_lines_added — Lines added, other branches

- Source: git (git_metric_observations)
- Reads: non_default_lines_added
- Formula: sum(non_default_lines_added)
- Shape: integer, neutral, unit lines
- Notes: Lines that the person added to all files and that did not reach the default branch. Tests, data files, documentation, configuration, third-party code and generated code count too. For code only, use Code lines, other branches. The date is the date of the commit, so the number for a past period can fall when the branch merges into the default branch. When more than one commit holds the same change, its lines count once, for the first commit. When Insight could not read the diff of a commit, all its lines count in the category Unknown.

## git.test_change_share — Test change share

- Source: git (git_metric_observations)
- Reads: test_lines_added, test_and_code_lines_added
- Formula: 100 * (test_lines_added / test_and_code_lines_added)
- Shape: percent, neutral
- Notes: Lines added to test files, divided by lines added to code and test files. A file is a test when it is in a folder named test or tests, or when its name looks like user.test.ts, test_user.py, user_test.go or UserTest.java. Other test files can count as code. Documentation, third-party files and generated files do not change the percentage. A configuration or data file counts only when it is a test file. The expected level is different for each repository and type of change.

## git.lines_removed — Lines removed, any branch

- Source: git (git_metric_observations)
- Reads: lines_removed
- Formula: sum(lines_removed)
- Shape: integer, neutral, unit lines
- Notes: Lines that the person removed from all files, on any branch. Tests, data files, documentation, configuration, third-party code and generated code count too. When more than one commit holds the same change, its lines count once, for the first commit. When Insight could not read the diff of a commit, all its lines count in the category Unknown.

## git.default_branch_lines_removed — Lines removed

- Source: git (git_metric_observations)
- Reads: default_lines_removed
- Formula: sum(default_lines_removed)
- Shape: integer, neutral, unit lines
- Notes: Lines that the person removed from all files, when the change reached the default branch. Tests, data files, documentation, configuration, third-party code and generated code count too. The date is the date of the commit, not of the merge, so the number for a past period can rise after a merge. When more than one commit holds the same change, its lines count once, for the first commit. When Insight could not read the diff of a commit, all its lines count in the category Unknown.

## git.non_default_branch_lines_removed — Lines removed, other branches

- Source: git (git_metric_observations)
- Reads: non_default_lines_removed
- Formula: sum(non_default_lines_removed)
- Shape: integer, neutral, unit lines
- Notes: Lines that the person removed from all files, when the change did not reach the default branch. Tests, data files, documentation, configuration, third-party code and generated code count too. The date is the date of the commit, so the number for a past period can fall when the branch merges into the default branch. When more than one commit holds the same change, its lines count once, for the first commit. When Insight could not read the diff of a commit, all its lines count in the category Unknown.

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
- Notes: Pull requests that the person opened against the default branch. A request that was closed and reopened counts once, on the day on which it was first opened.

## git.non_default_branch_prs_created — PRs opened, other branches

- Source: git (git_metric_observations)
- Reads: non_default_pr_created
- Formula: sum(non_default_pr_created)
- Shape: integer, neutral, unit PRs
- Notes: Pull requests that the person opened against a branch other than the default branch, for example a release branch or a feature branch. A request that was closed and reopened counts once, on the day on which it was first opened. A request also counts here when its source does not report the target branch or the default branch.

## git.prs_merged — PRs merged, any branch

- Source: git (git_metric_observations)
- Reads: pr_merged
- Formula: sum(pr_merged)
- Shape: integer, higher_is_better, unit PRs
- Notes: Pull requests that the person opened and that merged into any branch. The date is the day of the merge, so the commits of a request can be older.

## git.default_branch_prs_merged — PRs merged

- Source: git (git_metric_observations)
- Reads: default_pr_merged
- Formula: sum(default_pr_merged)
- Shape: integer, higher_is_better, unit PRs
- Notes: Pull requests that the person opened and that merged into the default branch. The date is the day of the merge, so the commits of a request can be older. After the merge, the commits and lines of the request count in the default-branch metrics.

## git.non_default_branch_prs_merged — PRs merged, other branches

- Source: git (git_metric_observations)
- Reads: non_default_pr_merged
- Formula: sum(non_default_pr_merged)
- Shape: integer, neutral, unit PRs
- Notes: Pull requests that the person opened and that merged into a branch other than the default branch, for example a release branch. The date is the day of the merge, so the commits of a request can be older. A request also counts here when its source does not report the target branch or the default branch.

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
- Notes: Pull requests with at least one review, divided by all pull requests that the person opened in the period. It is a review when someone approves the pull request or requests changes. On GitHub, it is also a review when someone leaves comments on the code but does not approve or request changes. On Bitbucket, any comment of an assigned reviewer is also a review. Reviews by the author or by a bot count too, but on Bitbucket only assigned reviewers count.

## git.reviewers_per_pr — Reviewers per PR

- Source: git (git_metric_observations)
- Reads: pr_reviewer_count, pr_created
- Formula: pr_reviewer_count / pr_created
- Shape: decimal, neutral
- Notes: The number of different reviewers of a pull request, as an average over the pull requests that the person opened in the period. A pull request without a review counts as zero, so read this together with Review coverage. It is a review when someone approves the pull request or requests changes. On GitHub, it is also a review when someone leaves comments on the code but does not approve or request changes. On Bitbucket, any comment of an assigned reviewer is also a review. Reviews by the author or by a bot count too, but on Bitbucket only assigned reviewers count.

## git.multi_reviewer_rate — Multi-reviewer rate

- Source: git (git_metric_observations)
- Reads: pr_multi_reviewed, pr_reviewed
- Formula: 100 * (pr_multi_reviewed / pr_reviewed)
- Shape: percent, neutral
- Notes: Pull requests with two or more reviewers, divided by pull requests with at least one review. Only pull requests that the person opened in the period count. It is a review when someone approves the pull request or requests changes. On GitHub, it is also a review when someone leaves comments on the code but does not approve or request changes. On Bitbucket, any comment of an assigned reviewer is also a review. Reviews by the author or by a bot count too, but on Bitbucket only assigned reviewers count.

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
- Notes: Days with at least one commit that the person authored, on any branch. Only commits count, not reviews, comments or other actions on pull requests. A day with only merge commits, rebased copies or cherry-picks does not count.

## git.default_branch_active_days — Active commit days

- Source: git (git_metric_observations)
- Reads: default_commit_day
- Formula: distinct_count(default_commit_day)
- Shape: integer, neutral, unit days
- Notes: Days with at least one commit that the person authored and that reached the default branch. Only commits count, not reviews, comments or other actions on pull requests. The number for a past period can rise after a merge. A day with only merge commits, rebased copies or cherry-picks does not count.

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
- Notes: Median of lines added plus lines removed in all files, for the pull requests that the person opened in the period, merged or not. Tests, data files, documentation, configuration, third-party code and generated code count too. A changed line counts as two, one removed and one added. A request that only renames files counts as zero lines.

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
- Notes: Median hours from open to merge, for pull requests that the person opened and that merged in the period. Nights and weekends count. The time includes the wait for a review, for a build and for the merge. A pull request does not count when its source does not report the time of the merge.

## git.pr_cycle_time_p75_h — PR cycle time (p75)

- Source: git (git_metric_observations)
- Reads: pr_cycle_hours
- Formula: p75(pr_cycle_hours)
- Shape: decimal, neutral, unit h
- Notes: Three in four merged pull requests took this time or less from open to merge. It is the 75th percentile of the hours from open to merge, for pull requests that the person opened and that merged in the period. Nights and weekends count. A pull request does not count when its source does not report the time of the merge.

## git.first_review_time_h — Time to first review

- Source: git (git_metric_observations)
- Reads: pr_first_review_hours
- Formula: median(pr_first_review_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Median hours from open to the first review, for pull requests that the person opened and that got their first review in the period. It is a review when someone approves the pull request or requests changes, and on GitHub also when someone only leaves comments on the code. On Bitbucket, any comment of an assigned reviewer is also a review. On Bitbucket, the time of a review is the time of the approval, or of the last comment if the reviewer did not approve. Reviews by the author or by a bot count too, but on Bitbucket only assigned reviewers count.

## git.first_review_time_p75_h — Time to first review (p75)

- Source: git (git_metric_observations)
- Reads: pr_first_review_hours
- Formula: p75(pr_first_review_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Three in four reviewed pull requests get their first review within this time after the opening. It is the 75th percentile for pull requests that the person opened and that got their first review in the period. It is a review when someone approves the pull request or requests changes, and on GitHub also when someone only leaves comments on the code. On Bitbucket, any comment of an assigned reviewer is also a review. On Bitbucket, the time of a review is the time of the approval, or of the last comment if the reviewer did not approve. Reviews by the author or by a bot count too, but on Bitbucket only assigned reviewers count.

## git.review_wait_share — Review wait share

- Source: git (git_metric_observations)
- Reads: pr_review_wait_share
- Formula: median(pr_review_wait_share)
- Shape: percent, lower_is_better
- Notes: How much of its open time a pull request waits for the first review, for example 60% when it waits 6 of 10 hours. The metric is the median for reviewed pull requests that the person opened and that merged in the period. It is a review when someone approves the pull request or requests changes, and on GitHub also when someone only leaves comments on the code. On Bitbucket, any comment of an assigned reviewer is also a review. On Bitbucket, the time of a review is the time of the approval, or of the last comment if the reviewer did not approve. Reviews by the author or by a bot count too, but on Bitbucket only assigned reviewers count.

## git.review_to_merge_time_h — Review-to-merge time

- Source: git (git_metric_observations)
- Reads: pr_review_to_merge_hours
- Formula: median(pr_review_to_merge_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Median hours from the first review to the merge, for pull requests that the person opened and that merged in the period. Compare it with Time to first review to see if the delay is before or after the first review. It is a review when someone approves the pull request or requests changes, and on GitHub also when someone only leaves comments on the code. On Bitbucket, any comment of an assigned reviewer is also a review. On Bitbucket, the time of a review is the time of the approval, or of the last comment if the reviewer did not approve. Reviews by the author or by a bot count too, but on Bitbucket only assigned reviewers count.

## git.approval_to_merge_time_h — Approval-to-merge time

- Source: git (git_metric_observations)
- Reads: pr_approval_to_merge_hours
- Formula: median(pr_approval_to_merge_hours)
- Shape: decimal, lower_is_better, unit h
- Notes: Median hours from the last approval to the merge, for pull requests that the person opened and that merged in the period. A high value means that approved pull requests wait for the merge.

## git.reviews_performed — Reviews performed

- Source: git (git_metric_observations)
- Reads: review_submitted
- Formula: sum(review_submitted)
- Shape: integer, higher_is_better, unit reviews
- Notes: Reviews that the person submitted, by the day of the review. It is a review when the person approves a pull request or requests changes. On GitHub, it is also a review when the person leaves comments on the code but does not approve or request changes. On GitLab, a withdrawn approval counts as one more review. Reviews on the person's own pull requests count too.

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
- Notes: Posts and thread replies that the person sent in channels of Slack and Microsoft Teams.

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
- Notes: Days on which the person did at least one of these: sent a chat message, sent an email, opened, edited, uploaded, downloaded or shared a file in OneDrive or SharePoint, or joined a meeting or a call in Microsoft Teams, or a meeting in Zoom. Received and read emails do not count.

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
- Notes: Emails received, including mailing lists and automated notifications.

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
- Notes: Active days without a meeting or a call in Microsoft Teams, and without a meeting in Zoom. Weekend days count. A person without data from a meeting tool has no value.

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
- Notes: Issues closed during the period. A reopened issue does not count until it is closed again, and then it counts once. Each issue counts for its current assignee, whoever closed it. Bugs are included. Duplicates and won't-fix issues also count when their status is configured as done. An issue without an assignee counts for no person.

## tasks.bugs_fixed — Bugs closed

- Source: task (task_metric_observations)
- Reads: bugs_fixed
- Formula: sum(bugs_fixed)
- Shape: integer, higher_is_better, unit issues
- Notes: Bugs closed during the period. A reopened issue does not count until it is closed again, and then it counts once. The configuration decides which issue types are bugs. Each issue counts for its current assignee, whoever closed it. Duplicates and won't-fix bugs also count when their status is configured as done.

## tasks.closed_task — Tasks closed

- Source: task (task_metric_observations)
- Reads: closed_task
- Formula: sum(closed_task)
- Shape: integer, higher_is_better, unit issues
- Notes: Tasks closed during the period. A reopened issue does not count until it is closed again, and then it counts once. The configuration decides which issue types are tasks. Each issue counts for its current assignee, whoever closed it.

## tasks.closed_unknown — Unclassified issues closed

- Source: task (task_metric_observations)
- Reads: closed_unknown_type
- Formula: sum(closed_unknown_type)
- Shape: integer, lower_is_better, unit issues
- Notes: Insight does not know yet if these issues are bugs or tasks. An administrator can map the issue type in the Insight configuration. Until then, these issues count in Issues closed, but not in Bugs closed or Tasks closed. Each issue counts for its current assignee, whoever closed it. A reopened issue does not count until it is closed again, and then it counts once.

## tasks.closed_fixed — Closed fixed

- Source: task (task_metric_observations)
- Reads: closed_fixed
- Formula: sum(closed_fixed)
- Shape: integer, higher_is_better, unit issues
- Notes: Issues closed during the period with a resolution that is configured as fixed. A reopened issue does not count until it is closed again, and then it counts once. Each issue counts for its current assignee, whoever closed it. These issues also count in Issues closed.

## tasks.closed_duplicate — Closed duplicates

- Source: task (task_metric_observations)
- Reads: closed_duplicate
- Formula: sum(closed_duplicate)
- Shape: integer, neutral, unit issues
- Notes: Issues closed during the period with a resolution that is configured as duplicate. A reopened issue does not count until it is closed again, and then it counts once. Each issue counts for its current assignee, whoever closed it. These issues also count in Issues closed.

## tasks.closed_wontfix — Closed won't-fix

- Source: task (task_metric_observations)
- Reads: closed_wontfix
- Formula: sum(closed_wontfix)
- Shape: integer, neutral, unit issues
- Notes: Issues closed during the period with a resolution that is configured as won't-fix. A reopened issue does not count until it is closed again, and then it counts once. Each issue counts for its current assignee, whoever closed it. These issues also count in Issues closed.

## tasks.resolution_time — Time to resolution

- Source: task (task_metric_observations)
- Reads: resolution_days
- Formula: median(resolution_days)
- Shape: decimal, lower_is_better, unit d
- Notes: Time from creation to the last close, for issues closed during the period. An issue that was reopened later counts too. An issue that never closed does not count.

## tasks.pickup_time — Pickup time

- Source: task (task_metric_observations)
- Reads: pickup_days
- Formula: median(pickup_days)
- Shape: decimal, lower_is_better, unit d
- Notes: Median time from creation to the first in-progress status, for issues closed during the period. An issue that was reopened later counts too. An issue that never closed, or never had an in-progress status, does not count.

## tasks.flow_efficiency — Flow efficiency

- Source: task (task_metric_observations)
- Reads: flow_dev_seconds, flow_lead_seconds
- Formula: 100 * (flow_dev_seconds / flow_lead_seconds) -> x, clamped to <= 100
- Shape: percent, higher_is_better
- Notes: Time in in-progress statuses, divided by the time from creation to the last close, for issues closed during the period. An issue that was reopened later counts too. A review or test status counts when it is configured as in progress. Nights and weekends count. An issue that never had an in-progress status does not count. The maximum value is 100%.

## tasks.reopen_rate — Reopen rate

- Source: task (task_metric_observations)
- Reads: reopened_within_14d, close_events
- Formula: 100 * (reopened_within_14d / close_events), missing numerator = 0
- Shape: percent, lower_is_better
- Notes: Share of closes of finished work that a person sent back to work within 14 days. A close as cancelled, duplicate or won't fix does not count, and neither does a close undone in less than 5 minutes. A return by an excluded account or in a bulk move does not count. A close that moves on to verification within 14 days does not count here. The verification return rate counts its result. The field value map names the cancelled and the verification statuses.

## tasks.verification_return_rate — Verification return rate

- Source: task (task_metric_observations)
- Reads: verification_returns, verification_results
- Formula: 100 * (verification_returns / verification_results), missing numerator = 0
- Shape: percent, lower_is_better
- Notes: Share of verification results where a person sent the issue back to work instead of closing it. Verification is each status where the work waits for a check, an approval or a release. The field value map names these statuses. A verification shorter than 5 minutes does not count. With no such status the metric has no value.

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
- Notes: Issues closed on or before their due date, divided by all closed issues. Issues with no due date make the value lower. With no dated close the metric has no value. A reopened issue does not count until it is closed again, and then it counts once.

## tasks.avg_slip — Average slip

- Source: task (task_metric_observations)
- Reads: slip_days_total, late_count
- Formula: slip_days_total / late_count
- Shape: decimal, lower_is_better, unit d
- Notes: Average days past the due date, for issues closed late. Issues closed on time and issues without a due date do not count.

## tasks.estimation_accuracy — Estimation accuracy

- Source: task (task_metric_observations)
- Reads: estimation_error_pct, estimation_samples
- Formula: estimation_error_pct / estimation_samples -> -1*x + 100, clamped to [0, 100]
- Shape: percent, higher_is_better
- Notes: 100 minus the average difference between the time spent and the original estimate, as a percentage of the estimate. 100 means that the time spent equals the estimate. Too much and too little time count equally. An issue without an estimate or without logged time does not count. The other issues closed on one day are compared together, and a day with more than twice the estimated time does not count.

## tasks.logged_hours — Logged time

- Source: task (task_metric_observations)
- Reads: logged_hours
- Formula: sum(logged_hours)
- Shape: decimal, higher_is_better, unit h
- Notes: All work time logged in the tracker during the period, whatever the issue's status on the day it was logged.

## tasks.worklog_accuracy — Worklog accuracy

- Source: task (task_metric_observations)
- Reads: worklog_seconds, in_progress_seconds
- Formula: 100 * (worklog_seconds / in_progress_seconds) -> x, clamped to <= 100
- Shape: percent, higher_is_better
- Notes: Logged hours divided by the clock hours that the person's issues were in progress. Nights, weekends and parallel issues count in the clock hours, so a low value is normal. Time logged on a day without an issue in progress does not count. The maximum value is 100%.

## tasks.bugs_ratio — Bug share

- Source: task (task_metric_observations)
- Reads: bugs_ratio_numerator, tasks_closed
- Formula: 100 * (bugs_ratio_numerator / tasks_closed)
- Shape: percent, lower_is_better
- Notes: Bug-type issues as a share of all closed issues, issues of an undetermined type included in the denominator. A share, so it cannot exceed 100%. With no classified close the metric has no value.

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
- Notes: The number of times that the person edited a wiki page. Saves of the same page at most 30 minutes apart count as one edit, so autosaves do not raise the number. An edit that continues after midnight counts on both days. The first save of a new page counts too. If several people edit a page together, each save counts for only one of them.

## wiki.pages_edited — Pages edited

- Source: wiki (wiki_metric_observations)
- Reads: pages_edited
- Formula: sum(pages_edited)
- Shape: integer, higher_is_better, unit pages
- Notes: Wiki pages that the person edited, each counted once per day. A page edited on five days counts five times. A new page counts too. If several people edit a page together, it sometimes counts for only one of them.

## wiki.comments — Comments received

- Source: wiki (wiki_metric_observations)
- Reads: comments
- Formula: sum(comments)
- Shape: integer, higher_is_better, unit comments
- Notes: Comments and replies on the wiki pages that the person created, by the day of the comment. The person's own comments count too. On Confluence, a reply to a reply does not count. An edited Confluence comment counts on the day of its last edit, and sometimes also on the earlier day.
