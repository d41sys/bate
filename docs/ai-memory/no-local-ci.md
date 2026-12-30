---
name: no-local-ci
description: "In bate, never run the CI checks locally; push and let GitHub Actions check"
metadata:
  node_type: memory
  type: feedback
  originSessionId: a7786cc1-7e03-4af6-88bf-b39935cb9085
  modified: 2026-11-16T12:53:32.396Z
---

In `d41sys/bate`, never run CI locally. Push the branch and read the result from GitHub Actions (`.github/workflows/ci.yml`: `npm ci && npm run build && npm test`, `cargo fmt --all --check`, `cargo clippy`, `cargo test`).

**Why:** The user said on 2026-11-16, mid-task: "never run local CI, remove all, and move to github CI/CD". This came right after I reported that the earlier omp session had run `cargo test` 337 times, `cargo clippy` 166 times and `cargo fmt` 254 times locally. My interpretation of the reason: the laptop is short on disk (about 8 GB free) and the user does not want the load; the user did not state a reason.

**How to apply:** No local `cargo test`, `cargo clippy`, `cargo fmt --check` or `npm test` in this repo. Verify through the PR's GitHub checks. The repo had no local hooks or CI scripts to remove (checked 2026-11-16). Allowed locally (user's answer, 2026-11-16): `cargo fmt --all` (rewrites files) and `cargo build` (compile only). The user also chose to keep `target/`.
