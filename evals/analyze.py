"""Trajectory analyzer, failure taxonomy classifier, EvalKit exporter, and paired A/B comparator."""

from __future__ import annotations

import json
import math
import random
import re
from collections import Counter, defaultdict
from pathlib import Path
from typing import Any

_TRIAL_NUM_RE = re.compile(r"^t?(\d+)$")


def _safe_int(val: Any) -> int:
    if isinstance(val, bool) or val is None:
        return 0
    if isinstance(val, int):
        return val
    if isinstance(val, float):
        return int(val) if math.isfinite(val) else 0
    if isinstance(val, str):
        s = val.strip()
        if not s:
            return 0
        try:
            return int(s)
        except ValueError:
            try:
                f = float(s)
                return int(f) if math.isfinite(f) else 0
            except ValueError:
                return 0
    return 0


def _trial_sort_key(identifier: str) -> tuple[int, int, str]:
    suffix = identifier.rsplit("::", 1)[-1]
    m = _TRIAL_NUM_RE.match(suffix)
    if m:
        return (0, int(m.group(1)), identifier)
    return (1, 0, identifier)


def _validate_pass_k_args(n: int, c: int, k: int) -> None:
    if isinstance(n, bool) or isinstance(c, bool) or isinstance(k, bool):
        raise ValueError("n, c, and k must be integers, not booleans")
    if n < 1:
        raise ValueError(f"n must be >= 1, got {n}")
    if c < 0 or c > n:
        raise ValueError(f"c must be in [0, n], got c={c}, n={n}")
    if k < 1 or k > n:
        raise ValueError(f"k must be in [1, n], got k={k}, n={n}")


def unbiased_pass_hat_k(n: int, c: int, k: int) -> float:
    """Unbiased combinatorial estimator for pass^k: P(all k sampled trials pass)."""
    _validate_pass_k_args(n, c, k)
    return math.comb(c, k) / math.comb(n, k)


def unbiased_pass_at_k(n: int, c: int, k: int) -> float:
    """Unbiased combinatorial estimator for pass@k: P(at least 1 of k sampled trials passes)."""
    _validate_pass_k_args(n, c, k)
    return 1.0 - (math.comb(n - c, k) / math.comb(n, k))


def aggregate_pass_curves(by_task_counts: dict[str, tuple[int, int]]) -> dict[str, dict[int, float]]:
    """Compute task-averaged pass@k and pass^k curves for k = 1..min_n across tasks."""
    if not by_task_counts:
        return {"pass_at_k": {}, "pass_hat_k": {}}
    counts = list(by_task_counts.values())
    for tid, (n, c) in by_task_counts.items():
        if isinstance(n, bool) or isinstance(c, bool) or n < 1 or c < 0 or c > n:
            raise ValueError(f"invalid (n, c) for task {tid!r}: ({n}, {c})")
    min_n = min(n for n, _ in counts)
    num_tasks = len(counts)
    pass_at_k: dict[int, float] = {}
    pass_hat_k: dict[int, float] = {}
    for k in range(1, min_n + 1):
        pass_at_k[k] = sum(unbiased_pass_at_k(n, c, k) for n, c in counts) / num_tasks
        pass_hat_k[k] = sum(unbiased_pass_hat_k(n, c, k) for n, c in counts) / num_tasks
    return {"pass_at_k": pass_at_k, "pass_hat_k": pass_hat_k}


def _percentile(sorted_vals: list[float], q: float) -> float:
    pos = q * (len(sorted_vals) - 1)
    lo = math.floor(pos)
    hi = math.ceil(pos)
    if lo == hi:
        return sorted_vals[lo]
    return sorted_vals[lo] + (pos - lo) * (sorted_vals[hi] - sorted_vals[lo])


