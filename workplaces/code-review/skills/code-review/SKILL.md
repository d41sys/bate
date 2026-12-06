---
name: code-review
description: Use to inspect git status, diff stats, file diffs, and recent commits in the project and record shared review notes with the code-review workplace.
---
The project has a shared `code-review` workplace that the person and every bot can use. Its tools start with `code-review__`.

- `code-review__git_status` reports the current branch along with staged, unstaged, and untracked files.
- `code-review__git_diff_summary` lists changed files with added and removed line counts; pass a relative `path` to inspect a bounded unified diff for that file.
- `code-review__git_log` lists recent commits (`limit` from 1 to 50, default 20).
- `code-review__review_note` records (`action: "add"`), lists (`action: "list"`), or clears (`action: "clear"`) structured findings (`file`, `line`, `severity`, `note`) shared with the person's surfaces and other bots.
- Read existing notes before adding new ones, and keep each note specific to a file, line, and concrete defect or risk.
