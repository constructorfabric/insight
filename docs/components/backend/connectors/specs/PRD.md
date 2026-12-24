---
status: proposed
date: 2026-11-10
---

# PRD — Connector schedules and the connectors service

## 1. Purpose

An instance admin changes how often each connector instance syncs and checks the live schedule on the Connectors page.
The admin uses the API to change the resource settings of each instance.
The `connectors` service provides connector health and sync history.

## 2. Users

| User | What they do here |
|---|---|
| Instance admin | Reads connector health and manages each instance’s sync schedule and resource settings |
| Owner | An instance admin who also adds, changes and deletes connector instances |
| Operator | Deploys the install and sets the deployment defaults |

Only users with the admin role reach these pages and APIs. Everyone else gets 403; an unauthenticated
request gets 401.

## 3. Terms

| Term | Meaning |
|---|---|
| Instance | One configured source of one connector, for example `jira / main` |
| Sync job | The instance's Argo CronWorkflow; it starts each sync on its schedule |
| Saved schedule | The schedule an admin set for an instance in the product |
| Default schedule | What runs when no schedule is saved: the instance's own setting in the deployment configuration, else the connector's, else daily at 00:00 UTC |
| Reconcile pass | The existing periodic loop that creates and updates connections and sync jobs from the deployment configuration |

## 4. Requirements

### 4.1 The Connectors page and the connectors service

1. The admin page that lists connector instances is called Connectors, in the menu and in its heading.
2. The page and an instance's sync history read from the `connectors` service.
3. The table keeps its columns and sort order.

### 4.2 Viewing a schedule

1. The schedule card shows the saved schedule in the controls that change it, with times in UTC.
2. It shows the next three runs below the controls, in UTC.
3. A saved schedule shows who set it, by the admin's name ("you" for the viewer), and when.
4. One status badge shows the state:

| Badge | Meaning |
|---|---|
| Applied | The sync job runs the saved schedule |
| Waiting for reconcile | The sync job runs something other than the saved or default schedule, for example after a manual edit; the next reconcile pass corrects it, and its expected time is shown |
| Not scheduled yet | Saved; the instance has no sync job yet; the next reconcile pass creates it with this schedule |
| Default | No saved schedule; the default schedule runs |

5. While the badge says Waiting for reconcile, the strip shows one short line: when the next pass
   corrects it and what runs until then.
6. The badge's tooltip carries the detail: the reason (for example, the sync job runs a different
   schedule) and exact times.
7. A change to Applied shows a short notification.
8. The status always reflects the sync job as it is when the page reads it.
9. The row's next sync follows the applied schedule as soon as it is applied.
10. A schedule another admin saves appears on an open page within a minute, with that admin's name.
11. Viewing the page or an instance never waits for a save in progress.

### 4.3 Changing a schedule

1. The admin chooses a preset or writes cron:
   - every hour, at a chosen minute;
   - every 2, 3, 4, 6, 8 or 12 hours, from a chosen start time;
   - every day, or every weekday, at a chosen time;
   - custom: 1 to 10 cron expressions, five fields, UTC.
2. Any frequency is allowed.
3. The card has no separate edit mode. While a value differs from the saved one, the card shows the
   next three runs of the new schedule, Save and Cancel. It shows cron only in the custom choice.
   While a pause holds, one line says who paused the schedule. The admin can still change it.
4. An invalid value shows an error next to the field, and Save is disabled.
5. Save stores the schedule and applies it to the sync job at once, or changes nothing. If the sync job
   cannot take it, the saved schedule and the sync job keep their previous values. The editor says
   that the schedule did not change, and the service logs the cause. An instance that has no sync job yet keeps the saved schedule,
   and the next reconcile pass creates the sync job with it.
6. The badge says Applied only after the service has read the sync job back and found the saved schedule on it.
7. If another admin changed the schedule in the meantime, the save is refused, and the editor
   reloads the current schedule and says so.

### 4.4 Resetting a schedule

1. "Reset to default" removes the saved schedule.
2. The sync job returns to the default schedule at once, and the badge says Default. If it cannot,
   nothing changes, and the editor says so.
