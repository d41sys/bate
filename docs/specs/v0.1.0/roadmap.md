# Bate Roadmap (Post-`v0.1.0`)

`v0.1.0` delivers the trustworthy local-first **Personal & Early-Lab Agent Control Plane** on macOS (one Mac, one owner, Morning Dashboard, Study/Obsidian diff-approved workflow, hardened Brief/ACP/CLI/harness boundaries).

Items intentionally deferred out of `v0.1.0`:

## `v0.2.0` — Early-Lab & Daily Power-Ups
- **Monitor (Dry Run) mode across all routines & bots:** deny-by-default staged execution with durable `Proposed → Approved → Applying → Applied/Rejected/Expired/Unknown` lifecycle.
- **Account pooling & rate-limit rotation:** multi-account credential pools per provider with proactive header-based cooldown (building on `bcf9aca`'s existing multi-provider profiles and circuit breaker).
- **Personal Context Layer & Memory Sanitizer:** scoped read-only context sharing across bots and scheduled memory-hygiene proposals (diff-approved).
- **Optional context compression:** A/B-evaluated local/pluggable output shaping (e.g. Provence / `open_provence` or opt-in attention scorers) measured against `evals/`.
- **Channel `Later turn` & remote workflow polish:** persisted channel provenance for `check_back`, strict single-use expiring remote tokens, and Tailscale remote reach (`#36`).

## `v0.3.0` — Lab Workflows & Time Travel
- **Conversation time-travel & branching:** rewind + fork turns with atomic workspace checkpoints.
- **Diff-approved skill/prompt refinement:** lightweight experience-reflection proposals (human-approved diffs only, never self-editing guardrails).
- **External-engine Brief ingestion** (if needed): explicit MCP bridge tool + provenance + authorization for external engines.

## Post-`v0.3.0` — Enterprise Track (Option C)
- Headless Linux/Docker runner separation (`proto/` kept OS-agnostic).
- Policy-as-code engine (OPA/Cedar), SSO/OIDC (Okta/Entra), multi-user RBAC, and OpenTelemetry audit export.
