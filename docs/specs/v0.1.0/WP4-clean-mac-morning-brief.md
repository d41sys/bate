# WP4 — Clean-Mac Morning Brief

**Priority:** P1  
**Depends on:** WP1  
**Crates / Paths:** `window/bundle.sh`, `appd/src/recipes.rs`, `appd/src/core.rs`, `appd/src/apple.rs`, `appd/src/apple/mail.applescript`, `proto/src/apple.rs`, `recipes/morning-brief.md`, `native/src/plugins.rs`  
**Independent Review Required:** No

## Objective

Make Morning Brief install, run manually, and execute on an unattended schedule on a clean packaged `Bate.app` with no developer checkout, no Python AppleScript plugin, no `wholeDisk`, and no Discord.

## Current Defects on `bcf9aca`

- `window/bundle.sh:79-97` does not bundle starter recipes, and `appd/src/recipes.rs:216-236` searches executable-sibling `recipes` (not `Contents/Resources/recipes`) plus the build-time source tree.
- Missing dependencies silently degrade to `builtin_or_pending`, ignored connector persistence errors still show *Installed*, and recipe attachment bypasses normal connector-replacement grant/OAuth invalidation (`appd/src/core.rs:2695-2709,6304-6330,6948-6998`; `native/src/plugins.rs:197-211`).
- Seatbelt denies sending Apple events (`appd/src/limit.rs:44`), blocking `plugins/mail-calendar/server.py`; its reader returns only sender/subject and reuses a fixed draft action ID (`plugins/mail-calendar/server.py:16-56,91-104`).
- Mail reads clip at 20,000 chars with a 64 KiB transport cap (`appd/src/apple/mail.applescript:34-49`; `appd/src/apple.rs:22,622,659-663`).

## Requirements

1. **Packaged Recipe Discovery & Atomic Installation:**
   - Copy `recipes/` into `Bate.app/Contents/Resources/recipes` in `window/bundle.sh`, update `appd/src/recipes.rs` to check `Contents/Resources/recipes` (alongside the user directory), and disable build-time source-tree fallback in release builds.
   - Make recipe/connector/routine persistence all-or-nothing: fail visibly on missing required dependencies or connector attachment failure; invalidate prior grants and OAuth tokens on connector replacement; reinstall cleanly without duplicating schedules.
2. **Daemon-Mediated Apple Mail & Calendar:**
   - Wire `recipes/morning-brief.md` to existing daemon Apple tools (`mail`/`calendar` on engine; `apple` with nested `tool`/`args` on bridge) — zero Python plugin or `wholeDisk` required.
   - Either paginate full message reads or explicitly refuse drafting from truncated (`>20k` / `>64 KiB`) messages; generate unique action IDs per draft.
   - Clearly distinguish opening/saving an unsent Mail draft from sending; **never send** during unattended routine execution.
   - Provide explicit read-permission onboarding, surface denied/revoked macOS Automation errors clearly, and ensure an unattended scheduled run completes with zero pending setup questions.

## Acceptance Criteria & Behavior-Only Tests

- Replace contradictory unresolved-install assertion in `appd/tests/plugin_first_e2e.rs:532-543`.
- Tests verify:
  - Packaged bundle discovery from `Contents/Resources/recipes` without a source checkout.
  - Missing dependency or connector attachment failure aborts cleanly without claiming *Installed*; reinstall does not duplicate routines; connector replacement invalidates prior grants/OAuth.
  - Truncated Mail messages either paginate completely or refuse drafting; unique action IDs per draft; unattended routine never sends mail; denied/revoked Automation produces an actionable error.
- `make check` exits `0`.
