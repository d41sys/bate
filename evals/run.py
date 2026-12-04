#!/usr/bin/env python3
"""Bate AgentCore Local Eval Suite CLI.

Examples:
  # Self-test all 16 tasks against real compiled agentcore using the built-in mock LLM (0 API cost):
  python3 evals/run.py --mock --engine target/debug/agentcore --out /tmp/bate-eval-mock

  # Run live against any OpenAI-compatible model endpoint:
  python3 evals/run.py --url http://127.0.0.1:4100/v1 --model gpt-5.4 --k 1 --out evals/runs/main

  # Compare two runs (paired McNemar exact test + token/tool deltas):
  python3 evals/run.py compare evals/runs/base evals/runs/main
"""

from __future__ import annotations

import argparse
import os
import shlex
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from analyze import compare_runs, enrich_run
from driver import run_trial
from tasks import all_tasks


def _default_engine() -> Path:
    repo = Path(__file__).resolve().parent.parent
    for candidate in [
        repo / "target" / "release" / "agentcore",
        repo / "target" / "debug" / "agentcore",
    ]:
        if candidate.exists():
            return candidate
    found = shutil.which("agentcore")
    if found:
        return Path(found)
    return repo / "target" / "debug" / "agentcore"


def main() -> int:
    if len(sys.argv) >= 2 and sys.argv[1] == "analyze":
        if len(sys.argv) < 3:
            print("Usage: run.py analyze <run_dir>", file=sys.stderr)
            return 2
        rep = enrich_run(Path(sys.argv[2]))
        print(rep["summary_md"])
        return 0

    if len(sys.argv) >= 2 and sys.argv[1] == "compare":
        if len(sys.argv) < 4:
            print("Usage: run.py compare <run_a_dir> <run_b_dir>", file=sys.stderr)
            return 2
        print(compare_runs(Path(sys.argv[2]), Path(sys.argv[3])))
        return 0

    p = argparse.ArgumentParser(description="Run Bate AgentCore deterministic eval suite.")
    p.add_argument("--list", action="store_true", help="List available tasks and exit.")
    p.add_argument("--mock", action="store_true", help="Run with built-in deterministic mock LLM (0 API cost).")
    p.add_argument("--engine", type=Path, default=_default_engine(), help="Path to compiled `agentcore` binary.")
    p.add_argument("--url", default=os.environ.get("BATE_EVAL_URL"), help="OpenAI-compatible base URL (e.g. http://127.0.0.1:4100/v1).")
    p.add_argument("--model", default=os.environ.get("BATE_EVAL_MODEL", "gpt-5.4"), help="Model name.")
    p.add_argument("--api-key", default=os.environ.get("BATE_EVAL_API_KEY") or os.environ.get("OPENAI_API_KEY"), help="Bearer API key (optional).")
    p.add_argument("--api", choices=["chat", "responses"], default=None, help="Wire API style.")
    p.add_argument("--fallback-model", default=None, help="Optional fallback model.")
    p.add_argument("--acp", default=None, help="Run an installed ACP agent via `agentcore acp <cmd>` instead of Bate's own loop.")
    p.add_argument("--tasks", default=None, help="Comma-separated task IDs or categories to run.")
    p.add_argument("--k", type=int, default=1, help="Trials per task (for pass@1 and pass^k).")
    p.add_argument("--steps", type=int, default=60, help="Step limit per turn.")
    p.add_argument("--timeout", type=int, default=180, help="Wall-clock timeout per trial (seconds).")
    p.add_argument("--context", type=int, default=None, help="Override context window tokens.")
    p.add_argument("--check", action="store_true", help="Enable Bate's check-before-finish pass.")
    p.add_argument("--out", type=Path, default=Path("evals/runs/latest"), help="Output directory for traces & report.")
    args = p.parse_args()

    tasks = all_tasks()
    if args.list:
        for t in tasks:
            print(f"{t.id:<26} [{t.category:<15}] {t.description}")
        return 0

    if args.tasks:
        wanted = {x.strip() for x in args.tasks.split(",") if x.strip()}
        tasks = [t for t in tasks if t.id in wanted or t.category in wanted]
        if not tasks:
            print(f"No tasks matched {wanted}", file=sys.stderr)
            return 2

    if not args.engine.exists():
        print(f"agentcore binary not found at {args.engine} (build with `cargo build -p agentcore`)", file=sys.stderr)
        return 2

    if not args.mock and not args.url and not args.acp:
        print("Pass --mock, --url <endpoint>, or --acp '<command>'", file=sys.stderr)
        return 2

    acp_cmd = shlex.split(args.acp) if args.acp else None
    out_dir: Path = args.out.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    for task in tasks:
        for trial_idx in range(1, args.k + 1):
            trial_dir = out_dir / task.id / f"t{trial_idx}"
            if trial_dir.exists():
                shutil.rmtree(trial_dir)
            res = run_trial(
                task,
                trial_dir,
                engine_bin=args.engine.resolve(),
                model_url=args.url,
                model_name=args.model,
                api_key=args.api_key,
                api_style=args.api,
                fallback_model=args.fallback_model,
                steps=args.steps,
                timeout_s=args.timeout,
                check=args.check,
                context=args.context,
                mock=args.mock,
                acp_command=acp_cmd,
            )
            status = "PASS" if res["passed"] else "FAIL"
            print(f"[{status}] {task.id} (t{trial_idx}) {res['wall_ms']}ms — {res['verify_detail'][:90]}", flush=True)

    report = enrich_run(out_dir)
    print("\n" + report["summary_md"])
    print(f"EvalKit results written to: {report['evalkit_jsonl']}")
    return 0 if report["passed"] == report["total"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
