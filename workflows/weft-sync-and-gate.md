# Workflow: `weft-sync-and-gate`

Keeps `d41sys/bate` synchronized with `d41sys/weft` `main` and measures `weft`'s standalone-package health scorecard on the exact same build — producing one review-ready PR and one tight Brief instead of separate sync and benchmark loops.

## Scope

- **Owns**: Detecting new commits on `d41sys/weft` `main`, bumping `bate/native/Cargo.toml` in an isolated worktree, adapting minor API changes, running the full `bate` gate, measuring `weft` package & memory budgets, opening/updating a draft PR, and posting one decision-ready Brief.
- **Does NOT own**: Merging the PR, modifying `d41sys/weft` source code directly, or performing manual VoiceOver/IME checks (those belong to `backlog-and-handchecks`).

## Runner & Routine Configuration

- **Runner**: Bate (`Project: bate-ops`, `Bot: steward`).
- **Routine fields** (`proto::routines`):
  - `name`: `weft-sync`
  - `schedule`: `hourly`, `interval: 1` (real-time clock; missed slots > 6 h collapse automatically per `PROTOCOL.md`)
  - `chat`: `true` (manual trigger via `/run weft-sync`)
  - `precheck`: `workflows/bin/precheck-weft-sync.sh` (36 chars; well under 500-char limit)
  - `enabled`: `true`

## Persistent State

File: `${BATE_WORKFLOW_STATE_DIR:-$HOME/.local/share/bate-workflows}/weft-sync.json`

```json
{
  "last_attempted_sha": "b28cf8126e332967084bbcee699e7ca03ab61fc7",
  "last_pr_number": null,
  "baseline_metrics": {
    "weft_sha": "b28cf8126e332967084bbcee699e7ca03ab61fc7",
    "steady_footprint_mb": 97,
    "peak_footprint_mb": 369,
    "binary_size_mb": null,
    "crate_count": null,
    "weft_loc": null,
    "worst_scroll_frame_ms": null
  }
}
```

- **First run**: If the state file does not exist, read the current `rev` from `/Users/d41sy/code/bate/native/Cargo.toml` and initialize `baseline_metrics` from the known baseline above (`steady_footprint_mb: 97`, `peak_footprint_mb: 369`, others `null`).

## Trigger & Zero-Model Precheck

Script: `workflows/bin/precheck-weft-sync.sh` (timeout budget: `< 10 s`, hard cap 20 s).

Logic:
1. Extract pinned SHA from `native/Cargo.toml` (`grep -m1 'github.com/d41sys/weft' native/Cargo.toml | sed -E 's/.*rev = "([0-9a-f]+)".*/\1/'`).
2. Fetch remote `d41sys/weft` `main` HEAD SHA via `gh api repos/d41sys/weft/commits/main --jq '.sha'`.
3. If `pinned_sha == head_sha`, print `up to date (<short_sha>)` and exit `1` (skips run, zero tokens).
4. Read `last_attempted_sha` from `weft-sync.json`. If `last_attempted_sha == head_sha` AND an open PR with head branch `weft-sync-<short_sha>` (or label `weft-sync`) already exists for that SHA, print `already attempted <short_sha>` and exit `1`.
5. Fetch commit count & subjects between `pinned_sha..head_sha` via `gh api "repos/d41sys/weft/compare/${pinned_sha}...${head_sha}" --jq '"\(.ahead_by) commits\n" + ([.commits[-15:][] | "\(.sha[:7]) \(.commit.message | split("\n")[0])"] | join("\n"))'`.
6. Print a compact header (`PINNED=<pinned_sha>`, `HEAD=<head_sha>`, `AHEAD=<n>`, followed by the last ≤ 15 commit titles, capped `< 3.5 KiB`) and exit `0`.

## Execution Steps (Pushed Right)

When the precheck exits `0`, `steward` executes these steps in order before contacting the user:

1. **Create isolated worktree**:
   - `git fetch origin main`
   - Branch name: `weft-sync-<head_sha[:7]>`
   - Worktree path: `/Users/d41sy/code/bate-wt/weft-sync-<head_sha[:7]>`
   - `git worktree add -b weft-sync-<short> /Users/d41sy/code/bate-wt/weft-sync-<short> origin/main`
   - Set `CARGO_TARGET_DIR=/Users/d41sy/code/bate-wt/target-weft-sync-<short>` for all Cargo commands.
2. **Bump the pin**:
   - Replace every `rev = "<pinned_sha>"` on `d41sys/weft` entries in `native/Cargo.toml` with `rev = "<head_sha>"`.
   - Run `cargo update -p weft -p weft-gfx -p weft-md -p weft-platform -p weft-text`.
3. **Compile & adapt**:
   - Run `cargo check --workspace --all-targets`.
   - If compilation fails solely due to straightforward mechanical API renames/signature adjustments in `native/` (≤ 8 files touched, no behavioral redesign), apply the fixes and document each change.
   - If compilation fails due to a deep architectural break (> 8 files or ambiguous UX/API decision), **stop adaptation**, record exact compiler errors, skip PR push, update `last_attempted_sha`, and jump to **Checkpoint (Blocked Brief)**.
4. **Run the full repo gate** (`docs/agents/contract.md`):
   - `cd window/ui && npm ci && npm run build && npm test`
   - `cargo fmt --all --check`
   - `cargo clippy --workspace --all-targets --locked -- -D warnings`
   - `cargo test --workspace --locked`
   - Note: If native snapshot tests fail solely because `weft` intentionally improved layout/rendering, inspect the diff; do **not** blindly run `WEFT_UPDATE_SNAPSHOTS=1` — capture the failing test names and include them in the Checkpoint Brief for human confirmation.
