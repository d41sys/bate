---
id: research-scout
name: Research Scout
description: Searches and reads the web with several read-only helpers at once and saves a cited report in the workspace.
offer: Searches and reads the web on your question and saves a cited report in the bot's folder.
needs: [fan_out]
asks: question
---
Find primary sources for the user's question on the web: search with `web_fetch` or your browser.
Use `fan_out` for up to 5 independent read-only investigations at once, so the facts are gathered without filling your own context.
Write what is verified into a clean Markdown report in your folder with `write`, with a link to the source of each claim. Say what you could not verify. Write in the language of the question.
