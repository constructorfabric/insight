# Outlook Calendar Connector

Reads the calendar of each enabled mailbox for the metric Calendar Meeting Hours
(`collab.calendar_meeting_hours`). The rows go to `bronze_m365.calendar_events`.

## Credentials

The connector needs no Secret of its own. Its descriptor sets
`secret.from_connector: m365`, so reconcile makes one instance for each `m365`
Secret, with the same credentials and source id. Remove the `m365` Secret to
remove both connectors. If a separate `outlook-calendar` Secret with the same
source id exists, delete it too.

Calendars are read only when the app registration holds one of these
application permissions with admin consent:

- `Calendars.ReadBasic.All` (enough: the connector needs no body);
- `Calendars.Read`;
- `Calendars.ReadWrite`.

Each sync reads the `roles` claim of the app token first. Without a calendar
role, the sync reads nothing, writes a WARN message that names the roles, and
succeeds. Calendar Meeting Hours stays empty only when no calendar was ever
read. When the permission is removed later, the days already stored stay, and
new days do not appear.

### Optional field in the m365 Secret

| Field | Default | Description |
|-------|---------|-------------|
| `calendar_days` | `"7"` | Finished days before the start of each read round that the round reads (1 to 30). |

## How calendars are read

The connector uses Microsoft Graph `calendarView/delta`. A delta token keeps
the date range it was made with. So each mailbox reads in rounds:

1. A round starts with a full read of `calendar_days` finished days before
   today and 30 days after today.
2. Each later sync sends the delta token of the round. Graph returns only the
   events created, changed or deleted since the previous sync.
3. When the 30 days run out, or Graph refuses the token, the mailbox starts a
   new round with a full read.

The delta tokens are kept in the connector state, one for each mailbox. When
the state is lost, each mailbox starts a new round. That is safe: the newest
round replaces the older ones for the days it covers.

## What is stored

`calendarView/delta` cannot select fields, so Graph also returns the subject,
the location, the organizer and the invitee list. The connector uses the
invitee list only to count the other invitees. It drops all of these fields
before it writes a record. A row holds:

- `event` rows: the times, the response of the mailbox owner, busy status,
  cancelled and all-day flags, and the number of other people invited;
- `removed` rows: an event that left the calendar or the range;
- `read` rows: the range of the round and the day of its newest read.

Series masters are not stored: their occurrences come as separate events.

## How hours are counted

For each mailbox and finished day, the staging model takes the newest round
that covers the day and has a `read` row. An event counts when it is accepted,
or organized with at least one other invitee; shown as busy; not cancelled,
not all-day, and 8 hours or shorter. Overlapping meetings count once. A
meeting across midnight is split between the two UTC days. A covered day with
no meetings is stored as zero. Days are keyed by the mailbox id, so a change
of the sign-in name does not count a meeting twice.

A user without a mailbox, or a mailbox that an application access policy
keeps out of the app's reach, is skipped and the sync continues. A mailbox
that Graph denies although the app holds the role fails the sync as a
configuration error (for example, Exchange RBAC for Applications scoping).