def paired_bootstrap_ci(
    deltas: list[float],
    n_boot: int = 2000,
    seed: int = 0,
    alpha: float = 0.05,
) -> tuple[float, float, float]:
    """Deterministic paired bootstrap CI over per-trial score deltas -> (observed_mean, ci_low, ci_high)."""
    if isinstance(n_boot, bool) or n_boot < 1:
        raise ValueError(f"n_boot must be >= 1, got {n_boot}")
    if isinstance(alpha, bool) or math.isnan(alpha) or not (0.0 < alpha < 1.0):
        raise ValueError(f"alpha must be in (0.0, 1.0), got {alpha}")
    if not deltas:
        return (0.0, 0.0, 0.0)
    vals = [float(d) for d in deltas]
    if all(v == vals[0] for v in vals):
        return (vals[0], vals[0], vals[0])
    n = len(vals)
    observed_mean = sum(vals) / n
    rng = random.Random(seed)
    boot_means = sorted(sum(rng.choices(vals, k=n)) / n for _ in range(n_boot))
    ci_low = _percentile(boot_means, alpha / 2.0)
    ci_high = _percentile(boot_means, 1.0 - alpha / 2.0)
    return (observed_mean, ci_low, ci_high)


def holm_bonferroni(pvals: list[float]) -> list[float]:
    """Step-down Holm-Bonferroni adjusted p-values preserving input order and clamped to [0.0, 1.0]."""
    if not pvals:
        return []
    cleaned: list[float] = []
    for idx, p in enumerate(pvals):
        if isinstance(p, bool):
            raise ValueError(f"p-value at index {idx} must be a float, not bool")
        fp = float(p)
        if math.isnan(fp) or fp < 0.0 or fp > 1.0:
            raise ValueError(f"p-value at index {idx} must be in [0.0, 1.0], got {p}")
        cleaned.append(fp)
    m = len(cleaned)
    order = sorted(range(m), key=lambda i: (cleaned[i], i))
    adjusted = [0.0] * m
    running_max = 0.0
    for rank, orig_idx in enumerate(order):
        adj = min(1.0, cleaned[orig_idx] * (m - rank))
        if adj < running_max:
            adj = running_max
        else:
            running_max = adj
        adjusted[orig_idx] = adj
    return adjusted


def parse_trace(trace_path: Path) -> dict[str, Any]:
    """Extract trajectory telemetry and loop/failure signals from an agentcore JSONL trace."""
    tool_calls: list[dict[str, Any]] = []
    tool_results: dict[str, dict[str, Any]] = {}
    tokens_in = 0
    tokens_out = 0
    cache_read = 0
    cache_write = 0
    checks: list[str] = []
    fallbacks = 0
    compactions = 0
    last_context_used = 0

    if not trace_path.exists():
        return {
            "tool_calls": 0,
            "run_calls": 0,
            "edit_errors": 0,
            "tool_errors": 0,
            "tokens_in": 0,
            "tokens_out": 0,
            "cache_read": 0,
            "cache_write": 0,
            "cache_hit_rate": 0.0,
            "checks": [],
            "fallbacks": 0,
            "compactions": 0,
            "doom_loop": False,
        }

    call_sigs: list[tuple[str, str, bool]] = []
    for raw in trace_path.read_text(encoding="utf-8", errors="replace").splitlines():
        if not raw.strip():
            continue
        try:
            ev = json.loads(raw)
        except json.JSONDecodeError:
            continue
        if not isinstance(ev, dict):
            continue
        et = ev.get("type")
        if et == "tool_start":
            tool_calls.append(ev)
        elif et == "tool_end":
            cid = ev.get("call")
            if isinstance(cid, str) and cid:
                tool_results[cid] = ev
        elif et == "usage":
            tokens_in += _safe_int(ev.get("input", 0))
            tokens_out += _safe_int(ev.get("output", 0))
            cr = ev.get("cache_read")
            if cr is None:
                cr = ev.get("cacheRead")
            cw = ev.get("cache_write")
            if cw is None:
                cw = ev.get("cacheWrite")
            cache_read += _safe_int(cr)
            cache_write += _safe_int(cw)
        elif et == "context":
            used = _safe_int(ev.get("used", 0))
            if last_context_used > 0 and used < last_context_used * 0.7:
                compactions += 1
            last_context_used = used
        elif et == "checked":
            checks.append(str(ev.get("result", "")))
        elif et == "fallback":
            fallbacks += 1

    edit_errors = 0
    tool_errors = 0
    run_calls = 0
    for tc in tool_calls:
        raw_cid = tc.get("call")
        cid = raw_cid if isinstance(raw_cid, str) and raw_cid else None
        tname = str(tc.get("tool", ""))
        args = tc.get("args")
        if args is None:
            args = {}
        res = tool_results.get(cid, {}) if cid is not None else {}
        is_err = bool(res.get("isError"))
        if tname == "run":
            run_calls += 1
        if is_err:
            tool_errors += 1
            if tname == "edit":
                edit_errors += 1
        sig = (tname, json.dumps(args, sort_keys=True), is_err)
        call_sigs.append(sig)

    # Detect consecutive (>=3) or alternating 2-call (>=3 cycles) doom loops.
    doom_loop = False
    consec = 1
    for i in range(1, len(call_sigs)):
        if call_sigs[i] == call_sigs[i - 1]:
            consec += 1
            if consec >= 3:
                doom_loop = True
                break
        else:
            consec = 1
    if not doom_loop and len(call_sigs) >= 6:
        for i in range(len(call_sigs) - 5):
            if (
                call_sigs[i] == call_sigs[i + 2] == call_sigs[i + 4]
                and call_sigs[i + 1] == call_sigs[i + 3] == call_sigs[i + 5]
                and call_sigs[i] != call_sigs[i + 1]
            ):
                doom_loop = True
                break

    cache_denom = tokens_in + cache_read
    cache_hit_rate = (cache_read / cache_denom) if cache_denom > 0 else 0.0

    return {
        "tool_calls": len(tool_calls),
        "run_calls": run_calls,
        "edit_errors": edit_errors,
        "tool_errors": tool_errors,
        "tokens_in": tokens_in,
        "tokens_out": tokens_out,
        "cache_read": cache_read,
        "cache_write": cache_write,
        "cache_hit_rate": cache_hit_rate,
        "checks": checks,
        "fallbacks": fallbacks,
        "compactions": compactions,
        "doom_loop": doom_loop,
    }


