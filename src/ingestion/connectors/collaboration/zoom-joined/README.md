# Zoom Joined Meetings Connector

External meetings are meetings our users join in other companies' Zoom accounts.
This connector reads them into `bronze_zoom.joined_meetings`.

## Credentials

The connector has no Secret of its own. Its descriptor sets
`secret.from_connector: zoom`, so reconcile makes one instance for each `zoom`
Secret, with the same credentials and source id. Remove the `zoom` Secret to
remove both connectors.

The Zoom app needs the `report:read:user:admin` scope.

## Stream

The `joined_meetings` stream reads
`/v2/report/users/{userId}/meetings?type=pastJoined`. It sends one request for
each active user and 28 days. It keeps rows without `host_id` and `start_time`.
It stores only the meeting id, the user, and the join and leave time.

The first sync reads the last 30 days. Later syncs continue from the saved
cursor of each user, minus 7 days.

## Rate limit

The report API has a strict Zoom rate limit. This connector is separate from
`zoom`, so the daily `zoom` sync does not wait for it.

- The sync runs every hour with one request at a time.
- A 429 response ends the read of that user. The connector does not retry.
- The sync then reports a failure. The next hourly sync continues from the
  saved cursor.

Limits:

- Zoom does not report guest joins (not signed in).
- Zoom reports only meetings with 2 or more participants, for the last 6 months.

Gold shows external meetings as meeting kind `zoom_external`. The dbt models
are in the `zoom` connector.
