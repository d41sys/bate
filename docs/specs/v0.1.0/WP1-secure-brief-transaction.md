# WP1 — Secure Brief Execution, Identity & Worker Isolation

**Priority:** P0  
**Depends on:** None  
**Crates / Paths:** `proto/src/brief.rs`, `proto/src/permissions.rs`, `appd/src/lan.rs`, `appd/src/core.rs`, `appd/src/store.rs`, `appd/src/plugins.rs`, `agentcore/src/turn.rs`, `plugins/mail-calendar/server.py`  
**Independent Review Required:** Yes (authorization, LAN boundary, crash recovery, plugin isolation)

## Objective

Turn `act_brief` and supervised plugin dispatch into a single, local-only, revision-bound, at-most-once, crash-safe daemon transaction with globally unique card IDs and bot/workspace-isolated plugin workers.

## Current Defects on `bcf9aca`

- `act_brief` and `answer` allow remote LAN settlement (`appd/src/lan.rs:929-938,982-983`).
- `act_brief` plugin branch dispatches directly to the supervisor, bypassing live bot permissions, blocked-tool checks, pause state, token limits, and hard-stop checks like `send_email` (`appd/src/core.rs:6504-6612,15068-15124`; `proto/src/permissions.rs:101-108,165-181`).
- `edit` executes immediately without re-approval; builtin dispatch uses the current conversation and synthetic generation `0` (`appd/src/core.rs:6529-6583,11406-11427`).
- Model-provided Brief actions can deserialize with non-`Pending` status (`proto/src/brief.rs:27-50,67-99`), and model-supplied `label`/`preview`/`risk` are not bound to actual tool arguments (`plugins/mail-calendar/server.py:91-105` truncates preview while keeping full body).
- `BRIEF_N` is process-local and restarts at `0`, causing cross-bot SQLite UPSERT overwrites without updating relational owner (`agentcore/src/turn.rs:3737-3742`; `appd/src/store.rs:512-513,2270-2295`).
- Error handlers revert failed/lost-reply plugin dispatches back to `Pending`, permitting duplicate external sends (`appd/src/core.rs:2023-2066`; `appd/src/plugins.rs:1013-1032`).
- Supervised plugin workers are cached by plugin ID alone, and directory installs record an empty SHA (`appd/src/plugins.rs:685-716,746-768,1106-1126`).

## Requirements

1. **Daemon-Owned Approval Transaction:**
   - Daemon owns initial `Pending` status (ignore/reject any model-supplied non-`Pending` status on deserialization).
   - Bind every action to immutable `(card_id, action_id, bot_id, conversation_id, revision)` — never synthetic generation `0` or "current conversation".
   - `edit` updates only allowed editable fields, increments `revision`, re-derives server-side preview and risk from final validated arguments, and **does not execute**; execution requires explicit final `Approve` bound to that exact `revision`.
   - Reject remote LAN settlement for effectful Brief actions and high-risk approvals across **both** `act_brief` and `answer` for v0.1.0; preserve one-shot hard-stops (`send_email`, etc.).
   - **Live authorization before every dispatch (builtin AND direct supervised plugin):** at final `Approve`, recheck live bot permissions, blocked tools, `Paused` state, `Token limit`, and applicable caller restrictions before claiming/executing.
2. **Crash Recovery, Lost Replies, Audit Durability & Migration:**
   - Execute an atomic `Pending → Executing` claim and write the durable approval log record **before dispatch**; if storage or audit write fails, abort without dispatching.
   - Dismissal transitions `Pending → Dismissed`. Define three post-dispatch outcomes: **`Completed`** (definitive success), **`Failed`** (definitive pre-effect refusal/error where no external effect occurred), and **`Uncertain`** (timeout, disconnect, lost reply while daemon is alive, or daemon restart during `Executing`).
   - **Never reset an ambiguous/lost-reply dispatch back to `Pending`** (neither at runtime nor on restart) and never infer completion from legacy `Approved` rows.
   - Assign globally unique UUID card IDs for all new cards. On upgrade migration of legacy `briefs` rows:
     - Quarantine any row whose relational `(bot_id, conversation_id)` conflicts with serialized ownership/provenance as non-executable.
     - Migrate **all legacy effectful plugin actions whose execution history cannot be established — including legacy `Pending` rows — to non-executable `Uncertain`** so an already-sent legacy action can never be re-dispatched after upgrade.
3. **Installation-Generation Worker Identity:**
   - Key supervised plugin workers by `(plugin_id, bot_id, workspace, install_generation_id)` (monotonic install generation, not manifest version or SHA alone).
   - Invalidate workers on plugin replacement/removal and reject Brief proposals referencing a superseded `install_generation_id`.

## Acceptance Criteria & Behavior-Only Tests

- Update contradictory legacy assertions in `appd/tests/plugin_first_e2e.rs:974-997` first (TDD).
- Behavioral tests prove:
  - Simultaneous `Approve` calls execute at most once.
  - `edit` does not execute; `Approve` on stale `revision` is rejected; `Approve` on current `revision` executes with server-derived preview/risk.
  - Policy revocation between proposal and final approval (tool blocked, bot paused, permission downgraded) prevents execution on both builtin and plugin paths.
  - Remote LAN `act_brief` and `answer` for effectful/high-risk actions are rejected.
  - Runtime lost-reply / plugin disconnect after dispatch settles to `Uncertain` (never resets to `Pending`).
  - Crash/restart during `Executing` recovers as `Uncertain`; failed approval-log write prevents dispatch.
  - Same-version plugin replacement across two bots isolates workers and rejects superseded proposals.
  - Legacy migration quarantines conflicting-ownership rows and migrates legacy `Pending` effectful plugin actions to non-executable `Uncertain` so an already-sent action cannot be re-sent.
- `make check` exits `0`.
