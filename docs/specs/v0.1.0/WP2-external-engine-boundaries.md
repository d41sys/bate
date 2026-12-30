# WP2 — External-Engine Safety Boundaries (ACP & Direct CLI)

**Priority:** P0  
**Depends on:** None  
**Crates / Paths:** `agentcore/src/acp.rs`, `agentcore/src/cli.rs`, `appd/src/core.rs`, `appd/src/limit.rs`, `appd/src/mcp_bridge.rs`, `native/src/bot_settings_engine.rs`  
**Independent Review Required:** Yes (sandbox boundaries, MCP bridge auth, cancellation)

## Objective

Establish honest, enforced capability boundaries across ACP and all five direct CLI adapters, bind MCP bridge authority to individual active turns and requests, close cancellation races, and make CLI session resume restart-safe.

## Current Defects on `bcf9aca`

- ACP requires `wholeDisk=true` (bypassing `sandbox-exec` and network limits, `appd/src/limit.rs:590-611`); ACP's independent tools are instruction-constrained in Plan while daemon-mediated calls have a Plan denial gate (`appd/src/core.rs:14916-14941`) and OpenCode refuses Plan (`agentcore/src/cli.rs:790-800`).
- Direct CLI Seatbelt is conditional on `wholeDisk=false` (`appd/src/core.rs:7625-7636`); Claude Act uses `acceptEdits` and extra CLI args append after adapter safety flags (`agentcore/src/cli.rs:819-910`); UI notice overstates enforcement (`native/src/bot_settings_engine.rs:148-162`).
- Connector name `bate` is unreserved (`agentcore/src/cli.rs:779-781`, `appd/src/core.rs:7644-7679,18448-18458`).
- Bridge auth checks `engine_generation` (which spans multiple turns) rather than active turn + request ownership (`appd/src/mcp_bridge.rs:169-203`, `appd/src/core.rs:11406-11437`) and omits delegated-caller permission intersection (`appd/src/core.rs:11485-11497`).
- Cancellation races: CLI abort can arrive before child PID publication (`agentcore/src/cli.rs:918-937,1130-1157`); ACP blocking writes stall cancellation deadlines (`agentcore/src/acp.rs:1165-1173,2407-2426`); Abort/timeout/disconnect skip full bridge cancellation (`appd/src/mcp_bridge.rs:620-649`, `appd/src/core.rs:7555-7568,12098-12139`).
- Actual CLI vendor session ID lives only in memory and unfinished CLI tool calls close as successful (`agentcore/src/cli.rs:966-980,1063-1109`).

## Requirements

1. **Per-Engine Capability Matrix & Pre-Launch Validation:**
   - Explicitly declare and enforce capabilities (disk/network confinement, Plan enforcement, bridge availability, diff/undo, resume) separately for **ACP** and all five direct CLI adapters (**Claude**, **Codex**, **Pi**, **Omp**, **OpenCode**).
   - Reject user-supplied extra args that override adapter safety/permission flags before launch; refuse launching incompatible engines against protected vaults (WP6).
   - Update `native/src/bot_settings_engine.rs` so whole-disk ACP is clearly labeled as an explicitly trusted engine with no Seatbelt/network confinement.
2. **Per-Turn & Per-Request Bridge Authority:**
   - Reserve synthetic `bate` bridge identity; require daemon-issued bridge configuration.
   - Bind bridge tokens to `(engine_generation, turn_id)` and revoke immediately on turn end, Abort, timeout, disconnect, or policy revocation — covering tools, scoped-secret resolution, events, and pending approvals.
   - Apply full live connector, Plan, and delegated-caller permission intersection on every bridge call, and recheck permissions at approval settlement; reject delayed requests/results after revocation.
3. **Bounded Cancellation & Reliable CLI Resume:**
   - Close CLI post-spawn PID-publish abort race; bound ACP transport writes (including cancellation writes, `2s` deadline) so deadlines always fire; explicitly distinguish cooperative ACP `session/cancel` from forced process-group cleanup (`SIGKILL` after `5s` grace).
   - Persist vendor CLI session IDs for vendor-ID adapters; verify restart/reopen separately for vendor-ID adapters vs Pi/Omp file-backed sessions (including two new conversations after restart).
   - Never close unfinished CLI tool calls as successful.

## Acceptance Criteria & Behavior-Only Tests

- Replace contradictory post-turn bridge execution assertions in `appd/tests/service.rs:23019-23025,23105-23147`.
- Tests in `agentcore/tests/acp.rs`, `agentcore/tests/backends.rs`, and `appd/tests/service.rs` prove:
  - Safety-flag override args are rejected pre-launch; reserved `bate` connector name cannot be spoofed.
  - Bridge calls fail after turn completion, Abort, timeout, disconnect, or policy revocation; delegated-caller intersection is enforced.
  - Abort during CLI startup, stalled ACP I/O, or pending bridge approval terminates child process groups with zero orphans or reusable bridge authority.
  - Restart/reopen resumes the exact right session for both vendor-ID adapters and Pi/Omp file-backed sessions (including two new conversations after restart); unfinished CLI tools are not marked successful.
- `make check` exits `0`.
