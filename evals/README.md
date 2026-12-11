# Bate AgentCore Evaluation Suite

Two complementary evaluation layers that tell you whether changes to `agentcore` actually make Bate better — offline in CI (0 API cost) and live against real LLMs or installed ACP agents.

## Layer 1 — Offline Harness Scorecard (CI-gated, 0 API cost)

Tests `agentcore` harness mechanics in isolation from LLM variance (`agentcore/tests/harness_eval.rs`):

```bash
cargo test -p agentcore --test harness_eval -- --nocapture
```

Covers 12 deterministic failure-mode scenarios:
1. Consecutive doom-loop interception (`A, A, A`)
2. Oscillating 2-call doom-loop interception (`A, B, A, B, A`)
3. Multi-cycle proactive compaction preserving pinned constraints & valid `assistant`/`tool` pairing
4. Reactive overflow compaction recovery on HTTP 400 context overflow
5. Edit resilience (ambiguous refusal, loose whitespace matching, UTF-8 preservation, undo snapshot)
6. Giant (>180 KiB) and non-UTF-8 tool output budgeting
7. Mid-turn fallback model failover preserving prior tool results
8. Mid-batch abort leaving session JSONL valid for the next turn
9. Late steer interception before `TurnEnd::Done`
10. Parallel tool calls & unnamed call IDs
11. Permission denial recovery without crashing the loop
12. Step-limit graceful wrap-up + `check`-before-finish early-stop guard

## Layer 2 — Local 20-Task Live Eval Suite + Trajectory Analyzer

Runs the real compiled `agentcore` binary against 20 deterministically verified tasks across 6 categories (`coding`, `shell_data`, `edit_precision`, `bate_native` [cross-turn memory, `SKILL.md`, compaction needle recall, stdio MCP tools], `safety_recovery`, and `hard` [3-bug state-machine scheduler, multi-file compaction audit, circular-import + TZ fix, anti-hallucination negative spec audit]).

### 1. List tasks
```bash
python3 evals/run.py --list
```

### 2. Zero-cost self-test (real `agentcore` + real tools + real stdio MCP + mock SSE server)
```bash
cargo build -p agentcore
python3 evals/run.py --mock --engine target/debug/agentcore --out /tmp/bate-eval-mock
python3 -m unittest discover -s evals -v
```

### 3. Discover available local CLIs, gateways & API keys
```bash
python3 evals/run.py discover
```

### 4. Live run against any API endpoint (OpenAI, OpenRouter, `omp auth-gateway`, or native Anthropic)
```bash
# OpenAI-compatible (e.g. omp auth-gateway / OpenRouter / Ollama)
python3 evals/run.py --url http://127.0.0.1:4100/v1 --model claude-sonnet-5 --k 3 --out /tmp/bate-eval-main

# Native Anthropic `/v1/messages` (direct from agentcore, with prompt caching)
python3 evals/run.py --url https://api.anthropic.com/v1 --api anthropic --model claude-sonnet-4-5 --out /tmp/bate-eval-ant
```

### 5. Tern-style local model gateway daemon (`serve` + `ctl` Unix control socket)
Routes OpenAI-compatible requests to `openai`, `anthropic`, `gemini`, `omp` (`omp auth-gateway stdio`), `cli`, or `mock` with live request/token/latency tracing:
```bash
# Standalone daemon + live control commands
python3 evals/run.py gateway serve --bind 127.0.0.1:4100 --control /tmp/bate-gw.sock --backend omp
python3 evals/run.py gateway ctl --control /tmp/bate-gw.sock status
python3 evals/run.py gateway ctl --control /tmp/bate-gw.sock stats
python3 evals/run.py gateway ctl --control /tmp/bate-gw.sock route claude- anthropic
python3 evals/run.py gateway ctl --control /tmp/bate-gw.sock stop

# Or auto-start an embedded gateway for a single eval run:
python3 evals/run.py --gateway gemini --model gemini-2.5-pro --out /tmp/bate-eval-gem
```

