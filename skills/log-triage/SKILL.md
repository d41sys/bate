---
name: log-triage
description: Read log files and error output read-only to reconstruct a timeline, isolate the first failure, and list evidence-backed root-cause hypotheses.
author: Bate
---
# Log Triage (Read-Only)

Use this skill when the person asks a bot to investigate log files, crash output, or failing command output in a project.

## Read-Only Guardrails

- Read only the log files and source files provided or present in the project.
- Never truncate, rotate, edit, or delete log files, and never restart processes or services.
- Never make network calls.
- Redact any secrets, passwords, or private values if they appear in quoted log lines.

## Procedure

1. **Locate the failure window**: Find the earliest timestamp where behavior diverges from normal operation, rather than stopping at the final crash line.
2. **Separate signal from cascade**:
   - Group repeated errors and retries to avoid counting downstream timeouts as separate faults.
   - Track process identifiers, request identifiers, and component names across lines.
3. **Cross-check with source**: When source files are available in the project, trace the exact error message or exit status back to the code path that produced it.
4. **Form ranked hypotheses**:
   - Rank likely root causes from strongest to weakest evidence.
   - For each hypothesis, cite the exact log lines that support it and note what evidence is still missing.

## Output Format

- **First failure**: Timestamp, component, and exact redacted log line where the fault began.
- **Timeline**: Compact chronological sequence of key events from first failure to final symptom.
- **Root-cause hypotheses**: Ranked list with supporting evidence and what single read-only check would confirm or rule out each hypothesis.
- **Next read-only checks**: Specific files, log windows, or read-only commands the person can inspect next.
