---
name: meeting-notes
description: Extract structured decisions, action items, owners, dates, and open questions from meeting transcripts or raw notes read-only.
author: Bate
---
# Meeting Notes Extraction (Read-Only)

Use this skill when the person asks a bot to turn a meeting transcript, call log, or rough notes into a clear record of decisions and follow-up work.

## Read-Only Guardrails

- Read only the transcript or notes provided in the conversation or project folder.
- Never modify source notes, create tasks in external tools, or send messages.
- Never invent owners, due dates, or agreement where the notes are unclear. Mark missing details explicitly as `unassigned` or `no date stated`.

## Procedure

1. **Separate decisions from discussion**: Record something as a decision only when the notes show explicit agreement or a clear final call. Keep tentative ideas under open questions.
2. **Extract action items**:
   - Capture one concrete task per item.
   - Attach the named owner and stated due date if present; otherwise label them `unassigned` or `no date stated`.
3. **Identify blockers and dependencies**: Note anything waiting on another person, external input, or prior work.
4. **Preserve evidence**: For each decision or high-stakes commitment, keep a brief pointer (speaker name, timestamp, or short quote) back to the source notes.

## Output Format

- **Summary**: Two to three sentences covering the purpose and outcome of the meeting.
- **Decisions**: Bulleted list of confirmed decisions with source pointers.
- **Action items**: Table or bulleted list with columns for task, owner, due date, and context.
- **Open questions and blockers**: Unresolved topics that still need an answer from the person or participants.
