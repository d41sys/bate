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

## Layer 2 — Local 16-Task Live Eval Suite + Trajectory Analyzer

Runs the real compiled `agentcore` binary against 16 deterministically verified tasks across 5 categories (`coding`, `shell_data`, `edit_precision`, `bate_native` [cross-turn memory, `SKILL.md`, compaction needle recall, stdio MCP tools], and `safety_recovery`).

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

### 3. Live run against any OpenAI-compatible model endpoint (e.g. `omp` gateway, OpenAI, OpenRouter, Ollama)
```bash
python3 evals/run.py \
  --url http://127.0.0.1:4100/v1 \
  --model claude-sonnet-5 \
  --k 3 \
  --out /tmp/bate-eval-main
```

### 4. Compare Bate `agentcore` vs another commit OR vs an installed ACP agent (`claude-agent-acp` / `codex-acp`)
```bash
# Run an installed ACP agent on the exact same 16 tasks:
python3 evals/run.py --acp "claude-agent-acp" --out /tmp/bate-eval-claude

# Paired McNemar exact test + token/tool deltas:
python3 evals/run.py compare /tmp/bate-eval-base /tmp/bate-eval-main

# Or feed exported results.jsonl straight into d41sys/evalkit:
# evalkit compare /tmp/bate-eval-main/results.jsonl --all-pairs
```

Every run writes:
- `<out>/<task>/t<n>/trace.jsonl` — raw `agentcore` event stream
- `<out>/<task>/t<n>/result.json` — deterministic verifier verdict + timing
- `<out>/results.jsonl` — `d41sys/evalkit`-compatible results with `failure_mode` (`pass`, `early_stop`, `doom_loop`, `edit_mismatch`, `step_limit`, `timeout`, `model_error`, `wrong_answer`)
- `<out>/summary.md` — `pass@1`, `pass^k`, category table, and failure taxonomy