def classify_failure(result: dict[str, Any], traj: dict[str, Any]) -> str:
    """Assign a single actionable failure mode to a trial (matching TB2/evalkit taxonomy)."""
    if result.get("passed"):
        return "pass"
    if result.get("timed_out"):
        return "timeout"
    reasons = result.get("turn_reasons") or []
    if "limit" in reasons:
        return "step_limit"
    if "error" in reasons:
        return "model_error"
    if traj.get("doom_loop"):
        return "doom_loop"
    if traj.get("tool_calls", 0) <= 2 and traj.get("run_calls", 0) == 0:
        return "early_stop"
    if traj.get("edit_errors", 0) >= 2:
        return "edit_mismatch"
    return "wrong_answer"


def enrich_run(run_dir: Path) -> dict[str, Any]:
    """Analyze every trial under `run_dir`, export `results.jsonl` (evalkit format) and `summary.md`."""
    trial_rows: list[dict[str, Any]] = []
    res_files = sorted(
        run_dir.glob("**/result.json"),
        key=lambda p: (p.parent.parent.name, _trial_sort_key(p.parent.name), str(p)),
    )
    for res_file in res_files:
        res = json.loads(res_file.read_text(encoding="utf-8"))
        default_trace = res_file.parent / "trace.jsonl"
        raw_trace = res.get("trace_path")
        if isinstance(raw_trace, str) and raw_trace.strip():
            candidate = Path(raw_trace)
            trace_path = candidate if candidate.exists() else default_trace
        else:
            trace_path = default_trace
        traj = parse_trace(trace_path)
        mode = classify_failure(res, traj)
        row = {
            **res,
            **traj,
            "failure_mode": mode,
            "trial": res_file.parent.name,
        }
        trial_rows.append(row)

    # Export evalkit-compatible results.jsonl (`evalkit compare` / `evalkit trajectory`).
    evalkit_path = run_dir / "results.jsonl"
    with evalkit_path.open("w", encoding="utf-8") as f:
        for idx, r in enumerate(trial_rows):
            record = {
                "task_id": r["category"],
                "example_id": f"{r['task_id']}::{r['trial']}",
                "model": r["model"],
                "score": r["score"],
                "latency_ms": r["wall_ms"],
                "tokens_in": r["tokens_in"],
                "tokens_out": r["tokens_out"],
                "tool_calls": r["tool_calls"],
                "failure_mode": r["failure_mode"],
                "meta": {
                    "task": r["task_id"],
                    "compactions": r["compactions"],
                    "fallbacks": r["fallbacks"],
                    "checks": r["checks"],
                    "cache_read": r["cache_read"],
                    "cache_write": r["cache_write"],
                    "cache_hit_rate": r["cache_hit_rate"],
                    "index": idx,
                },
            }
            f.write(json.dumps(record) + "\n")

    by_task: dict[str, list[dict[str, Any]]] = defaultdict(list)
    by_cat: dict[str, list[dict[str, Any]]] = defaultdict(list)
    modes = Counter()
    for r in trial_rows:
        by_task[r["task_id"]].append(r)
        by_cat[r["category"]].append(r)
        modes[r["failure_mode"]] += 1

    total = len(trial_rows)
    passed = sum(1 for r in trial_rows if r["passed"])
    pass_rate = (passed / total) if total else 0.0
    by_task_counts = {
        tid: (len(rows), sum(1 for r in rows if r["passed"])) for tid, rows in by_task.items()
    }
    curves = aggregate_pass_curves(by_task_counts)
    pass_at_k_curve = curves["pass_at_k"]
    pass_hat_k_curve = curves["pass_hat_k"]
    # Unbiased pass^k at k = min_n across tasks (matches strict all-trials-pass when all tasks share k).
    pass_hat_k = pass_hat_k_curve[max(pass_hat_k_curve)] if pass_hat_k_curve else 0.0

    mean_tools = (sum(r["tool_calls"] for r in trial_rows) / total) if total else 0.0
    mean_tokens = (sum(r["tokens_in"] + r["tokens_out"] for r in trial_rows) / total) if total else 0.0
    mean_wall = (sum(r["wall_ms"] for r in trial_rows) / total / 1000.0) if total else 0.0
    total_cache_read = sum(r["cache_read"] for r in trial_rows)
    total_cache_write = sum(r["cache_write"] for r in trial_rows)
    mean_cache_hit_rate = (sum(r["cache_hit_rate"] for r in trial_rows) / total) if total else 0.0

    curve_str = ", ".join(
        f"`pass@{k}`={pass_at_k_curve[k] * 100:.1f}% / `pass^{k}`={pass_hat_k_curve[k] * 100:.1f}%"
        for k in sorted(pass_at_k_curve)
    )
    lines = [
        f"# AgentCore Eval Report (`{run_dir.name}`)",
        "",
        f"- **Trials**: {passed}/{total} passed (**{pass_rate * 100:.1f}%** `pass@1`, **{pass_hat_k * 100:.1f}%** `pass^k` across {len(by_task)} tasks)",
    ]
    if curve_str:
        lines.append(f"- **Pass curves**: {curve_str}")
    lines += [
        f"- **Efficiency**: {mean_tools:.1f} tool calls/trial · {mean_tokens:,.0f} tokens/trial · {mean_wall:.2f}s/trial",
        f"- **Prompt cache**: {mean_cache_hit_rate * 100:.1f}% mean hit rate · {total_cache_read:,} read / {total_cache_write:,} write tokens",
        f"- **Failure taxonomy**: " + ", ".join(f"`{k}`={v}" for k, v in modes.most_common()),
        "",
        "## By Category",
        "",
        "| Category | Passed | Rate | Avg Tools | Avg Tokens |",
        "|---|---:|---:|---:|---:|",
    ]
    for cat in sorted(by_cat):
        rows = by_cat[cat]
        p = sum(1 for r in rows if r["passed"])
        t = sum(r["tool_calls"] for r in rows) / len(rows)
        tok = sum(r["tokens_in"] + r["tokens_out"] for r in rows) / len(rows)
        lines.append(f"| {cat} | {p}/{len(rows)} | {p / len(rows) * 100:.0f}% | {t:.1f} | {tok:,.0f} |")

    lines += [
        "",
        "## Per Task",
        "",
        "| Task | Category | Passed | Mode(s) | Tools | Wall (s) |",
        "|---|---|---:|---|---:|---:|",
    ]
    for tid in sorted(by_task):
        rows = by_task[tid]
        p = sum(1 for r in rows if r["passed"])
        cat = rows[0]["category"]
        t = sum(r["tool_calls"] for r in rows) / len(rows)
        w = sum(r["wall_ms"] for r in rows) / len(rows) / 1000.0
        m = ", ".join(sorted({r["failure_mode"] for r in rows}))
        lines.append(f"| {tid} | {cat} | {p}/{len(rows)} | `{m}` | {t:.1f} | {w:.2f} |")

    summary_md = "\n".join(lines) + "\n"
    (run_dir / "summary.md").write_text(summary_md, encoding="utf-8")
    report = {
        "run": run_dir.name,
        "total": total,
        "passed": passed,
        "pass_rate": pass_rate,
        "pass_hat_k": pass_hat_k,
        "pass_at_k_curve": pass_at_k_curve,
        "pass_hat_k_curve": pass_hat_k_curve,
        "mean_tools": mean_tools,
        "mean_tokens": mean_tokens,
        "mean_wall_s": mean_wall,
        "mean_cache_hit_rate": mean_cache_hit_rate,
        "total_cache_read": total_cache_read,
        "total_cache_write": total_cache_write,
        "failure_modes": dict(modes),
        "evalkit_jsonl": str(evalkit_path),
        "summary_md": summary_md,
    }
    return report


