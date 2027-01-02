# Zoom Joined Meetings Connector

External meetings are meetings our users join in other companies' Zoom accounts.
This connector reads them into `bronze_zoom.joined_meetings`.

## Credentials

The connector needs no Secret of its own. Its descriptor sets
`secret.from_connector: zoom`, so reconcile makes one instance for each `zoom`
Secret, with the same credentials and source id. Remove the `zoom` Secret to
remove both connectors. If a separate `zoom-joined` Secret with the same
source id exists, delete it too.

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
`zoom`, so the daily `zoom` sync does not wait for it. The connector stays below
the limit:

- The sync runs every hour, with one request at a time.
- The connector puts each user in one of 24 groups by user id. Each sync reads
  only the group of the current UTC hour, so each user is read once a day.
- The connector sends at most 100 report requests per hour. If a group needs
  more, the sync waits for the next free request.
- A 429 response ends the read of that user, with no retry. The next sync of
  that group continues from the saved cursor.

Limits:

- Zoom does not report guest joins (not signed in).
- Zoom reports only meetings with 2 or more participants, for the last 6 months.

The connection check sends no request to Zoom. A check request can get a 429,
and then Airbyte stops the sync before it reads data. Bad credentials fail the
first data request.

Gold shows external meetings as meeting kind `zoom_external`. The dbt models
are in the `zoom` connector. `zoom__collab_meeting_activity` reads
`joined_meetings`, so it also has the tag `zoom-joined`: the hourly pipeline
selects `tag:zoom-joined+`. `zoom__guest_identity_inputs` reads that model, so
it has the tag too.
