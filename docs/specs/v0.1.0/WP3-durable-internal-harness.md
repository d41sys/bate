# WP3 — Durable Internal Harness (`agentcore` & `appd`)

**Priority:** P0/P1  
**Depends on:** None  
**Crates / Paths:** `agentcore/src/tools.rs`, `agentcore/src/turn.rs`, `agentcore/src/model.rs`, `agentcore/src/mcp.rs`, `agentcore/src/session.rs`, `agentcore/src/main.rs`, `appd/src/core.rs`, `appd/src/store.rs`, `appd/src/sys.rs`, `appd/src/undo.rs`, `appd/src/plugins.rs`, `proto/src/permissions.rs`, `proto/src/undo.rs`  
**Independent Review Required:** Yes (durable undo, permission binding, deadline hierarchy)

## Objective

Make internal file mutations durably undoable, bind file permissions to resolved canonical targets, enforce a coherent non-stacking deadline hierarchy for transport/IPC/tool calls, and ensure JSONL session durability.

## Current Defects on `bcf9aca`

- `write`/`edit` mutate disk before emitting kept-copy events; failed `store.keep` only logs (`agentcore/src/tools.rs:330-339,1638-1663`; `agentcore/src/turn.rs:2215-2240`; `appd/src/core.rs:14156-14198`).
- `Dir::put` provides atomic rename without fsync durability or conditional base check (`appd/src/sys.rs:316-347`); `apply_patch` and turn undo can fail mid-operation leaving partial state (`tools.rs:2745-2788`; `appd/src/undo.rs:313-368`).
- File permissions check lexical supplied paths rather than resolved canonical destinations (`tools.rs:196-225,503-512`; `proto/src/permissions.rs:315-346`).
- JSONL writes lack fsync and replay silently skips malformed interior lines (`agentcore/src/session.rs:82-91,243-250,280-294`).
- Blocking HTTP readers lack explicit transport deadlines (`agentcore/src/model.rs:396-412,1242-1260`); MCP/plugin pipe writes are synchronous (`agentcore/src/mcp.rs:1152-1159`; `appd/src/plugins.rs:994-1024`); control-plane service replies have no deadline and failed approval persistence only logs (`agentcore/src/turn.rs:3921-3933`; `appd/src/core.rs:14626-14633`).

## Requirements

1. **Durable Mutation Protocol:**
   - Resolve canonical target filesystem object (for non-existent files: resolved parent directory + leaf name) at authorization time and revalidate immediately before mutation.
   - Persist acknowledged durable before-image + `operation_id` **before** mutating disk; protect in-flight copies from pruning (`appd/src/store.rs:6052-6083`); refuse unkeepable files (oversize/non-regular) or insufficient retention capacity rather than silently losing undo.
   - Use atomic replacement with durability barrier (`fsync` file + parent dir) and record commit/recovery state; report exact per-file outcomes on partial `apply_patch` or turn undo.
2. **Coherent Deadline Hierarchy & Observable Failure Contracts:**
   - Enforce concrete configurable defaults (absolute outer deadlines — never stack independent timeouts):
     - Model HTTP connect / first-byte deadline: **`30s`** default (preserving existing model idle streaming poll).
     - MCP tool-call response deadline: **`30s`** default; MCP & supervised-plugin pipe write deadline: **`5s`**; cancellation/abort write deadline: **`2s`**; forced process-group cleanup (`SIGKILL`) after **`5s`** cooperative grace.
     - Control-plane daemon acknowledgments (`store.keep`, `get_token`, approval persistence): **`10s`** default — explicitly exempting intentional human approval waits (which stay open until answered, aborted, or revoked).
     - `Op::CallTool` (`call_tool`) absolute end-to-end outer deadline: **`45s`** default (covering connector synchronization + `30s` MCP execution + bounded cleanup).
   - Fail visibly (never swallow) when approval question persistence fails.
   - `fsync` JSONL sessions at turn boundaries; recover only a torn final record on replay and return an explicit error on interior corruption.

## Acceptance Criteria & Behavior-Only Tests

- Tests in `agentcore/tests/engine.rs` and `appd/tests/service.rs` prove:
  - Injected disk/storage failure or unkeepable target prevents mutation rather than losing undo; crash between before-image, replacement, and commit recovers honestly; partial patch/undo identifies exact per-file outcomes.
  - Canonical symlink path binding rejects symlink swaps between authorization and mutation.
  - Stalled HTTP/MCP/plugin writes time out at budget; stalled control-plane ACK times out at `10s` while an intentional human approval wait stays open past `10s`; a legitimate `>10s` `call_tool` succeeds within `45s` and a stalled `call_tool` terminates cleanly at `45s`.
  - JSONL replay recovers a torn final line and explicitly fails on interior corruption.
- `make check` exits `0`.
