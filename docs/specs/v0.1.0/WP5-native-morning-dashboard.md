# WP5 — Native Morning Dashboard Foundation (`Screen::Today`)

**Priority:** P1  
**Depends on:** WP1, WP2, WP4  
**Crates / Paths:** `native/src/app.rs`, `native/src/view.rs`, `native/src/activity.rs`, `native/src/chat.rs`, `native/src/menus.rs`, `native/src/routines.rs`, `appd/src/core.rs`, `appd/src/store.rs`, `proto/src/routines.rs`  
**Independent Review Required:** No

## Objective

Ship **`Today`** as Bate's default personal morning view (zero Discord/Telegram required), backed by truthful routine run completion states, unbounded cross-bot pending retrieval, unified Brief card editing/approval, and an always-visible global Pause-all control.

*(Independently testable foundation — no dependency on WP6 Obsidian diffs or WP7 Study handoff, which plug into `Today` later.)*

## Current Defects on `bcf9aca`

- Only `Activity → Briefs History` exists (`native/src/app.rs:52-82`; `native/src/activity.rs:68-89`), with no dedicated `Today` landing view.
- `Sent` means prompt dispatch succeeded, not that the routine completed (`proto/src/routines.rs:110-159`; `appd/src/core.rs:16426-16447,16672-16686`).
- Briefs History caps at 100 cards (`appd/src/store.rs:2280-2286`), risking hidden pending actions.
- Native Brief cards do not expose `Edit` despite daemon support; Chat renders static transcript cards while History subscribes to live mutable state (`native/src/chat.rs:587-598`; `native/src/view.rs:1745-1778`).
- Global `Pause all bots` lives only in `⌘K` Command Palette (`native/src/nav.rs:335-340`).

## Requirements

1. **Truthful Run & Pending State:**
   - Assign persisted `run_id` and terminal completion status/timestamp so `Today` distinguishes `Sent` (in-flight) from terminal **`Done`**, **`Failed`**, **`Missed`** (aggregated missed slots), **`Limit`**, **`Skipped`**, and **`Silent`** (no-brief) with explicit reasons and local-day/overnight boundaries.
   - Provide authoritative cross-bot pending-action retrieval unbounded by the 100-card history cap, and reconcile live mutable Brief/approval state across **Chat**, **History**, and **`Today`**.
2. **`Today` Dashboard UI:**
   - Make **`Today`** the default personal view when bots exist, displaying:
     - **Today's Brief** (or explicit `Silent`/empty state).
     - **Pending Decisions** (Brief actions + pending approvals).
     - **Overnight & Scheduled Runs** (with *Run Again* and failure/missed/limit/skipped reasons).
     - **Today's Spend** (reusing 90-day attributed token events in `appd/src/store.rs:2524-2574`).
     - Always-visible global **Pause all / Resume all** control in header/sidebar and tray menu (`native/src/menus.rs`).
   - Share one authoritative Brief action renderer across Chat, History, and `Today` with full server-derived preview, **Edit** (creating a new revision per WP1), **Approve**, **Dismiss**, and truthful live execution status (`Pending` / `Executing` / `Completed` / `Failed` / `Uncertain` / `Dismissed`).

## Acceptance Criteria & Behavior-Only Tests

- Tests in `native/tests/power_panels.rs` and `appd/tests/service.rs` prove:
  - Truthful display of `Sent` vs `Done`/`Failed`/`Missed`/`Limit`/`Skipped`/`Silent` with local-day boundaries.
  - Pending actions beyond 100 historical cards still appear in `Today`.
  - Live state updates reconcile identically across Chat, History, and `Today` (including after app relaunch).
  - `Edit → Approve`, `Dismiss`, `Run Again`, and global `Pause all / Resume all` work end-to-end with zero channels paired.
- `make check` exits `0`.