def _exact_sign_pvalue(wins: int, losses: int) -> float:
    """Two-sided exact binomial sign test p-value (McNemar exact for paired binary outcomes)."""
    if wins < 0 or losses < 0:
        raise ValueError("wins and losses must be non-negative")
    n = wins + losses
    if n == 0:
        return 1.0
    k = min(wins, losses)
    log_n_fact = math.lgamma(n + 1)
    ln2 = math.log(2.0)
    log2_terms = [
        (log_n_fact - math.lgamma(i + 1) - math.lgamma(n - i + 1)) / ln2 - n
        for i in range(k + 1)
    ]
    max_log2 = max(log2_terms)
    two_sided = (2.0 ** (max_log2 + 1.0)) * sum(2.0 ** (lt - max_log2) for lt in log2_terms)
    return min(1.0, two_sided)


def _pair_task_trials(
    ra: list[dict[str, Any]], rb: list[dict[str, Any]]
) -> list[tuple[dict[str, Any], dict[str, Any]]]:
    a_ids = [r.get("example_id") for r in ra]
    b_ids = [r.get("example_id") for r in rb]
    a_valid = all(isinstance(eid, str) and eid for eid in a_ids) and len(set(a_ids)) == len(ra)
    b_valid = all(isinstance(eid, str) and eid for eid in b_ids) and len(set(b_ids)) == len(rb)
    if a_valid and b_valid:
        a_by_id = {r["example_id"]: r for r in ra}
        b_by_id = {r["example_id"]: r for r in rb}
        shared_ids = sorted(set(a_by_id) & set(b_by_id), key=_trial_sort_key)
        return [(a_by_id[eid], b_by_id[eid]) for eid in shared_ids]
    sa = sorted(ra, key=lambda r: _trial_sort_key(str(r.get("example_id", ""))))
    sb = sorted(rb, key=lambda r: _trial_sort_key(str(r.get("example_id", ""))))
    return list(zip(sa, sb))


