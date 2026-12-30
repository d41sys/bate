# WP7 — Verifiable Study Handoff & v0.1.0 Release Gate

**Priority:** P1  
**Depends on:** WP6  
**Crates / Paths:** `appd/src/roles.rs`, `roles/study.md`, `native/src/` (`Today` `Start Study` handoff), `appd/src/core.rs`, `window/bundle.sh`, `.github/workflows/ci.yml`  
**Independent Review Required:** No

## Objective

Complete the flagship daily loop with a verifiable **Study** handoff from `Today` (supporting optional DeepTutor via MCP) that persists learning notes exclusively through WP6 Diff-Approval, and lock the `v0.1.0` signing & exact-artifact release gate.

## Current Defects on `bcf9aca`

- No dedicated `Study` starter role or `Start Study` handoff from `Today` (`roles/` has no `study.md`; `recipes/research-scout.md:8-12` writes directly without diff approval).
- `.github/workflows/ci.yml:37-39,55-69` auto-rebuilds and publishes an ad-hoc bundle on `v*` tags after `check` alone, so an accepted artifact is not guaranteed to be the published artifact.

## Requirements

1. **Deterministic Study Handoff (Builtin-Engine Briefs Only):**
   - Register a built-in `Study` role (`roles/study.md` + `appd/src/roles.rs`) running on the builtin engine.
   - Add **Start Study** on `Today` Brief items (extending WP5): routes the selected topic from any builtin-engine Brief (e.g. `Planner`) into the dedicated builtin `Study` bot/conversation using a bounded, untrusted-data context schema with explicit provenance (`source_bot_id`, `card_id`, `topic_title`, bounded snippet) — **excluding** unrelated mail bodies, tool action arguments, and secrets. External-engine Brief ingestion is explicitly out of scope for v0.1.0.
2. **Optional DeepTutor MCP & WP6-Only Persistence:**
   - Support optional **DeepTutor** via the existing MCP `Connector` interface under normal connector permissions (no dedicated runtime, fork, or mandatory dependency).
   - Output structured Markdown learning notes (summary, sources/provenance, follow-up/review questions) submitted **exclusively** through WP6 Diff-Approval.
3. **Signing Tier & Exact Accepted Artifact Gate:**
   - Select one of three distinct signing tiers before clean-Mac acceptance: (a) **Ad-hoc**, (b) **`Bate Dev` self-signed certificate** (certificate-backed peer auth for personal Mac daily use), or (c) **Apple Developer ID + notarization** (public release) (`proto/src/signer.rs:5-7,158-168`; `window/bundle.sh:10-13,30-39,54,99-115`).
   - Update `.github/workflows/ci.yml` so pushing a `v*` tag never auto-rebuilds/publishes an unaccepted ad-hoc bundle; record the SHA-256 digest of the clean-Mac accepted artifact and install/publish that exact artifact without rebuilding or re-signing.

## Acceptance Criteria & Behavior-Only Tests

- Automated tests (`native/tests/power_panels.rs`, `appd/tests/service.rs`) prove:
  - `Start Study` context isolation (zero leaked mail bodies, tool action arguments, or secrets).
  - Configured DeepTutor MCP connector is invoked under normal connector permissions; absent, denied, and unavailable configurations degrade cleanly.
  - Generated Markdown notes contain structured summary/sources/questions and are submitted exclusively through WP6 Diff-Approval.
- `make check` + both PR checks exit `0`.
- Clean-Mac recorded walkthrough of the exact signed artifact (SHA-256 recorded) with real Mail/Calendar Automation and a disposable Obsidian vault passes end-to-end:
  **Morning Brief → `Today` → `Start Study` → diff review → Approve → open note in Obsidian → Undo** (with and without DeepTutor).
