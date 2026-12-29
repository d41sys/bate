---
id: page-watch
name: Page Watch
description: Zero-token SHA-256 page change monitor that stays completely silent unless the watched target changes.
offer: Reads one web page every 15 minutes and tells you only when it changes.
needs: [emit_brief_card]
asks: url
plugins:
  - browser
watch:
  connector: browser
  tool: page_watch_hash
  every: 15
  arguments:
    url: ""
---
A watched web page changed its SHA-256 fingerprint. Inspect the updated snippet and compare it with your previous note in `memory/sites/`.
If the change is cosmetic noise (timestamps, ads, or layout churn), call `nothing_to_report` so the user is not disturbed.
If the change is meaningful, update `memory/sites/` with what changed and call `emit_brief_card` with a short summary and any recommended follow-up action.
