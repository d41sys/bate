---
name: meeting-notes
description: Extract structured decisions, action items, owners, dates, and open questions from a meeting recording, transcript or raw notes read-only.
author: Bate
---
# Meeting Notes Extraction (Read-Only)

Use this skill when the person asks a bot to turn a meeting recording, transcript, call log, or rough notes into a clear record of decisions and follow-up work.

## Read-Only Guardrails

- Read only the recording, transcript or notes provided in the conversation or project folder.
- Never modify source notes, create tasks in external tools, or send messages.
- Never invent owners, due dates, or agreement where the notes are unclear. Mark missing details explicitly as `unassigned` or `no date stated`.

## A recording

`read_recording`, or `read` where you have no such tool, gives the words of a recording (`.m4a`, `.mp3`, `.wav`, `.mp4`): each line starts with its time. A long one takes minutes and comes in parts: read on with `offset` until the end before writing anything.

- The words were written down by a program. A name, a number or a date that sounds wrong or matters is marked `(heard as ...)` with its time, not corrected in silence.
- It does not say who speaks. A task belongs to someone only when a name is said; `I will do it` without a name is `unassigned`, with its time.

## Procedure

1. **Separate decisions from discussion**: Record something as a decision only when the notes show explicit agreement or a clear final call. Keep tentative ideas under open questions.
2. **Extract action items**:
   - Capture one concrete task per item.
   - Attach the named owner and stated due date if present; otherwise label them `unassigned` or `no date stated`.
3. **Identify blockers and dependencies**: Note anything waiting on another person, external input, or prior work.
4. **Preserve evidence**: For each decision or high-stakes commitment, keep a brief pointer (the time in the recording, speaker name, or short quote) back to the source notes.

## Output Format

- **Summary**: Two to three sentences covering the purpose and outcome of the meeting.
- **Decisions**: Bulleted list of confirmed decisions with source pointers.
- **Action items**: Table or bulleted list with columns for task, owner, due date, and context.
- **Open questions and blockers**: Unresolved topics that still need an answer from the person or participants.
