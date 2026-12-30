# Workflow: `backlog-and-handchecks`

Unified inward triage and human-verification batcher across `d41sys/bate` and `d41sys/weft`. Keeps issue queues clean (`needs-triage` / `ready-for-agent` / `ready-for-human`) and consolidates all macOS/device manual checks (`#77`, `#67`, `#68`, `PORTING.md`) into one short, actionable checklist whenever new human checks appear or you ask for them.

## Scope

- **Owns**:
  - Detecting newly opened, edited, or unlabeled issues across `d41sys/bate` and `d41sys/weft`.
  - Detecting closed/merged PRs that unblock a `ready-for-human` hand-check or make an open issue stale.
  - Producing one batched **Backlog & Hand-Check Brief** in Bate when actionable changes exist (or on demand via `/run handchecks`).
- **Does NOT own**: Writing feature code, closing issues unilaterally, or auto-assigning `ready-for-agent` without human sign-off on ambiguous issues.

## Runner & Routine Configuration

- **Runner**: Bate (`Project: bate-ops`, `Bot: steward`).
- **Routine fields** (`proto::routines`):
  - `name`: `handchecks`
  - `schedule`: `daily`, `08:30` (`Europe/Amsterdam`), `interval: 1`
  - `chat`: `true` (manual on-demand trigger via `/run handchecks` — bypasses delta suppression when invoked manually)
  - `precheck`: `workflows/bin/precheck-backlog.sh` (34 chars; under 500-char limit)
  - `enabled`: `true`

## Persistent State

File: `${BATE_WORKFLOW_STATE_DIR:-$HOME/.local/share/bate-workflows}/backlog.json`

```json
{
  "last_snapshot_hash": null,
  "last_brief_at": null,
  "issues": {
    "bate": {},
    "weft": {}
  },
  "snoozed_handchecks": {}
}
```

- `snoozed_handchecks`: map of `"repo#number"` → ISO date until which that hand-check is hidden from daily digests (still shown on explicit `/run handchecks`).

## Trigger & Zero-Model Precheck

Script: `workflows/bin/precheck-backlog.sh` (timeout budget: `< 10 s`, hard cap 20 s).

Logic:
1. Fetch compact open-issue + open-PR JSON for both repos in parallel:
   - `gh issue list -R d41sys/bate --state open --limit 100 --json number,title,labels,updatedAt,milestone`
   - `gh issue list -R d41sys/weft --state open --limit 100 --json number,title,labels,updatedAt`
   - `gh pr list -R d41sys/bate --state open --limit 30 --json number,title,isDraft,updatedAt`
   - `gh pr list -R d41sys/weft --state open --limit 30 --json number,title,isDraft,updatedAt`
2. Compute `sha256` over the concatenated canonical JSON.
3. Compare against `last_snapshot_hash` in `backlog.json`.
4. If identical, print `backlog unchanged` and exit `1` (skips run, zero tokens).
   - *Note*: When the user wants a fresh hand-check list even if nothing changed on GitHub, they invoke `/run handchecks` with `FORCE=1` (or a second chat-only routine `handchecks-now` with `chat: true` and no precheck — **implement both**: `handchecks` for scheduled delta runs, and `handchecks-now` (`chat: true`, no schedule, no precheck) so `/run handchecks-now` always renders the current checklist immediately).
5. If changed, save raw snapshot to `${STATE_DIR}/backlog-latest.json`, print a 1-line summary (`CHANGED old=<hash[:8]> new=<hash[:8]> bate_open=<N> weft_open=<M>`), and exit `0`.

## Execution Steps (Pushed Right)

When triggered, `steward` performs these steps before presenting the Brief:

