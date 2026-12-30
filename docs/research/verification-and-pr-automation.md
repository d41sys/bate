# Verification & Automated Feature-Development / PR Workflows

Primary-source research on how leading autonomous engineering teams and peer bot/agent repositories verify changes and automate the Issue → PR → Merge loop, followed by a tailored adoption plan for `d41sys/bate`.

All claims below come from direct inspection of live public repositories via `gh api`, official first-party engineering publications, and `d41sys/bate`'s own workspace files (audited on 2026-12-04).

---

## Primary Sources Verified

### First-Party Engineering Architectures
- **OpenAI** — *Harness engineering: leveraging Codex in an agent-first world* ([openai.com/index/harness-engineering/](https://openai.com/index/harness-engineering/))
- **Stripe** — *Minions: Stripe's one-shot, end-to-end coding agents*, [Part 1](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents) and [Part 2](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents-part-2)
- **Anthropic** — *Building effective AI agents* ([resources.anthropic.com/building-effective-ai-agents](https://resources.anthropic.com/building-effective-ai-agents)), *Claude Code Best Practices* ([code.claude.com/docs/en/best-practices](https://code.claude.com/docs/en/best-practices)), and *Claude Code Hooks* ([code.claude.com/docs/en/hooks](https://code.claude.com/docs/en/hooks))
- **GitHub** — *Automate repository tasks with GitHub Agentic Workflows* ([github.blog/ai-and-ml/automate-repository-tasks-with-github-agentic-workflows/](https://github.blog/ai-and-ml/automate-repository-tasks-with-github-agentic-workflows/)) and *GitHub Copilot coding agent 101* ([github.blog/ai-and-ml/github-copilot/github-copilot-coding-agent-101-getting-started-with-agentic-workflows-on-github/](https://github.blog/ai-and-ml/github-copilot/github-copilot-coding-agent-101-getting-started-with-agentic-workflows-on-github/))

### Peer Bot & Agent Repositories Inspected
| Repo | Stack | Notable Verification & PR Automation Files Inspected |
|---|---|---|
| `zeroclaw-labs/zeroclaw` | Rust + Web | `clippy.toml`, `deny.toml`, `tests/test_architecture.rs`, `tests/architecture/{auth_boundary,rpc_proto_boundary}.rs`, `fuzz/fuzz_targets/`, `.github/workflows/pr-risk-labeler.yml` |
| `openai/codex` | Rust (`codex-rs`) + TS | `codex-rs/clippy.toml`, `codex-rs/deny.toml`, `.github/workflows/{rust-ci,cargo-deny,repo-checks,blob-size-policy}.yml` |
| `can1357/oh-my-pi` | Rust + TypeScript (Bun) | `Cargo.toml` (`[workspace.lints.clippy]`), `deny.toml`, `.fallowrc.jsonc`, `AGENTS.md`, `.github/workflows/ci.yml` |
| `nightly-labs/openbot` | TypeScript (Electron) | `biome.json`, `tools/biome/anti-slop/rules/*.grit`, `scripts/debt-ratchet.ts`, `scripts/agent-context-budget.ts`, `.github/workflows/{norbiai-review,contribution-policy}.yml` |
| `CopilotKit/OpenBot` | TypeScript + Tauri | `.github/workflows/{security_zizmor,security-floor,ci-watch,merge-queue-sweep}.yml` |
| `openclaw/openclaw` | TypeScript + Swift/Kotlin/Rust | `package.json` (`check:*` scripts), `scripts/ci-baseline-ratchets.mts`, `scripts/check-agents-md-size.mts`, `.github/workflows/{pr-ci-sweeper,real-behavior-proof}.yml` |
| `anomalyco/opencode` | TypeScript + Rust CLI | `.github/workflows/{triage-slop,triage-pr-standards,check-bot-scope}.yml` |
| `github/gh-aw` | Go + Actions/Markdown | `.architecture.yml`, `.github/workflows/{pr-specification-reviewer,pr-code-quality-reviewer,pr-finisher,actions-aw-lint-rule-minter,glossary-maintainer}.md` |
| `HKUDS/nanobot` | Python + TUI | `verification/`, `.github/workflows/native-acceptance.yml` |

---

## A. Verification Techniques

Across both peer Rust/TS bot repos and frontier engineering write-ups, the central lesson is identical: **prose rules decay under agentic throughput; mechanical checks do not.** OpenAI's *Harness engineering* post frames the engineer's job as turning taste, boundaries, and repeated review corrections into deterministic checks that run fast enough for agents to self-correct before opening a PR.

### 1. Structural & Architectural Lints (Zero-Runtime Enforcement)

| Technique | Primary-Source Examples | What It Catches |
|---|---|---|
| **Compiler-enforced banned APIs (`clippy.toml`)** | `zeroclaw-labs/zeroclaw` (`clippy.toml`) bans `tracing::*`, `log::*`, `std::dbg`, `anyhow::anyhow`, `tokio::spawn`, and `std::env::set_current_dir` with messages naming the exact sanctioned wrapper; `openai/codex` (`codex-rs/clippy.toml`) bans direct `sqlx::Pool::connect*` / `Connection::connect*` to force every SQLite pool through `codex-state`'s shim. | Prevents agents from bypassing structured logging, DB wrappers, or introducing process-wide CWD races under `cargo test` — zero extra dependencies, enforced by `cargo clippy -- -D warnings`. |
| **Workspace architecture-invariant tests** | `zeroclaw-labs/zeroclaw` (`tests/test_architecture.rs` + `tests/architecture/`) compiles 12 fast Rust tests checking invariants invisible to `rustc`: `auth_boundary.rs` verifies config-admin routes live inside `config_admin_router` and session RPCs call `authorize_session_owner`; `rpc_proto_boundary.rs` enforces strict Cargo dependency allowlists on `zeroclaw-rpc-proto` and `zeroclaw-rpc-client`. | Catches layer-boundary creep, unauthenticated route placement, and forbidden crate edges as ordinary `cargo test` failures. |
| **AST / GritQL anti-slop lint rules** | `nightly-labs/openbot` (`biome.json`, `tools/biome/anti-slop/rules/*.grit`) loads 7 custom GritQL plugins: `no-module-mocking.grit` (forces dependency injection / faithful fakes over `vi.mock`), `no-known-value-widening.grit`, `no-object-parameters.grit`, `no-reflect-escapes.grit`, `no-unknown-returns.grit`, `no-unknown-type-aliases.grit`, `no-unsafe-dictionary-type.grit`. | Blocks classic LLM shortcuts (type-erasing to `unknown`/`any`, mocking away the unit under test) at lint time with actionable remediation text. |
| **One-way shrink ratchets** | `nightly-labs/openbot` (`scripts/debt-ratchet.ts`) fails **both** when a debt count exceeds the committed JSON baseline **and** when a count drops without committing the tightened baseline (`--write`). `openclaw/openclaw` (`scripts/ci-baseline-ratchets.mts`) runs parallel shrink-only ratchets across lint disables, assertion safety, env-var count, provider branching, timeout races, and SDK export surface. | Lets teams lock down legacy debt immediately (zero new violations) while ratcheting existing debt strictly downward over time. |
| **Context & instruction-file budgets** | `openclaw/openclaw` (`scripts/check-agents-md-size.mts`) enforces that every tracked `AGENTS.md` stays under `DEFAULT_BOOTSTRAP_MAX_CHARS` so agent harnesses never silently truncate rules; `nightly-labs/openbot` (`scripts/agent-context-budget.ts`) ratchets prompt/tool-catalog byte size; OpenAI *Harness engineering* keeps `AGENTS.md` as a ~100-line map pointing to modular docs. | Prevents "context rot" where bloated instruction files get clipped or crowd out task context. |
| **Supply-chain, dead-dep, blob & workflow security gates** | `openai/codex` runs `cargo-deny` (`.github/workflows/cargo-deny.yml`), `cargo shear --deny-warnings` (`rust-ci.yml:107`), `cargo-dylint` (`rust-ci.yml:152`), and a 512 KiB diff blob-size policy (`blob-size-policy.yml`). `zeroclaw-labs/zeroclaw` and `can1357/oh-my-pi` commit `deny.toml` (banning yanked/vulnerable/unlicensed crates). `CopilotKit/OpenBot` runs `zizmor` (`security_zizmor.yml`, `min-severity: low`) on `.github/workflows/**` to catch unpinned actions, template injection, and over-scoped tokens; `openclaw/openclaw` pins every `uses:` to a full 40-char commit SHA with `persist-credentials: false`. | Stops vulnerable crates, unused dependencies, accidental huge binaries in git history, and GitHub Actions supply-chain/injection bugs. |
| **Schema, protocol & docs drift checks** | `openclaw/openclaw` (`scripts/check-protocol-event-coverage.mjs`, `config:docs:check`, `check:base-config-schema`); `github/gh-aw` (`.architecture.yml` file/function LOC caps + `glossary-maintainer.md` + `pr-specification-reviewer.md`); `d41sys/bate` already leads here with `appd/src/store.rs:3375-3391` (`BOT_TABLES` SQLite pragma check), `native/tests/tokens.rs` (`tokens.css` ↔ Rust parity), and `window/ui/standin/standin.test.mjs` (every UI command has a stand-in answer). | Guarantees protocol docs, wire types, UI stand-ins, and DB schemas cannot silently diverge. |

### 2. Deterministic Testing, Replay, Fuzzing & Budgets

- **Zero-network faithful stand-ins & recorded transcripts**: Instead of brittle mocks, top bot repos run the real binary against local loopback servers replaying recorded wire transcripts. `d41sys/bate` already implements this at high fidelity in `agentcore/tests/engine.rs` (18 recorded transcripts in `agentcore/tests/recorded/` covering `cut-mid-stream`, `crlf-line-ends`, `midstream-error`, `think-tags-in-content`, `truncated-arguments`, etc.), `appd/tests/service.rs` (19,417 lines driving the real `appd` daemon over Unix socket with file-gate synchronization instead of sleeps), and `appd/tests/gate.rs` (426 lines testing OAuth PKCE/nonce/redaction against a local HTTP stand-in).
- **Structural + visual golden snapshots**: `d41sys/bate` pairs 225 `.tree` layout snapshots with 225 `.png` renders in `native/tests/snapshots/`, plus headless Chrome stand-in screenshots in light/dark and 1200/390px widths (`window/ui/standin/shots.mjs`). `workflows/weft-sync-and-gate.md:76` enforces the key anti-slop rule for snapshots: **agents must never blindly regenerate failing snapshots (`WEFT_UPDATE_SNAPSHOTS=1`) without human approval.**
- **Fuzzing untrusted boundaries**: `zeroclaw-labs/zeroclaw` maintains 5 targeted `cargo-fuzz` harnesses in `fuzz/fuzz_targets/`: `fuzz_command_validation.rs`, `fuzz_config_parse.rs`, `fuzz_provider_response.rs`, `fuzz_tool_params.rs`, and `fuzz_webhook_payload.rs`. Every parser that touches external or model-generated bytes gets a fuzz target.
- **Packaged-artifact & binary smoke verification**: `can1357/oh-my-pi` runs `omp --smoke-test` across compiled binary, source-link, and tarball installs (`AGENTS.md`, `scripts/install-tests/run-ci.sh`) after shipping worker crashes that unit tests missed; `HKUDS/nanobot` runs `.github/workflows/native-acceptance.yml` against built wheels/bundles; `nightly-labs/openbot` runs `scripts/verify-macos-package.ts` and `scripts/verify-update-artifacts.ts`.
- **Flake detection & CI time budgets**: `CopilotKit/OpenBot` (`.github/workflows/ci-watch.yml`) runs on `workflow_run` completion and automatically files or updates a `flaky-test` GitHub issue whenever a job fails then passes on the same commit, and a `ci-budget` issue whenever a job exceeds `.github/ci-budgets.json`.

### 3. Independent Fresh-Context Verification

- **Two-axis separated review**: Reviewing spec conformance and code standards in one prompt lets one axis mask the other. Both `github/gh-aw` (separate `.github/workflows/pr-specification-reviewer.md` and `pr-code-quality-reviewer.md`) and `d41sys/bate`'s own `.agents/skills/code-review/SKILL.md` run **Spec** and **Standards** in independent fresh-context reviewers with zero shared author history.
- **Base-branch policy isolation**: Anthropic's *Claude Code Best Practices* (`code.claude.com/docs/en/best-practices`) and `zeroclaw-labs/zeroclaw` (`.github/workflows/pr-risk-labeler.yml:42-60`) stress that review/policy rules must be loaded from the **trusted base ref** (`main`), never from the PR branch being evaluated, so an agent cannot weaken the check inspecting its own diff.
- **In-loop self-check & delegated acceptance**: `d41sys/bate` has two native primitives that map directly onto Anthropic's *Evaluator-Optimizer* pattern (`resources.anthropic.com/building-effective-ai-agents`):
  - **Check** (`GLOSSARY.md:21-23`): a second no-tool model pass (`OK` / `FIX`) before a turn finishes, with at most one fix retry.
  - **Acceptance command** (`GLOSSARY.md:25-27`): a deterministic shell command attached to `message_bot` delegation (`exit 0` = pass; non-zero feeds output back to the worker for one retry).

---

## B. Automated Feature Development & PR Creation (Issue → PR → Merge)

### 1. The Blueprint / Deterministic-Outer-Loop Pattern

Stripe's *Minions* architecture (1,300+ merged unattended PRs/week, [Part 1](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents) & [Part 2](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents-part-2)) proved the dominant pattern for reliable unattended engineering: **do not let an LLM orchestrate the entire lifecycle**. Instead, wrap bounded agentic turns inside a deterministic outer loop ("blueprint"):

1. **Deterministic precheck / hydration**: Fetch issue, check readiness labels & blockers, spin up isolated workspace, hydrate relevant context (Stripe does this via MCP *Toolshed* + directory-scoped rules; GitHub Agentic Workflows uses deterministic `pr-diff-data-fetch.md`; Bate uses zero-model **Prechecks** `≤ 500` chars / `≤ 20 s` that exit `1` when idle so polling burns **0 tokens**).
2. **Bounded agentic implementation**: Agent writes code and tests inside the isolated workspace.
3. **Deterministic fast local gate**: Sub-minute lint/format/unit gate runs automatically before any git push (Stripe runs `< 5 s` cached local linters; Anthropic uses Claude Code `PostToolUse` / `Stop` hooks to deterministically enforce checks; Bate runs its 4-command gate in `docs/agents/contract.md:33-40`).
4. **Capped retry loop & graceful escalation**: Stripe explicitly caps CI fix loops at **at most 2 rounds** because LLM fix rates drop sharply after round 2; on failure, the branch is preserved and handed to a human as a head start rather than burning tokens endlessly.
5. **Restricted "safe outputs" for PR publishing**: GitHub Agentic Workflows (`github/gh-aw`, `github.blog`) and Copilot coding agent give the agent read-only tokens by default and narrow write outputs (branch prefix `copilot/*`, draft PR creation, never self-approving or merging). Bate's `workflows/README.md:39-42` enforces the exact same separation: never edit `main`, never auto-merge, deliver a single late **Brief**.

### 2. Issue Triage & Spec-Readiness Gating

Unattended PR quality is bounded by ticket clarity. Leading teams enforce a hard readiness boundary before an agent touches code:
- **Explicit readiness states**: `d41sys/bate` already defines `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix` (`docs/agents/triage-labels.md`) plus native GitHub blocking dependencies (`docs/agents/issue-tracker.md:11-12` — 0 open blockers = startable).
- **Slop & scope gates**: `anomalyco/opencode` enforces automated PR standards (`triage-pr-standards.yml`), bot-scope limits (`check-bot-scope.yml`), and an explicit `slop` close/scrub workflow (`triage-slop.yml`). `nightly-labs/openbot` (`contribution-policy.yml`) gates external PRs against approved issues. `openclaw/openclaw` (`real-behavior-proof.yml`) checks that PR bodies include real-behavior evidence.
- **PR risk classification**: `zeroclaw-labs/zeroclaw` (`pr-risk-labeler.yml`) deterministically inspects changed paths and diff characteristics against `.github/risk-labeler.yml` to classify risk and security domains without trusting PR code.

### 3. Isolated Execution (Worktrees, Build Isolation & Sandboxing)

- **Cloud devboxes vs. local worktrees**: Stripe runs each Minion in a disposable EC2 devbox; GitHub Copilot coding agent runs inside ephemeral GitHub Actions runners. For a local-first Mac workflow, Anthropic's Claude Code (`claude --worktree <name>` / subagent `isolation: worktree`) and `d41sys/bate` (`docs/agents/contract.md:7-8`) achieve the same isolation locally via **one git worktree + one branch from `origin/main` + one dedicated `CARGO_TARGET_DIR` per issue**, pruned after merge.
- **Process sandboxing**: Bate already wraps bot execution in macOS `sandbox-exec` (`appd/src/limit.rs`) and constrains `steward` to an explicit network allowlist (`workflows/README.md:23`), matching GitHub Agentic Workflows' `network.allowed` frontmatter (`github/gh-aw`).

### 4. Automated PR Authoring, Review-Fix & CI Recovery

- **Evidence-first PR templates**: Bate's `.agents/skills/pr/SKILL.md` and `docs/agents/contract.md:44-45` mandate **Summary** (diagram/diff-sketch + `Closes #N.`), **Evidence** (before/after commands or light/dark wide/narrow screenshots clearly labeled stand-in vs. real window), and **Merge Danger** (one-way vs. two-way door + blast radius).
- **Automated review-feedback finisher**: `github/gh-aw` (`.github/workflows/pr-finisher.md`) dispatches a bounded agent on an existing PR branch to apply trusted maintainer review feedback and re-verify checks, rather than requiring the human to check out the branch for mechanical nits.
- **CI infrastructure recovery**: `openclaw/openclaw` (`pr-ci-sweeper.yml`) repairs missing/dropped GitHub Actions PR runs; `CopilotKit/OpenBot` (`merge-queue-sweep.yml`) cancels orphaned merge-queue runs to prevent runner starvation.

### 5. Closing the Loop: Turning Recurring Review Findings into Permanent Checks

Every top autonomous team codifies the same ratchet from human feedback to code:
- **OpenAI *Harness engineering***: *"Add a linter rule or structural test for every convention you have corrected twice."*
- **GitHub `gh-aw`**: `.github/workflows/actions-aw-lint-rule-minter.md` literally runs a daily workflow that inspects recent PR review feedback + advisories and mints **one new evidence-backed AST lint rule** (requiring ≥ 2 confirmed occurrences or a published advisory; explicitly rejecting speculative style preferences).
- **`d41sys/bate`**: `docs/agents/contract.md:49-51` already states the exact hierarchy: *"When a review finds the same thing twice: Move the fix up: first into the code so the mistake cannot be made, else into a test or a lint that fails, else into this file. A reviewer's memory is the last place for a rule."*

---

## C. Recommended Technique Set Tailored to `d41sys/bate`

### 1. Audit: What Bate Already Does Exceptionally Well

Bate's current harness is already well ahead of most bot repositories:

| Strength | Exact Evidence in `d41sys/bate` |
|---|---|
| **Worktree + build-dir isolation** | `docs/agents/contract.md:7-9`, `workflows/README.md:39`, `workflows/weft-sync-and-gate.md:58-63` |
| **4-step deterministic local = CI gate** | `docs/agents/contract.md:33-40` mirrors `.github/workflows/ci.yml:18-22` (`window/ui` build+test, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace --locked`) plus Linux `agentcore` check (`ci.yml:25-29`) |
| **Zero-network deterministic replay & socket tests** | `agentcore/tests/engine.rs` + 18 wire fixtures in `agentcore/tests/recorded/`, `appd/tests/service.rs` (19,417 LOC, file-gate sync, no sleeps), `appd/tests/gate.rs` (426 LOC OAuth/redaction), `proto/tests/wire.rs` (oversize/malformed frames) |
| **Cross-layer contract & visual parity tests** | `appd/src/store.rs:3375-3391` (`BOT_TABLES` SQLite pragma parity), `native/tests/tokens.rs` (`tokens.css` ↔ Rust light/dark parity), `native/tests/snapshots/` (225 `.tree` + 225 `.png`), `window/ui/standin/standin.test.mjs` (every UI command has a stand-in answer) |
| **Closed LAN capability allowlist** | `appd/src/lan.rs:502-590` (`ALLOWED_OVER_LAN` + field guards blocking remote edits to `precheck`/`watch`/`check`) |
| **Zero-model Prechecks + pushed-right Briefs + perf/memory scorecard** | `workflows/README.md`, `workflows/weft-sync-and-gate.md` (6k-message `footprint`/`vmmap` budget `< 100 MB`, binary `< 15 MB`, `< 250` crates, `< 60k` LOC), `workflows/backlog-and-handchecks.md`, `workflows/rune-scout.md` |
| **Independent two-axis review + evidence-first PRs + Rule-of-Two** | `.agents/skills/code-review/SKILL.md` (parallel fresh-context Standards + Spec), `.agents/skills/pr/SKILL.md` (Summary / Evidence / Merge Danger), `docs/agents/contract.md:49-51`, native `Check` & `Acceptance command` (`GLOSSARY.md:21-27`) |

### 2. Concrete Gaps Identified in `d41sys/bate`

1. **Prose-only `contract.md` invariants with no mechanical teeth yet**: Several rules in `docs/agents/contract.md:15-21` are still enforced only by human/LLM review — e.g. no `tokio` in `appd`/`agentcore`/`helper`/`proto`, no blocking I/O or `thread::sleep` in `Core::run` (`appd/src/core.rs:946`), no `std::env::set_current_dir` in tests, no inline `style=` in `window/ui/src`, no forbidden product names in public UI text (`GLOSSARY.md`), and no unreviewed additions to `ALLOWED_OVER_LAN` (`appd/src/lan.rs:502`).
2. **Missing `clippy.toml`, `deny.toml`, and unused-dep / Actions security checks**: Bate has no `clippy.toml`, no `deny.toml`, no `cargo shear`, and `.github/workflows/ci.yml` uses floating tags (`actions/checkout@v7`, `actions/setup-node@v4`) without top-level `permissions: contents: read` or `zizmor` auditing.
3. **No automated Issue → PR feature-development Routine yet**: `workflows/` triages issues (`backlog-and-handchecks.md`) and syncs `weft` (`weft-sync-and-gate.md`), but nothing yet picks up an unblocked `ready-for-agent` issue, builds it in a worktree, runs two-axis fresh-context review + the local gate, opens a Draft PR, and handles bounded CI retries.
4. **No fuzzing or mutation testing on untrusted/security-critical boundaries**: `proto` JSONL frames, `agentcore/src/model.rs` SSE parser, `appd/src/lan.rs` HTTP/allowlist parser, and `appd/src/limit.rs` `sandbox-exec` profile generation are tested only with hand-authored cases.
5. **No packaged `Bate.app` post-bundle smoke check on PRs touching packaging/native** (`window/bundle.sh` only runs on `v*` release tags in `.github/workflows/ci.yml:34-50`).

---

### 3. Prioritized 3-Phase Adoption Roadmap for `d41sys/bate`

#### Phase 1 — Quick Wins (< 1 week, zero architectural bloat)

1. **Add workspace `clippy.toml` (`disallowed-methods` / `disallowed-macros`)** *(ZeroClaw + Codex pattern)*
   - Ban `std::env::set_current_dir` workspace-wide (prevents parallel `cargo test` CWD races, as in `zeroclaw-labs/zeroclaw/clippy.toml`).
   - Ban `std::dbg` and `std::thread::sleep` in `appd/src/core.rs` (or enforce via architecture test) so `Core::run` never blocks.
   - Add `[workspace.lints.clippy]` in root `Cargo.toml` (`can1357/oh-my-pi` pattern) for consistent lint levels across all 6 crates.
2. **Add a single Rust architecture-invariant test file (`appd/tests/architecture.rs` or `proto/tests/architecture.rs`)** *(ZeroClaw `tests/test_architecture.rs` pattern)*
   - Assert `tokio` does **not** appear in `appd/Cargo.toml`, `agentcore/Cargo.toml`, `helper/Cargo.toml`, or `proto/Cargo.toml` (`docs/research/technology/06-bate.md:7`).
   - Assert `window/ui/src` contains zero inline `style={{` / `style="` attributes (`docs/agents/contract.md:20`, with a shrink-only allowlist if any exist today).
   - Assert every command in `ALLOWED_OVER_LAN` (`appd/src/lan.rs:502`) is a known `PROTOCOL.md` command and flag any new command added to `appd` without an explicit LAN allow/deny test case (`docs/agents/contract.md:16`).
   - Assert `AGENTS.md` + `docs/agents/contract.md` stay under a concise char budget (`openclaw` `check-agents-md-size` pattern).
3. **Add `deny.toml` + `cargo-deny` + `zizmor` + SHA-pinned actions in `.github/workflows/ci.yml`** *(Codex + ZeroClaw + CopilotKit/OpenBot pattern)*
   - Pin `actions/checkout` and `actions/setup-node` to full commit SHAs with `persist-credentials: false` and top-level `permissions: contents: read`.
   - Add a fast `ubuntu-latest` job running `EmbarkStudios/cargo-deny-action` (vulnerabilities, yanked crates, Apache-2.0/MIT license compatibility) and `zizmorcore/zizmor-action` (`min-severity: low`) on `.github/workflows/**`.
4. **Add a `window/ui` anti-slop static check (no Biome migration required)**
   - Keep Bate's minimal Node/TS toolchain (`tsc --noEmit` + `node --test`); add one small `node --test` file in `window/ui/standin/` checking for `as any`, `@ts-ignore`, inline `style=`, and forbidden external product names from `GLOSSARY.md:21`.

#### Phase 2 — Automated Issue → PR Loop on `steward` (`workflows/issue-to-pr.md`)

Extend `bate-ops` / `steward` with a fourth workflow using Stripe's **deterministic blueprint** + Bate's **zero-model Precheck** + **single late Brief**:

1. **Zero-model Precheck (`workflows/bin/precheck-ready-issue.sh`, `≤ 20 s`)**:
   - Query `gh issue list -R d41sys/bate --state open --label ready-for-agent --json number,title,assignees,updatedAt`.
   - Filter out issues with open blockers (`gh api repos/d41sys/bate/issues/<n> --jq .issue_dependencies_summary.blocked_by == 0`, per `docs/agents/issue-tracker.md:12`), existing assignees, or an already-open PR referencing `#<n>`.
   - If none ready (or a `steward` feature PR is already open and awaiting review — cap WIP at **1** unattended PR at a time), exit `1` (0 tokens).
2. **Deterministic Outer Loop (Pushed Right)**:
   - Create isolated worktree `/Users/d41sy/code/bate-wt/issue-<N>` + `CARGO_TARGET_DIR=/Users/d41sy/code/bate-wt/target-issue-<N>` from `origin/main`.
   - **Agentic implementation step** (bounded turns): implement only what the issue's "What" specifies + tests.
   - **Deterministic local gate**: run all 4 commands from `docs/agents/contract.md:33-40` (max **2** fix attempts if the gate fails; if still red, keep worktree, log to `${STATE_DIR}/logs/issue-<N>.log`, post a **Blocked Brief**, and stop — Stripe's 2-round cap).
   - **Independent fresh-context verification**: run Bate's two-axis **Standards + Spec** review (`.agents/skills/code-review/SKILL.md` / Bate `Check` or a separate Reviewer Bot with `Acceptance command` = the 4-command gate) against the `origin/main...HEAD` diff and the original issue body. Fix high-severity findings once and re-run the gate.
   - **Visual evidence (if `window/ui` or `native` touched)**: run `npm run shots` (labeling output explicitly as stand-in) or inspect `native/tests/snapshots/` diffs without auto-updating snapshots.
   - **Open Draft PR**: `gh pr create --draft` with mandatory **Summary / Evidence / Merge Danger** sections (including explicit LAN capability decision if `appd`/`proto` changed), rebase check, and post **one decision-ready Brief** in Bate (`steward` conversation).
3. **Bounded CI-Heal & Review-Finisher (opt-in via human reply or `/run pr-finish <N>`)**:
   - Mirror `github/gh-aw`'s `pr-finisher.md` + Stripe's 2-round CI cap: if GitHub Actions CI fails on a `steward` Draft PR, allow at most **2** automated fix pushes before escalating to a human Brief. Never auto-merge.
4. **Quarterly / monthly "Rule-of-Two" ratchet pass**:
   - Inspect closed PR review comments from the last 30 days; whenever the same comment appeared twice, propose **one** concrete `clippy.toml` entry, architecture test, or `standin.test.mjs` assertion (the lightweight local equivalent of `gh-aw`'s `actions-aw-lint-rule-minter.md`).

#### Phase 3 — Deep Verification (Fuzzing, Mutation Testing, Flake/Perf Ratchets)

1. **Targeted fuzzing (`fuzz/` with `cargo-fuzz`)** *(ZeroClaw pattern)*
   - Add 4 small fuzz targets on untrusted input parsers: (a) `proto::read_frame` JSONL decoder, (b) `agentcore/src/model.rs` SSE/Responses stream parser, (c) `appd/src/lan.rs` HTTP request + frame parser, (d) `appd/src/limit.rs` `sandbox-exec` path/rule escaping. Run nightly (time-boxed 5 min/target) rather than blocking every PR.
2. **Scoped mutation testing (`cargo-mutants`) on security boundaries**
   - Run `cargo mutants --in-diff` (or nightly on `appd/src/lan.rs`, `appd/src/limit.rs`, `agentcore/src/turn.rs`) to prove tests actually kill mutations that weaken permission checks, LAN allowlists, or secret redaction.
3. **Packaged-app smoke check + CI flake/duration tracking**
   - Add a lightweight post-bundle smoke test on release/packaging PRs (inspired by `oh-my-pi`'s `omp --smoke-test` and `nightly-labs/openbot`'s `verify-macos-package.ts`): verify `Bate.app` code signature (`codesign --verify`), embedded binaries (`appd`, `agentcore`, `helper`), and clean startup/shutdown under a temp `APPD_HOME`.
   - Track test runtime + flake regressions inside `weft-sync-and-gate.md`'s existing scorecard JSON (or a lightweight `ci-watch` check inspired by `CopilotKit/OpenBot`), flagging any test that fails-then-passes on the same SHA.

---

### 4. What NOT to Adopt (Violates Bate's Simplicity / Local-First Contract)

| Pattern Seen in Peers | Why Bate Should Explicitly Skip It |
|---|---|
| **100+ GitHub Agentic Workflows (`github/gh-aw`) or 100+ CI YAML files (`openclaw/openclaw`)** | Extreme YAML/token/maintenance sprawl; Bate is a personal local-first Mac app whose primary runner is Bate itself (`NOTES.md:23`), with GitHub Actions strictly as fallback. |
| **Cloud devbox fleets (Stripe EC2 devboxes) or Docker-in-CI test matrices** | Bate is macOS-only by construction (`SMAppService`, `sandbox-exec`, Keychain, Accessibility, `weft` Metal; `06-bate.md:28`). Local git worktrees + dedicated `CARGO_TARGET_DIR` give clean isolation with zero cloud infrastructure. |
| **Heavy multi-tool JS lint stacks (Biome + Oxlint + Knip + Fallow + Stylelint + Playwright)** | `window/ui` is ~2.6k LOC of TypeScript/CSS with deliberately zero CSS/component frameworks (`06-bate.md:9,27`). Adding Biome/Playwright violates `docs/agents/contract.md:20` ("no new dependency") when `tsc --noEmit`, `node --test`, and headless Chrome `standin/shots.mjs` already cover it. |
| **Public-contributor slop-triage bots (`opencode`'s `triage-slop.yml`, `openbot`'s `contribution-policy.yml`)** | `d41sys/bate` has `"PRs as a request surface: no"` (`docs/agents/issue-tracker.md:23`) and is not fighting drive-by external PR volume. |
| **GitHub Merge Queue + merge-queue sweepers (`CopilotKit/OpenBot`)** | Single-maintainer / low-concurrency repo; rebasing on `origin/main` + running the gate again (`docs/agents/contract.md:46`) is simpler and avoids merge-group runner overhead. |
| **Blind auto-merge or auto-updating visual snapshots** | Directly contradicts `docs/agents/contract.md:47` ("Merged only when both checks of the pull request have run and passed, and after its diff was read") and `workflows/weft-sync-and-gate.md:76`. |
| **Nightly `cargo-dylint` compiler-plugin maintenance (`openai/codex`)** | Requires pinning a second nightly Rust toolchain and compiling rustc plugins (`rust-ci.yml:130,152`); `clippy.toml` + `tests/architecture.rs` capture 90% of the benefit on stable Rust with zero toolchain tax. |