5. **Measure the `weft` Package Scorecard** (release build, only if Step 4 compiles):
   - Build release binary: `cargo build --release -p native`.
   - **Binary size**: `stat -f%z "$CARGO_TARGET_DIR/release/native"` → MB (budget: `< 15 MB`).
   - **Crate count**: `cargo metadata --format-version 1 --locked | jq '.packages | length'` (or `cargo tree -p native --prefix none | sort -u | wc -l` for native-only closure; report both, budget `< 250` crates for native release).
   - **6,000-message memory check (macOS)**:
     - Launch `"$CARGO_TARGET_DIR/release/native" --messages 6000` against the made-up service in the background, wait 12 s, sample with `footprint <pid>` and `vmmap --summary <pid>`, capture **steady physical footprint (MB)** and **peak footprint (MB)**, then `kill <pid>` and verify termination.
     - Budgets: steady `< 100 MB`; flag regression if steady `> baseline + 10 MB` OR peak `> baseline + 25 MB`.
   - **Engine LOC**: Query `d41sys/weft` (via shallow clone into `/tmp/weft-loc-<short>` or cached checkout) counting non-test `.rs` lines across engine crates (`base`, `text`, `gfx`, `anim`, `edit`, `platform`, `core`, `md`, `kit`), budget `< 60,000` LOC; clean up temp clone immediately.
6. **Push & open Draft PR** (when gate passes):
   - Commit on branch `weft-sync-<short>` with a clear message (`native: bump weft to <short> (<N> commits)`).
   - `git push -u origin weft-sync-<short>`
   - Open (or update existing open `weft-sync-*`) **Draft PR** via `gh pr create --draft` with label `weft-sync` and the mandatory three sections from `docs/agents/contract.md`:
     - **Summary**: commit range, highlights of upstream `weft` changes, any API adaptations made.
     - **Evidence**: exact gate commands passed + Scorecard table comparing previous baseline vs new build (with ✅/⚠️ against budgets).
     - **Merge Danger**: snapshot changes (if any), perf/memory deltas, unverified manual macOS checks (VoiceOver/IME).
   - Update `weft-sync.json` atomically (`last_attempted_sha`, `last_pr_number`). Do **not** update `baseline_metrics` until the PR is actually merged into `main`.
7. **Post-merge housekeeping** (checked at the start of any future run):
   - If `last_pr_number` is now `MERGED` on GitHub: promote its metrics into `baseline_metrics`, prune its old worktree (`/Users/d41sy/code/bate-wt/weft-sync-*`) and delete its `CARGO_TARGET_DIR`.

## Checkpoint & Brief Format

Single checkpoint, pushed to the very end. Post **one Brief** in Bate (`steward` conversation) linking to the PR (no raw logs).

### Ready-for-Review Brief (≤ 15 lines)

```markdown
**weft sync ready:** `b28cf81` → `38084d9` (+127 commits) — [PR #NNN](https://github.com/d41sys/bate/pull/NNN)

- **Gate:** fmt, clippy, workspace tests, `window/ui` all green.
- **Adaptations:** 2 files touched (`native/src/view.rs`, `native/src/forms.rs`) for renamed `Table` props.
- **Scorecard vs baseline (budgets):**
  - Steady footprint (6k msgs): **94 MB** (−3 MB, budget `<100 MB` ✅)
  - Peak footprint: **362 MB** (−7 MB, still elevated ⚠️)
  - Release binary: **11.4 MB** (`<15 MB` ✅) | Crates: **218** (`<250` ✅) | Engine LOC: **48.2k** (`<60k` ✅)

**Decision needed:**
1. Merge PR #NNN
2. Request changes / hold
```

### Blocked Brief (≤ 12 lines)

```markdown
**weft sync blocked:** `b28cf81` → `38084d9` (+127 commits)

- **Blocker:** `<1-sentence cause: e.g. 14 compile errors after weft removed LegacyScroll API / 3 snapshot diffs in talk/>`
- **Worktree kept at:** `/Users/d41sy/code/bate-wt/weft-sync-38084d9`
- **Full error log:** `${STATE_DIR}/logs/weft-sync-38084d9.log`

**Decision needed:**
1. Tell me how to adapt (`<option A>` vs `<option B>`)
2. Approve snapshot update (`WEFT_UPDATE_SNAPSHOTS=1`)
3. Skip this SHA and wait for next `weft` commit
```

## Edge Cases & Failure Modes

- **Mac asleep / missed slots**: Bate collapses missed hourly slots into at most one run; precheck compares current `HEAD`, so intermediate commits are naturally batched.
- **Previous `weft-sync-*` PR still open**: If `weft` `main` moves again while an earlier sync PR is unmerged, reuse/rebase the existing open `weft-sync` PR branch instead of opening duplicate PRs.
- **Precheck network failure**: `gh api` fails → script exits non-zero → Bate records `skipped` (`reason: precheck`), no tokens burned, retries next hour.
- **Orphaned `native` benchmark process**: Always trap `EXIT` in the measurement subshell to `kill -9` the test PID if still alive.
- **Disk space**: Always remove merged `bate-wt/target-weft-sync-*` directories on the next run so release targets do not accumulate.

## Verification (Definition of Done for Implementer)

1. Run `workflows/bin/precheck-weft-sync.sh` when `native/Cargo.toml` matches `weft` `main` → exits `1` in `< 5 s`.
2. Run `workflows/bin/precheck-weft-sync.sh` against current `main` (127 commits behind `weft`) → exits `0`, prints `PINNED=`, `HEAD=`, `AHEAD=127`, output `< 4 KiB`.
3. Dry-run `/run weft-sync` on a sandboxed `BATE_WORKFLOW_STATE_DIR` → verifies worktree creation, gate execution, scorecard output, draft PR creation, and clean Brief formatting.
