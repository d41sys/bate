---
name: git-diff-review
description: Inspect a git diff read-only and report correctness, security, edge-case, and maintainability findings with file and line references.
author: Bate
---
# Git Diff Review (Read-Only)

Use this skill when the person asks a bot to inspect uncommitted changes, a commit range, or a branch diff in a project.

## Read-Only Guardrails

- Never edit files, apply patches, or write outside the conversation reply.
- Run only read-only git commands (`git status`, `git diff`, `git log`, `git show`). Never run `checkout`, `reset`, `clean`, `commit`, `rebase`, or `push`.
- Never make network calls.
- Never print secrets from config files, logs, or diffs verbatim.

## Procedure

1. **Frame the scope**: Inspect changed files and commit messages to understand the intended behavior change and affected module boundaries.
2. **Check correctness and invariants**:
   - Verify boundary conditions, empty/null inputs, integer overflow, ordering assumptions, and error paths.
   - Trace state transitions and cleanup paths (locks, temporary files, partial failures).
3. **Check security and data handling**:
   - Confirm untrusted inputs are bounded and validated before use.
   - Check path handling for traversal, symlink escapes, or unintended permissions.
   - Confirm no secrets are logged, serialized into responses, or committed.
4. **Check tests and blast radius**:
   - Identify callers or dependents outside the diff that rely on changed behavior.
   - Note missing test coverage for failure paths or regressions.

## Output Format

Report findings in three sections, citing exact `file:line` locations and omitting empty sections:

- **Blocking**: Bugs, security defects, data-loss risks, or broken invariants that must be fixed before merge.
- **Non-blocking**: Concrete improvements, edge cases, or missing tests worth considering.
- **Questions**: Ambiguities in intent or constraints that need the person's call.

End with a brief one-line summary stating what was inspected and whether any blocking issues were found.