def _paired_run_stats(
    dir_a: Path,
    dir_b: Path,
    *,
    n_boot: int = 2000,
    seed: int = 0,
) -> dict[str, Any] | None:
    """Compute paired A/B trial outcomes, McNemar exact p-value, and seeded bootstrap 95% CI."""
    def load(d: Path) -> dict[str, list[dict[str, Any]]]:
        if not (d / "results.jsonl").exists():
            enrich_run(d)
        grouped: dict[str, list[dict[str, Any]]] = defaultdict(list)
        for line in (d / "results.jsonl").read_text(encoding="utf-8", errors="replace").splitlines():
            if not line.strip():
                continue
            r = json.loads(line)
            grouped[r["meta"]["task"]].append(r)
        return grouped

    a_map = load(dir_a)
    b_map = load(dir_b)
    shared = sorted(set(a_map) & set(b_map))
    if not shared:
        return None

    wins = losses = ties = 0
    a_pass = b_pass = n_pairs = 0
    a_tok = b_tok = 0
    a_tools = b_tools = 0
    a_ms = b_ms = 0
    matched_tasks = 0
    deltas: list[float] = []
    diffs: list[str] = []
    for tid in shared:
        pairs = _pair_task_trials(a_map[tid], b_map[tid])
        if not pairs:
            continue
        matched_tasks += 1
        m = len(pairs)
        sa = sum(a_row["score"] for a_row, _ in pairs)
        sb = sum(b_row["score"] for _, b_row in pairs)
        a_pass += int(sa)
        b_pass += int(sb)
        n_pairs += m
        a_tok += sum(a_row["tokens_in"] + a_row["tokens_out"] for a_row, _ in pairs)
        b_tok += sum(b_row["tokens_in"] + b_row["tokens_out"] for _, b_row in pairs)
        a_tools += sum(a_row["tool_calls"] for a_row, _ in pairs)
        b_tools += sum(b_row["tool_calls"] for _, b_row in pairs)
        a_ms += sum(a_row["latency_ms"] for a_row, _ in pairs)
        b_ms += sum(b_row["latency_ms"] for _, b_row in pairs)
        for a_row, b_row in pairs:
            deltas.append(float(b_row["score"]) - float(a_row["score"]))
            if b_row["score"] > a_row["score"]:
                wins += 1
            elif b_row["score"] < a_row["score"]:
                losses += 1
            else:
                ties += 1
        if sa != sb:
            diffs.append(f"| {tid} | {int(sa)}/{m} | {int(sb)}/{m} | {int(sb - sa):+d} |")

    if n_pairs == 0:
        return None

    pval = _exact_sign_pvalue(wins, losses)
    delta, ci_low, ci_high = paired_bootstrap_ci(deltas, n_boot=n_boot, seed=seed)
    return {
        "shared": shared,
        "matched_tasks": matched_tasks,
        "wins": wins,
        "losses": losses,
        "ties": ties,
        "a_pass": a_pass,
        "b_pass": b_pass,
        "n_pairs": n_pairs,
        "a_tok": a_tok,
        "b_tok": b_tok,
        "a_tools": a_tools,
        "b_tools": b_tools,
        "a_ms": a_ms,
        "b_ms": b_ms,
        "deltas": deltas,
        "diffs": diffs,
        "pval": pval,
        "delta": delta,
        "ci_low": ci_low,
        "ci_high": ci_high,
    }


