---
id: page-watch
name: Page Watch
description: Looks at a web page without a model and stays silent unless its text changes.
offer: Reads one web page every 15 minutes and tells you only when it changes.
needs: [emit_brief_card]
asks: url
watch:
  connector: bate
  tool: web_fetch
  every: 15
  arguments:
    url: ""
---
The web page the user asked you to watch has changed. The lines that went and came are given above.
If the change is noise (a clock, a counter, an advertisement, the order of things), call `nothing_to_report` so the user is not disturbed.
Otherwise call `emit_brief_card` with a short summary that says what it was before, what it is now, and the address, with a follow-up action only where one is useful. Write in the language the user writes to you in, or else in the language of the page.
