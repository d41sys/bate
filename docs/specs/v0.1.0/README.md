# Bate `v0.1.0` Implementation Specs

Approved release-spec decomposition for **Bate `v0.1.0`** (**local-first Personal & Early-Lab Agent Control Plane** for macOS; reviewed and approved by `gpt-6.3-astra` in Round 4 against `main` @ `bcf9aca`).

**Release target:** One Mac, one owner, multiple bots, shared projects, optional external agents, and no mandatory cloud service or Discord configuration.  
**Flagship daily loop:** Wake up → open Bate's native `Today` Dashboard → `Start Study` (builtin `Study` bot + optional DeepTutor MCP) → review unified diff → approve → save note to Obsidian vault (with conflict-safe Undo).

## Slice Order & Dependency Graph

```mermaid
flowchart LR
  WP1["WP1: Secure Briefs (P0)"] --> WP4["WP4: Clean-Mac Brief (P1)"]
  WP1 --> WP5["WP5: Today Dashboard Foundation (P1)"]
  WP2["WP2: ACP/CLI Boundaries (P0)"] --> WP5
  WP4 --> WP5
  WP2 --> WP6["WP6: Protected Obsidian Diffs (P1)"]
  WP3["WP3: Durable Harness (P0/P1)"] --> WP6
  WP5 --> WP6
  WP6 --> WP7["WP7: Study Handoff & Release Gate (P1)"]
```

## Slice Index (Parent Tracker: [#741](https://github.com/d41sys/bate/issues/741))

| Slice | Issue | File | Crates / Paths | Needs 2nd Reviewer | Depends On |
|---|---|---|---|---|---|
| **WP1** | [#734](https://github.com/d41sys/bate/issues/734) | [WP1-secure-brief-transaction.md](WP1-secure-brief-transaction.md) | `proto`, `appd`, `agentcore` | Yes (authz, LAN, persistence) | — |
| **WP2** | [#735](https://github.com/d41sys/bate/issues/735) | [WP2-external-engine-boundaries.md](WP2-external-engine-boundaries.md) | `agentcore`, `appd`, `native` | Yes (sandbox, ACP/CLI, MCP bridge) | — |
| **WP3** | [#736](https://github.com/d41sys/bate/issues/736) | [WP3-durable-internal-harness.md](WP3-durable-internal-harness.md) | `agentcore`, `appd`, `proto` | Yes (durability, undo, permissions) | — |
| **WP4** | [#737](https://github.com/d41sys/bate/issues/737) | [WP4-clean-mac-morning-brief.md](WP4-clean-mac-morning-brief.md) | `appd`, `recipes`, `window/bundle.sh`, `native` | No | #734 (WP1) |
| **WP5** | [#738](https://github.com/d41sys/bate/issues/738) | [WP5-native-morning-dashboard.md](WP5-native-morning-dashboard.md) | `native`, `appd`, `proto` | No | #734, #735, #737 |
| **WP6** | [#739](https://github.com/d41sys/bate/issues/739) | [WP6-diff-approved-obsidian-notes.md](WP6-diff-approved-obsidian-notes.md) | `appd`, `native`, `plugins/notes-workspace`, `proto` | Yes (vault isolation, atomic writes) | #735, #736, #738 |
| **WP7** | [#740](https://github.com/d41sys/bate/issues/740) | [WP7-study-handoff-and-release-gate.md](WP7-study-handoff-and-release-gate.md) | `appd`, `native`, `roles`, `.github/workflows/ci.yml` | No | #739 (WP6) |

See [roadmap.md](roadmap.md) for deferred `v0.2+` tracks.

## Global Rules (Apply to Every Slice)

- Follow [`AGENTS.md`](../../../AGENTS.md), [`GLOSSARY.md`](../../../GLOSSARY.md), [`PROTOCOL.md`](../../../PROTOCOL.md), and [`docs/agents/contract.md`](../../agents/contract.md).
- Respect accepted ADRs ([`0001`](../../adr/0001-workplaces-are-separate-programs.md), [`0002`](../../adr/0002-projects-and-bots-are-both-top-level.md), [`0003`](../../adr/0003-the-window-draws-itself.md)).
- One git worktree and one branch per issue from `origin/main`; never edit the main checkout directly.
- Core thread (`Core::run` in `appd/src/core.rs`) never blocks on commands, downloads, connectors, models, or humans.
- Nothing is allowed that the person was not shown; outside text is bounded and marked as untrusted data; secrets never appear in frames, rows, logs, or prompts.
- Public text names no other product.
- Every slice ends with `make check` (`Makefile`) exiting `0` and focused behavioral tests covering every exit criterion.