3. Reset needs the default schedule recorded on the sync job by a reconcile pass; until then it is
   refused with that reason, and nothing changes.

### 4.5 Keeping a saved schedule

1. A saved schedule survives reconcile passes: a pass leaves it in place.
2. A reconcile pass never writes an older schedule over a newer save: it reads an instance's saved
   schedule when it updates that instance's sync job, and a save and a pass never update the same
   instance's sync job at the same time.
3. If anything else changes the sync job's schedule, for example a manual edit, the next reconcile pass
   restores the saved schedule. The service does not retry on its own.
4. The order of precedence is: saved schedule, then the instance's deployment setting, then the
   connector's, then daily at 00:00 UTC.
5. If a reconcile pass cannot read the saved schedules, it changes no sync job's schedule and reports
   the pass as failed.
6. If a pass cannot reach an instance's sync job because a save holds it for too long, it leaves that
   sync job for the next pass and reports the instance as failed.

### 4.6 Sync history in the expanded row

1. The schedule is shown full width at the top of the expanded row.
2. For instances with only legacy loads, the history below the schedule contains
   - a strip of up to the last 50 syncs, one small coloured bar each, with the share of finished syncs
     that succeeded, for example "94% succeeded";
   - a table of the latest 10 syncs with column headers (status, start in UTC, duration,
     records), which expands to show the rest.
   The row shows **Ready** after a successful load when run history is absent.
3. For workflows that connectors observes, the table lists each run once.
   The strip appears when there are two or more syncs.
   The **Recent syncs** strip shows the table order from right to left, so the first table row is the rightmost bar.
   In the table, active syncs without a connection wait come first, with running syncs first in that group.
   Syncs that wait for the connection come next. Finished syncs follow, newest first.
   The page selects the first sync by default. Select a row or a bar to show its steps below its row.
   The page keeps the selection during a refresh if the sync stays in the list.
   Only a sync in progress has the progress indicator in its row and bar.
   The indicator stays still when the user requests less motion.

   Before the first stage starts, the table shows **Queued** and no duration.
   The duration of a run starts when the run starts and includes the wait time.
   The steps show the wait time once as **Queued**. Each step shows its duration and no date.
   A failed step shows why it failed when the service gives a known reason.
   For a connection lock, the page shows the earlier sync's UTC start time when available.
   The tooltip includes the date and time in UTC.
   Reports become available when the final transformation succeeds. The row shows **Ready**.
4. The strip includes older loads and multiple runs on the same day, up to 50 in total.
   A load associated with a managed run by Airbyte Job ID appears once. An older load has no
   recorded steps.
5. For instances with only legacy loads, the heading states how many loads the table shows,
   for example "Latest 10 of 50 recorded".
6. A run shows four steps: Load data, Prepare data, Match people, and Compute metrics.
   It distinguishes a connection lock, a writer lock and a wait for cluster capacity.
   The **Queued** time counts capacity waits before and between Airbyte submissions.
   The page does not show the scheduler reason. It says when another sync holds the capacity.
   The capacity warning starts when the episode exceeds three hours. The episode includes all withdrawals for that execution.
   For a writer lock, the warning starts after three hours of waiting.
   A connection lock has no warning or timeout.
7. Before Gold succeeds, the service stops a workflow after more than six hours of waiting for a writer lock.
   Post-sync checks run without Argo synchronization.
   A wait for cluster capacity stops the load at the configured limit. The default is six hours.
   The page shows the capacity wait timeout as a separate failure reason.
   The run's wait time ends when Gold succeeds.
8. The service retains the 100 most recent recorded runs per connector instance by default.
   It also keeps the latest successful run and older active runs until they finish.
   It removes expired runs with their attempts and waits.
   Run history persists after Argo deletes the workflow.
   If the page has no readable run history, it uses the job history. That view counts all cancelled jobs as failed.
9. The timeline distinguishes a pod killed for memory from ClickHouse error 241.
   It names the shared sync memory limit when ClickHouse reports that limit.