1. **Diff against prior snapshot** (`backlog.json` vs `backlog-latest.json`):
   - Classify deltas into:
     - **Needs triage**: open issues with `needs-triage` OR no triage label at all (mapping `weft`'s `needs-a-person` label as equivalent to `ready-for-human`).
     - **Ready for agent**: open `ready-for-agent` issues (flag any that have been idle `> 7 days` or now have a blocking PR/issue resolved).
     - **Ready for human (Hand-checks)**: all `ready-for-human` (`bate`) and `needs-a-person` (`weft`) issues not currently snoozed.
     - **Stale / possibly closable**: open issues whose linked PR merged or whose recent commits already addressed them.
2. **Prepare exact verification steps for each hand-check**:
   - For each active hand-check item (e.g., `bate#77`, `bate#28/#29/#34/#36`, `weft#67` IME, `weft#68` VoiceOver), extract the exact 1–2 line macOS test procedure from the issue body / `PORTING.md` so the human can execute them back-to-back in one 10-minute session without hunting through issue threads.
3. **Prepare proposed label edits (do not apply automatically unless unambiguous)**:
   - Unambiguous hygiene (e.g. an open issue with 0 triage labels): propose the exact `gh issue edit` command in the Brief; apply only after human replies `apply`.
4. **Save full report** to `${STATE_DIR}/briefs/backlog-<YYYY-MM-DD>.md` and atomically update `backlog.json` with `last_snapshot_hash` and `last_brief_at`.
5. **Suppress trivial churn**:
   - On scheduled runs (not `/run handchecks-now`), if the only change was a timestamp/comment update that neither adds a triage item, changes a hand-check, nor unblocks work, update `last_snapshot_hash` and end silently without interrupting the user.

## Checkpoint & Brief Format

Delivered in Bate (`steward` conversation).

```markdown
**Backlog & Hand-Checks (2026-12-04)** — `bate`: 7 open | `weft`: 23 open

### Triage Needed (1)
- `weft#175` (unlabeled) — Linux GPU memory segfault → recommend `ready-for-agent`

### Batched macOS Hand-Checks (next 10-min session)
1. **`weft#67` (IME):** Open `weft-gallery` → type Japanese/dead-key in field → confirm marked text commits cleanly.
2. **`weft#68` (VoiceOver):** Enable VoiceOver (`Cmd+F5`) on `bate/native` → navigate sidebar & chat rows → verify labels/roles.
3. **`bate#77` (Release checks):** Remaining checklist items (linked: [bate#77](https://github.com/d41sys/bate/issues/77)).

### Agent Queue Snapshot
- `bate#355` (native window, active), `bate#167` (macOS code-sig bug, ready), `weft#83/#84` (frame clock / paint reuse).

**Reply to act:** `apply triage` · `done <repo#N>` (posts result & closes/comments) · `snooze <repo#N> 7d`
```

### Post-Checkpoint Actions (only after human replies)
- `apply triage`: executes the proposed `gh issue edit --add-label ...` commands and confirms.
- `done <repo#N> [note]`: posts a concise evidence comment on `<repo#N>` (and closes it only if the user explicitly says `close <repo#N>`).
- `snooze <repo#N> <Nd>`: writes expiry date to `snoozed_handchecks` in `backlog.json`.

## Edge Cases & Failure Modes

- **Label vocabulary drift between repos**: `bate` uses `docs/agents/triage-labels.md` (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`), whereas `weft` currently uses `engine` and `needs-a-person`. Treat `weft`'s `needs-a-person` as `ready-for-human` without forcing a label rename unless the user requests one.
- **Chat-triggered immediate run**: Because Bate runs a routine's `precheck` even on `/run` (`PROTOCOL.md`, §Before a run starts), defining the companion chat-only routine `handchecks-now` (identical prompt, `chat: true`, no `schedule`, no `precheck`) guarantees `/run handchecks-now` never gets skipped when the backlog hash hasn't changed.
- **GitHub API unreachable**: Precheck exits non-zero → run is skipped cleanly, zero tokens used.

## Verification (Definition of Done for Implementer)

1. Run `workflows/bin/precheck-backlog.sh` twice consecutively with no GitHub changes → first exits `0`, second (after saving hash) exits `1` in `< 5 s`.
2. Modify `last_snapshot_hash` in `backlog.json` → next precheck exits `0` and writes `${STATE_DIR}/backlog-latest.json`.
3. Trigger `/run handchecks-now` → renders the exact Brief format covering both `d41sys/bate` and `d41sys/weft`, modifies **0** GitHub labels before human confirmation.
4. Reply `snooze bate#28 7d` → writes snooze entry to `backlog.json` and omits `bate#28` from the next scheduled Brief while keeping it available on `/run handchecks-now`.
