# Notes on the User's World

Captured during `/loop-me` grilling sessions. Canonical terms and facts used across `workflows/*.md`.

## Scope

- Engineering and building loops around **`d41sys/bate`** (personal local Mac bot app) and **`d41sys/weft`** (personal standalone Rust GPU UI package).
- Broader personal/daily-life loops are out of scope for this workspace unless explicitly added later.

## Tools & Environment

- **Machine**: macOS (Apple Silicon).
- **Code & Forges**: Git, GitHub (`d41sys/*`) via `gh` CLI, Rust / Cargo (`rust-toolchain.toml` pinned), Node 24+ (`window/ui`).
- **Repositories**:
  - `d41sys/bate`: local checkout `/Users/d41sy/code/bate`; worktrees under `/Users/d41sy/code/bate-wt/`.
  - `d41sys/weft`: standalone GPU UI engine (`main` branch); pinned in `bate/native/Cargo.toml` (`rev = "..."`).
  - Reference peer: `anomalyco/rune` (`dev` branch), monitored for ideas/patterns relevant to `weft`.
- **Coding Agents**: Antigravity, Claude Code.
- **No external inbox/tracker integrations** (no Mail, Slack, Discord, Linear, Notion, etc.) unless a specific workflow calls for one.

## Primary Runner & Terminology

- **Primary runner**: **Bate** (local Mac bots running **Routines**).
- **Fallback runner**: **GitHub Actions**, used only when an always-on GitHub event needs to fire while the Mac is asleep.
- **Project & Bot topology**: One Bate **Project** (`bate-ops`, folder `/Users/d41sy/code/bate`) with one **Bot** (`steward`) owning the routines in `workflows/*.md`.
- **Runtime state directory**: `${BATE_WORKFLOW_STATE_DIR:-$HOME/.local/share/bate-workflows}` (outside git; one JSON file per workflow).
- **Canonical Bate terms** (from `GLOSSARY.md` & `PROTOCOL.md`):
  - **Bot**: named assistant with its own instructions, memory, permissions, and conversations.
  - **Project / Room**: shared folder + shared timeline for a group of bots.
  - **Routine**: prompt (1–8000 chars) a bot runs on a schedule, `after`, `watch`, `webhook`, or `chat` (`/run <name>`).
  - **Precheck**: zero-model `/bin/sh -c <command>` (max 500 chars, 20 s timeout, 4 KiB output) run before a routine; exit 0 runs the bot with output fenced as data, non-zero skips cleanly (`outcome: skipped`, `reason: precheck`).
  - **Watch**: zero-model periodic connector poll that fires a routine only when the answer SHA-256 changes.
  - **Check**: optional second no-tool model pass (`OK` / `FIX`) before a turn ends.
  - **Acceptance command**: shell command verifying delegated bot work (exit 0 = pass).
  - **Later turn**: one-shot `check_back` scheduled by a bot (1 min to 90 days).

## Checkpoint & Brief Surfaces

- **Local / operational decisions**: Tight, decision-ready **Brief** delivered in **Bate** (the `steward` conversation or `bate-ops` Room).
- **Code / roadmap decisions**: **Brief** delivered on **GitHub Pull Requests or Issues** using repo triage labels (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`).

## Repo Change Rules (from `docs/agents/contract.md`)

- Never edit `main` directly; work in a dedicated git worktree + branch from `origin/main` with its own `CARGO_TARGET_DIR` (removed after merge).
- Gate before push:
  1. `cd window/ui && npm run build && npm test`
  2. `cargo fmt --all --check`
  3. `cargo clippy --workspace --all-targets --locked -- -D warnings`
  4. `cargo test --workspace --locked`
- PR body sections: **Summary**, **Evidence**, **Merge Danger**.

## Restructured Loop Map

The original four candidate loops were consolidated into three non-overlapping workflows in `workflows/`:

1. [`workflows/weft-sync-and-gate.md`](workflows/weft-sync-and-gate.md) — Merges `weft` pin sync + `weft` package scorecard/perf measurement into one pipeline (one build, one PR, one late Brief).
2. [`workflows/rune-scout.md`](workflows/rune-scout.md) — Outward weekly radar on `anomalyco/rune` filtered against `weft`'s `ROADMAP.md` and open issues.
3. [`workflows/backlog-and-handchecks.md`](workflows/backlog-and-handchecks.md) — Inward issue triage across `d41sys/bate` and `d41sys/weft` plus batched macOS human-verification briefs.