10. If matching nodes exist, Bronze fails before submission when the estimated Airbyte pod cannot fit on any eligible node.
    If the scheduler cannot place the first replication attempt for the configured interval, Bronze cancels the job and waits for capacity to send again.
    The **Load data** step shows one summary for all withdrawn jobs, with their count. It shows whether the sync waits to try again or has a new job.
    If the last wait closes without a new job, the summary shows only that there were not enough free resources.
    In run history, a withdrawn job is part of its run and does not count as a failure.
    The size check accounts for scheduled workloads that stay on each node and excludes pods marked for deletion.
    The page shows this failure as a separate reason.
    Bronze waits when no node matches the selector or when capacity is temporarily unavailable.

### 4.7 Resource settings

1. An admin can set the CPU and memory of the Airbyte source, dbt, and identity seed per connector instance.
2. An admin can set a ClickHouse query memory limit for that instance's dbt runs.
3. Each unset value inherits its chart default. An unset chart default keeps the step's standard behavior.
4. The resource settings share the schedule's save, revision, reconciliation, and removal rules.
   A successful response confirms the save only. Bronze checks the live cluster at load time.
   If the pod is too large, Bronze fails the load immediately with a separate reason.
5. Each run uses the settings effective at submission.
   Run history records the settings for each stage attempt.
   When the Bronze trigger observes the replication pod, run history records its actual CPU and memory requests.
6. Run history records the largest logged ClickHouse query memory for completed dbt and identity seed attempts.
7. Run history reports a pod killed for memory as a pod memory failure.
8. A save returns HTTP 422 if no matching node can hold the requested CPU and memory. The message says whether smaller values can help.
   The service includes the other Airbyte container requests when those sizes are known.
   If the node list is unreadable, the service logs it and applies the standard field validation.

### 4.8 Connector instances

1. A tenant admin lists the connector instances of the tenant.
   Only an owner adds, changes and deletes them.
   An admin of another tenant cannot read or change them.
2. A form offers only the fields of the connector in the catalog.
   The service refuses a form with a problem and names each field with the problem.
3. A response shows a secret field only as set or not set. It never shows the value.
4. After a save, the instance shows Checking until reconcile checks the saved settings.
   Then it shows Working, Failing with a reason, or Paused.
5. A delete removes the Airbyte source, the connection and the sync job. The data of the
   instance no longer counts in analytics.
6. The instances that an operator configured show as read-only.

## 5. Constraints

1. Schedules are stored and applied in UTC, and every time on the page is shown in UTC.
2. The service changes only the schedule, the timezone and its own marker on a sync job; it changes no
   other field.
3. The service runs as one replica and uses the install's existing database credentials.
4. The reconcile loop reads saved schedules through a read-only database account.
5. Each change the service makes to a sync job is logged, and Kubernetes records the service as the
   writer.

## 6. Acceptance criteria

1. Saving `*/5 * * * *` for an instance shows Applied, and the sync job runs `*/5 * * * *` right away.
2. A reconcile pass after the save leaves `*/5 * * * *` in place.
3. A save made while a reconcile pass is running stays in effect: when the pass reaches the instance it
   writes the saved schedule, and the badge stays Applied. A reset made during a pass stays at Default
   the same way.
4. Reset to default shows Default at once; the sync job runs the default schedule, and the next pass
   keeps it.
5. With the service's permission to change sync jobs removed, a save says the schedule did not change,
   and the service logs the cluster's reason; the saved schedule, the sync job and the badge keep their previous values.
6. The saved schedule fires, the sync succeeds, and the row shows the sync as succeeded.
7. A failed sync shows as failed in the row, sorts first, and is listed in the sync history.
8. With the read-only account unable to read saved schedules, a reconcile pass changes no sync job's
   schedule and reports one failure; once access is back, the next pass is clean.
9. A non-admin gets 403 from every schedule and health API.
10. With the page open for admin A, admin B saves a schedule for the same instance. Within a minute A's
    page shows B's schedule and B's name. A save from an editor A opened before B's save is refused,
    and the editor shows B's schedule.
11. A manual edit of the sync job's schedule shows Waiting for reconcile within a minute; the next pass
    restores the saved schedule, and the badge says Applied.
12. On a sync job without the recorded default schedule, Reset is refused with that reason, and nothing
    changes.
13. While a save holds an instance, the page and that instance still load.
