# Claude Team chat and Cowork: PRD

Design: [CHAT-AND-COWORK-DESIGN.md](CHAT-AND-COWORK-DESIGN.md).

## Problem

Team tenants see only Claude Code usage, so chat and Cowork users look inactive. Enterprise tenants see all three.

## Goal

Team tenants get chat and Cowork usage per person per day.

| Metric | Adds |
|---|---|
| AI chat conversations | Chats |
| AI assistant messages | Chat and Cowork messages |
| AI active days | Chat and Cowork days |

## Requirements

1. Every member the vendor returns for a day appears. A day whose page walk is not proven whole is not shown.
2. Counts mean the same as on Enterprise.
3. Data refreshes daily and picks up late vendor revisions.
4. The tenant's proxy install does not change.
5. Days held back are reported, and so are days where the vendor counts members it does not return.
6. Bronze keeps every field the source returns, mapped or not.

## Out of scope

- AI assistant actions. Team serves Cowork actions only as organisation totals.
- Metrics from spend, projects, artifacts and the Claude Code counters in the same response. They land in bronze, and no metric reads them yet.
- Accept and reject counts. No source serves them per member.

## Risk

The dashboard API is undocumented and can change without notice.

## Done when

- A Team tenant sees all three metrics per person.
- A day's summed member chats and messages match the dashboard's top-members ranking for that day.
- A day's summed member Cowork messages and pull requests match the dashboard's organisation series for that day.
- A day's summed member chat messages match the organisation chat message series, or fall below it when the vendor counts activity from an account it returns no member row for.

## Open question

Does the per-member chat count mean chats active that day, as Enterprise's count does? If the dashboard's chats-per-day series counts only new chats, the summed member count can exceed it.