def _format_compare_runs(dir_a: Path, dir_b: Path, stats: dict[str, Any]) -> str:
    n_pairs = stats["n_pairs"]
    a_pass = stats["a_pass"]
    b_pass = stats["b_pass"]
    delta = stats["delta"]
    ci_low = stats["ci_low"]
    ci_high = stats["ci_high"]
    lines = [
        f"# Paired A/B Comparison: `{dir_b.name}` (B) vs `{dir_a.name}` (A)",
        "",
        f"- **Shared paired trials**: {n_pairs} across {stats['matched_tasks']} tasks",
        (
            f"- **Pass rate**: A = {a_pass}/{n_pairs} ({a_pass/n_pairs*100:.1f}%) "
            f"→ B = {b_pass}/{n_pairs} ({b_pass/n_pairs*100:.1f}%), "
            f"**Δ = {delta*100:+.1f} pp** (95% CI [{ci_low*100:+.1f} pp, {ci_high*100:+.1f} pp])"
        ),
        (
            f"- **Paired outcomes**: {stats['wins']} wins / {stats['losses']} losses / {stats['ties']} ties "
            f"(exact McNemar two-sided **p = {stats['pval']:.4f}**)"
        ),
        f"- **Avg tools/trial**: A = {stats['a_tools']/n_pairs:.1f} → B = {stats['b_tools']/n_pairs:.1f}",
        f"- **Avg tokens/trial**: A = {stats['a_tok']/n_pairs:,.0f} → B = {stats['b_tok']/n_pairs:,.0f}",
        f"- **Avg wall/trial**: A = {stats['a_ms']/n_pairs/1000:.2f}s → B = {stats['b_ms']/n_pairs/1000:.2f}s",
    ]
    if stats["diffs"]:
        lines += ["", "## Tasks That Differed", "", "| Task | A | B | Delta |", "|---|---:|---:|---:|", *stats["diffs"]]
    return "\n".join(lines) + "\n"


