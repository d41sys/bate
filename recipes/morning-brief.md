---
id: morning-brief
name: Morning Brief
description: Scans Mail & Calendar at 7:30 AM and emits an Actionable Brief Card with pre-drafted replies ready for 1-click Approve, Edit, or Dismiss.
plugins:
  - mail-calendar
schedule:
  frequency: daily
  time: "07:30"
---
Review today's calendar events (`mail-calendar__list_events`) and recent inbox messages (`mail-calendar__list_inbox`).
Prioritize what needs a decision today. For any email that clearly merits a concise reply, draft a reply via `mail-calendar__draft_reply` (never send directly).
Then call `emit_brief_card` with a crisp Morning Brief summary and each pre-drafted reply as a proposed action so the user can Approve, Edit, or Dismiss in one click.
If the inbox and calendar have nothing requiring attention, call `nothing_to_report`.
