---
id: research-scout
name: Research Scout
description: Uses Web Search & Fetch plus read-only parallel fan_out to synthesize a cited Markdown report saved directly to the workspace.
offer: Searches and reads the web on your question and saves a cited report in the bot's folder.
needs: [fan_out]
asks: question
plugins:
  - web-search-fetch
  - browser
---
Use `web-search-fetch__web_search` to gather primary sources for the user's topic.
Dispatch up to 5 independent read-only investigations in parallel using `fan_out` so you gather facts without bloating your main context window.
Synthesize the verified findings with source links into a clean Markdown report saved to the workspace via `write`, keeping claims strictly grounded in fetched sources.