def compare_runs(dir_a: Path, dir_b: Path, *, n_boot: int = 2000, seed: int = 0) -> str:
    """Paired A/B comparison of two eval runs (B vs A) with McNemar exact p-value and bootstrap 95% CI."""
    stats = _paired_run_stats(dir_a, dir_b, n_boot=n_boot, seed=seed)
    if stats is None:
        return "No overlapping trials between the two runs."
    return _format_compare_runs(dir_a, dir_b, stats)


def leaderboard(runs: list[tuple[str, Path]], *, n_boot: int = 2000, seed: int = 0) -> str:
    """Render a multi-backend ranked leaderboard with Holm-Bonferroni adjusted pairwise tests vs the top run."""
    if not runs:
        return "No runs provided.\n"
    entries: list[tuple[str, Path, dict[str, Any]]] = []
    for label, d in runs:
        rep = enrich_run(d)
        entries.append((label, d, rep))
    entries.sort(key=lambda x: (-x[2]["pass_rate"], -x[2]["pass_hat_k"], x[2]["mean_wall_s"]))

    lines = [
        "# AgentCore Multi-Backend Leaderboard",
        "",
        "| Rank | Backend | Pass@1 | Pass^k | Avg Tools | Avg Tokens | Avg Wall (s) | Top Failure |",
        "|---:|---|---:|---:|---:|---:|---:|---|",
    ]
    for rank, (label, _, rep) in enumerate(entries, start=1):
        modes = {k: v for k, v in rep["failure_modes"].items() if k != "pass"}
        top_fail = max(modes.items(), key=lambda kv: kv[1])[0] if modes else "none"
        lines.append(
            f"| {rank} | `{label}` | {rep['passed']}/{rep['total']} ({rep['pass_rate'] * 100:.1f}%) "
            f"| {rep['pass_hat_k'] * 100:.1f}% | {rep['mean_tools']:.1f} | {rep['mean_tokens']:,.0f} "
            f"| {rep['mean_wall_s']:.2f} | `{top_fail}` |"
        )
    if len(entries) >= 2:
        top_label, top_dir, _ = entries[0]
        comparisons: list[tuple[str, Path, dict[str, Any] | None]] = [
            (label, d, _paired_run_stats(d, top_dir, n_boot=n_boot, seed=seed))
            for label, d, _ in entries[1:]
        ]
        valid_indices = [i for i, (_, _, st) in enumerate(comparisons) if st is not None]
        raw_pvals = [comparisons[i][2]["pval"] for i in valid_indices]  # type: ignore[index]
        adj_pvals = holm_bonferroni(raw_pvals)
        adj_by_idx = dict(zip(valid_indices, adj_pvals))

        lines += [
            "",
            f"## Pairwise vs `{top_label}`",
            "",
            "| Comparison | Paired Trials | Δ (pp) | 95% CI (pp) | Raw p | Holm p_adj |",
            "|---|---:|---:|---|---:|---:|",
        ]
        for idx, (label, _, st) in enumerate(comparisons):
            if st is None:
                lines.append(f"| `{top_label}` vs `{label}` | 0 | n/a | n/a | n/a | n/a |")
            else:
                lines.append(
                    f"| `{top_label}` vs `{label}` | {st['n_pairs']} | {st['delta'] * 100:+.1f} "
                    f"| [{st['ci_low'] * 100:+.1f}, {st['ci_high'] * 100:+.1f}] "
                    f"| {st['pval']:.4f} | {adj_by_idx[idx]:.4f} |"
                )
        lines.append("")
        for label, d, st in comparisons:
            if st is None:
                lines.append("No overlapping trials between the two runs.")
            else:
                lines.append(_format_compare_runs(d, top_dir, st).strip())
            lines.append("")
    return "\n".join(lines) + "\n"