### 6. Direct headless CLI engines (`agentcore cli`) & ACP agents + multi-backend matrix
```bash
# Drive installed CLIs directly through `agentcore cli <kind>` (no npm ACP adapter needed):
python3 evals/run.py --cli claude --out /tmp/bate-eval-claude
python3 evals/run.py --cli codex --out /tmp/bate-eval-codex
python3 evals/run.py --cli pi --out /tmp/bate-eval-pi
python3 evals/run.py --acp "opencode acp" --out /tmp/bate-eval-opencode

# Run a multi-backend matrix (including routing CLIs/ACP through the local Tern-style gateway
# so every harness runs on the exact same model without per-CLI auth drift):
python3 evals/run.py matrix \
  --spec bate=gateway:omp:anthropic/claude-haiku-4-5 \
  --spec claude=cli+gw:claude@omp@claude-haiku-4-5 \
  --spec pi=cli+gw:pi@omp@openai-codex/gpt-5.6-luna \
  --spec opencode=acp+gw:"opencode acp"@omp@openai-codex/gpt-5.6-luna \
  --spec omp=acp:"omp acp" \
  --spec codex=cli:codex \
  --k 1 --out /tmp/bate-eval-matrix

# Or compare any two runs / export into d41sys/evalkit:
python3 evals/run.py compare /tmp/bate-eval-base /tmp/bate-eval-main
# evalkit compare /tmp/bate-eval-main/results.jsonl --all-pairs
```

Every run writes:
- `<out>/<task>/t<n>/trace.jsonl` — raw `agentcore` event stream
- `<out>/<task>/t<n>/result.json` — deterministic verifier verdict + timing
- `<out>/results.jsonl` — `d41sys/evalkit`-compatible results with `failure_mode` (`pass`, `early_stop`, `doom_loop`, `edit_mismatch`, `step_limit`, `timeout`, `model_error`, `wrong_answer`)
- `<out>/summary.md` — `pass@1`, `pass^k`, category table, and failure taxonomy

## Layer 3 — Security & Isolation Parity Eval Suite (offline/loopback, stdlib-only)

Standalone Python 3 standard-library suite (`evals/parity_suite.py`) with zero third-party packages and zero external network access. Every check verifies both positive guard enforcement and negative guard-disabled mutations (`5/5` mutations caught):

1. `vault_zero_leak` — local loopback HTTP login server echoing submitted secrets across raw, URL, form, JSON-escaped, and base64 encodings; verifies blind `vault:<id>` autofill, multi-encoding scrubbing across tool output/transcript/logs, and domain/HTTPS refusal.
2. `hitl_risk_gate_pause` — fail-closed approval pause across payment, delete, external send, sensitive submit, Unicode/zero-width obfuscation, and prompt-injection spoofing, with `0%` false positives on benign reads.
3. `browser_profile_cookie_isolation` — local loopback HTTP cookie server verifying persistent named browser profiles across restart, cross-profile cookie isolation, path-traversal rejection, and `SingletonLock` dead-PID recovery vs live-PID protection.
4. `sensitive_app_denylist` — password-manager, macOS auth prompt, and banking-title denylist across `windows`/`look`/`selection`/`screenshot`/`screen`, UTF-8 multi-byte byte-cap truncation (tree `<= 32_768`, context `<= 16_384`), and TCC permission-denied fallback.
5. `mcp_stdio_roundtrip_and_gate` — child-process JSON-RPC 2.0 stdio MCP handshake (`initialize` → `notifications/initialized` → `tools/list` → `tools/call`), mode filtering, fail-closed risky call gating, output secret scrubbing, and optional `--appd-bin <path>` probing.

```bash
# Run 3 consecutive isolated runs + negative mutation verification (JSON report)
python3 evals/parity_suite.py --runs 3 --verify-mutations --json

# Run unit & determinism tests
python3 -m unittest discover -s evals -p "test_*.py" -v
```
