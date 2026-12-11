---
name: doc-summary
description: Read a technical document, specification, or RFC read-only and produce a grounded summary of goals, decisions, tradeoffs, and open questions.
author: Bate
---
# Technical Document Summary (Read-Only)

Use this skill when the person asks a bot to summarize a design document, specification, RFC, architecture decision record, or long technical note.

## Read-Only Guardrails

- Read only the documents provided in the conversation or located in the project.
- Never edit source documents, create files, or fetch external links.
- State only what the document supports. If a detail, metric, or decision is absent from the source, say so plainly instead of filling gaps.

## Procedure

1. **Identify purpose and status**: Note the document's goal, intended reader, and whether it is a proposal, active specification, or historical record.
2. **Extract the core decision**: Lead with the central proposal, architecture, or conclusion in two to three plain sentences.
3. **Capture boundaries**:
   - List explicit goals, hard constraints, and non-goals.
   - Record concrete numbers, limits, or compatibility guarantees exactly as written.
4. **Surface tradeoffs and risks**: Summarize rejected alternatives, migration or failure risks, and dependencies on other components.
5. **Note open questions**: Call out unresolved items, conflicting statements across sections, or missing acceptance criteria.

## Output Format

- **Core takeaway**: Short paragraph stating what the document proposes or decides.
- **Key requirements and constraints**: Bullet list with section headings or line references.
- **Tradeoffs and risks**: Concise bullets grounded in the text.
- **Open questions and gaps**: Items left undecided or underspecified in the source.
