# WP6 — Daemon-Exclusive Diff-Approved Obsidian Notes

**Priority:** P1 (mandatory for flagship workflow)  
**Depends on:** WP2, WP3, WP5  
**Crates / Paths:** `appd/src/core.rs`, `appd/src/limit.rs`, `appd/src/undo.rs`, `appd/src/sys.rs`, `appd/src/store.rs`, `proto/src/`, `native/src/changes.rs`, `native/src/` (`Today` integration), `plugins/notes-workspace/server.py`  
**Independent Review Required:** Yes (vault confinement, TOCTOU/symlink races, atomic apply & undo)

## Objective

Enforce daemon-exclusive, diff-approved, race-safe Markdown writes and conflict-safe Undo for a user-selected Obsidian vault, integrated directly into `Today`.

## Current Defects on `bcf9aca`

- `plugins/notes-workspace/server.py:22-31,69-83,114-126,159-160` truncates/replaces notes directly with only a plugin-local snapshot — no proposed diff, no expected-content digest check, no daemon undo, and no hidden-directory exclusion (`.obsidian/`, `.git/`).
- Writable extra folders grant direct engine writes, while existing daemon undo accepts only writable roots or `wholeDisk` (`appd/src/limit.rs:30-44,663-677`; `appd/src/core.rs:8468-8480,8517-8544,16132-16139`; `appd/src/undo.rs:67-99`).
- `native/src/changes.rs` only displays post-hoc changes, not pre-write proposals.

## Requirements

1. **Enforceable Vault Protection Across the App:**
   - Persist a user-selected Obsidian vault (`vault_id`, canonical root) as **daemon-exclusive for writes** with narrowly scoped daemon undo authority (never requiring `wholeDisk` or writable extra-folder mounts).
   - Allow relative `.md` paths only; reject hidden directories (`.obsidian`, `.git`, etc.), `..` traversal, and symlink/realpath escapes.
   - Reject overlapping writable bot/project/extra folders and incompatible unrestricted engines (whole-disk ACP), unrestricted plugins, shell/precheck, or delegated execution paths targeting the vault; revalidate on every configuration change. Remove/disable any unrestricted alternate vault writer.
2. **Race-Safe Proposal, Diff Preview & Conflict-Safe Undo:**
   - Stage proposed note creates/updates bound to immutable `(vault_id, rel_path, expected_base_digest_or_absent, proposed_digest)`.
   - Integrate unified diff preview + **Approve** / **Dismiss** into `Today` (extending WP5) using the existing native diff renderer (`native/src/changes.rs`).
   - Apply only after explicit local approval using race-safe creation (`O_CREAT|O_EXCL`) / conditional atomic replacement (re-checking base digest and parent directory without symlink swap) + durable fsync + daemon undo.
   - Conflict-safe Undo restores exact previous bytes or deletes **only** an unchanged newly created note (refusing safely if externally modified in Obsidian).

## Acceptance Criteria & Behavior-Only Tests

- Tests in `appd/tests/service.rs`, `appd/tests/plugin_first_e2e.rs`, and `native/tests/power_panels.rs` prove:
  - Create, update, reject, duplicate approval, and daemon restart all behave cleanly with zero vault mutation before approval.
  - Competing creates, parent symlink swaps, and external Obsidian edits after approval (rejected as stale) and before Undo (refused safely) are handled without data loss.
  - Undo restores exact prior bytes on update and deletes only an unchanged newly created note.
  - Configuration changes that introduce overlapping writable roots or unrestricted engines against the vault are rejected.
- `make check` exits `0`.
