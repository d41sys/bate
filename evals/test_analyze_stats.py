"""Unit tests for eval statistics: unbiased pass^k/pass@k, paired bootstrap CIs, Holm-Bonferroni, and cache telemetry."""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from evals.analyze import (
    _exact_sign_pvalue,
    aggregate_pass_curves,
    compare_runs,
    enrich_run,
    holm_bonferroni,
    leaderboard,
    paired_bootstrap_ci,
    parse_trace,
    unbiased_pass_at_k,
    unbiased_pass_hat_k,
)


def _write_trace(path: Path, events: list[dict]) -> None:
    path.write_text("\n".join(json.dumps(e) for e in events) + "\n", encoding="utf-8")


def _seed_trial(
    root: Path,
    *,
    task_id: str,
    category: str,
    trial_num: int,
    model: str,
    passed: bool,
    usage_events: list[dict],
    wall_ms: int = 200,
) -> None:
    tdir = root / task_id / f"t{trial_num}"
    tdir.mkdir(parents=True, exist_ok=True)
    trace = tdir / "trace.jsonl"
    _write_trace(
        trace,
        [
            *usage_events,
            {"type": "tool_start", "call": "c1", "tool": "run", "args": {"command": "echo ok"}},
            {"type": "tool_end", "call": "c1", "output": "ok", "isError": False},
        ],
    )
    (tdir / "result.json").write_text(
        json.dumps(
            {
                "task_id": task_id,
                "category": category,
                "model": model,
                "passed": passed,
                "score": 1.0 if passed else 0.0,
                "wall_ms": wall_ms,
                "timed_out": False,
                "turn_reasons": ["done"],
                "trace_path": str(trace),
            }
        ),
        encoding="utf-8",
    )


class TestUnbiasedPassCurves(unittest.TestCase):
    def test_unbiased_pass_hat_k_exact_values(self) -> None:
        self.assertAlmostEqual(unbiased_pass_hat_k(5, 3, 1), 0.6)
        self.assertAlmostEqual(unbiased_pass_hat_k(5, 3, 2), 0.3)
        self.assertAlmostEqual(unbiased_pass_hat_k(5, 3, 3), 0.1)
        self.assertAlmostEqual(unbiased_pass_hat_k(5, 3, 4), 0.0)
        self.assertAlmostEqual(unbiased_pass_hat_k(5, 5, 5), 1.0)
        self.assertAlmostEqual(unbiased_pass_hat_k(5, 0, 1), 0.0)
        self.assertAlmostEqual(unbiased_pass_hat_k(1, 1, 1), 1.0)
        self.assertAlmostEqual(unbiased_pass_hat_k(1, 0, 1), 0.0)

    def test_unbiased_pass_at_k_exact_values(self) -> None:
        self.assertAlmostEqual(unbiased_pass_at_k(5, 2, 1), 0.4)
        self.assertAlmostEqual(unbiased_pass_at_k(5, 2, 2), 0.7)
        self.assertAlmostEqual(unbiased_pass_at_k(5, 2, 3), 0.9)
        self.assertAlmostEqual(unbiased_pass_at_k(5, 2, 4), 1.0)
        self.assertAlmostEqual(unbiased_pass_at_k(5, 0, 3), 0.0)
        self.assertAlmostEqual(unbiased_pass_at_k(5, 5, 1), 1.0)
        self.assertAlmostEqual(unbiased_pass_at_k(4, 3, 2), 1.0)

    def test_monotonicity_and_k1_identity(self) -> None:
        n, c = 6, 3
        at_vals = [unbiased_pass_at_k(n, c, k) for k in range(1, n + 1)]
        hat_vals = [unbiased_pass_hat_k(n, c, k) for k in range(1, n + 1)]
        self.assertAlmostEqual(at_vals[0], hat_vals[0])
        self.assertAlmostEqual(at_vals[0], c / n)
        for i in range(len(at_vals) - 1):
            self.assertLessEqual(at_vals[i], at_vals[i + 1])
            self.assertGreaterEqual(hat_vals[i], hat_vals[i + 1])
        for a, h in zip(at_vals, hat_vals):
            self.assertLessEqual(h, a)

    def test_invalid_arguments_raise_value_error(self) -> None:
        invalid_cases = [
            (0, 0, 1),
            (-1, 0, 1),
            (3, -1, 1),
            (3, 4, 1),
            (3, 2, 0),
            (3, 2, -2),
            (3, 2, 4),
            (True, 1, 1),
            (3, False, 1),
            (3, 1, True),
        ]
        for n, c, k in invalid_cases:
            with self.subTest(n=n, c=c, k=k):
                with self.assertRaises(ValueError):
                    unbiased_pass_hat_k(n, c, k)
                with self.assertRaises(ValueError):
                    unbiased_pass_at_k(n, c, k)

    def test_aggregate_pass_curves_empty_and_unequal_trials(self) -> None:
        self.assertEqual(aggregate_pass_curves({}), {"pass_at_k": {}, "pass_hat_k": {}})

        # task_a: (4, 3) -> k=1: at=0.75, hat=0.75; k=2: at=1.0, hat=3/6=0.5
        # task_b: (2, 1) -> k=1: at=0.50, hat=0.50; k=2: at=1.0, hat=0.0
        curves = aggregate_pass_curves({"task_a": (4, 3), "task_b": (2, 1)})
        self.assertEqual(sorted(curves["pass_at_k"]), [1, 2])
        self.assertEqual(sorted(curves["pass_hat_k"]), [1, 2])
        self.assertAlmostEqual(curves["pass_at_k"][1], 0.625)
        self.assertAlmostEqual(curves["pass_at_k"][2], 1.0)
        self.assertAlmostEqual(curves["pass_hat_k"][1], 0.625)
        self.assertAlmostEqual(curves["pass_hat_k"][2], 0.25)

        with self.assertRaises(ValueError):
            aggregate_pass_curves({"bad": (0, 0)})
        with self.assertRaises(ValueError):
            aggregate_pass_curves({"bad": (2, 3)})


class TestPairedBootstrapAndHolmBonferroni(unittest.TestCase):
    def test_bootstrap_empty_and_constant(self) -> None:
        self.assertEqual(paired_bootstrap_ci([]), (0.0, 0.0, 0.0))
        self.assertEqual(paired_bootstrap_ci([0.5]), (0.5, 0.5, 0.5))
        self.assertEqual(paired_bootstrap_ci([0.1, 0.1, 0.1]), (0.1, 0.1, 0.1))

    def test_bootstrap_reproducibility_and_bounds(self) -> None:
        deltas = [1.0, 1.0, 0.0, 1.0, -1.0, 1.0, 0.0, 1.0, 1.0, 0.0]
        r1 = paired_bootstrap_ci(deltas, n_boot=1000, seed=42, alpha=0.05)
        r2 = paired_bootstrap_ci(deltas, n_boot=1000, seed=42, alpha=0.05)
        self.assertEqual(r1, r2)

        mean, lo, hi = r1
        self.assertAlmostEqual(mean, sum(deltas) / len(deltas))
        self.assertGreaterEqual(lo, min(deltas))
        self.assertLessEqual(hi, max(deltas))
        self.assertLessEqual(lo, mean)
        self.assertLessEqual(mean, hi)

        # Wider alpha (smaller confidence level) gives an interval nested inside 95% CI.
        _, lo_80, hi_80 = paired_bootstrap_ci(deltas, n_boot=1000, seed=42, alpha=0.20)
        self.assertGreaterEqual(lo_80, lo)
        self.assertLessEqual(hi_80, hi)

        # Different seed produces deterministic but generally distinct resampling quantiles.
        r_other = paired_bootstrap_ci(deltas, n_boot=50, seed=99, alpha=0.05)
        self.assertAlmostEqual(r_other[0], mean)

    def test_bootstrap_invalid_args(self) -> None:
        with self.assertRaises(ValueError):
            paired_bootstrap_ci([0.0, 1.0], n_boot=0)
        with self.assertRaises(ValueError):
            paired_bootstrap_ci([0.0, 1.0], n_boot=True)
        with self.assertRaises(ValueError):
            paired_bootstrap_ci([0.0, 1.0], alpha=0.0)
        with self.assertRaises(ValueError):
            paired_bootstrap_ci([0.0, 1.0], alpha=1.0)
        with self.assertRaises(ValueError):
            paired_bootstrap_ci([0.0, 1.0], alpha=float("nan"))

    def test_holm_bonferroni_order_monotonicity_and_clamping(self) -> None:
        self.assertEqual(holm_bonferroni([]), [])
        self.assertEqual(holm_bonferroni([0.04]), [0.04])

        # Unsorted p-values testing step-down monotonicity enforcement:
        # sorted: (0.005, idx=3)*4=0.02, (0.01, idx=0)*3=0.03, (0.03, idx=2)*2=0.06, (0.04, idx=1)*1=0.04 -> 0.06
        adj = holm_bonferroni([0.01, 0.04, 0.03, 0.005])
        expected = [0.03, 0.06, 0.06, 0.02]
        for a, e in zip(adj, expected):
            self.assertAlmostEqual(a, e)

        # Clamping to [0.0, 1.0]
        clamped = holm_bonferroni([0.4, 0.6, 0.9])
        self.assertEqual(clamped, [1.0, 1.0, 1.0])

        partial_clamp = holm_bonferroni([0.5, 0.1, 0.4])
        # sorted: 0.1*3=0.3 (idx 1), 0.4*2=0.8 (idx 2), 0.5*1=0.5 -> 0.8 (idx 0)
        for a, e in zip(partial_clamp, [0.8, 0.3, 0.8]):
            self.assertAlmostEqual(a, e)

        # Boundary values
        self.assertEqual(holm_bonferroni([0.0, 1.0]), [0.0, 1.0])

    def test_holm_bonferroni_invalid_inputs(self) -> None:
        for bad in ([-0.01], [1.01], [float("nan")], [True]):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    holm_bonferroni(bad)


class TestCacheTelemetryAndEndToEndReports(unittest.TestCase):
    def test_parse_trace_cache_fields_and_zero_denominator(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            missing = parse_trace(root / "missing.jsonl")
            self.assertEqual(missing["cache_read"], 0)
            self.assertEqual(missing["cache_write"], 0)
            self.assertEqual(missing["cache_hit_rate"], 0.0)

            zero_trace = root / "zero.jsonl"
            _write_trace(zero_trace, [{"type": "usage", "input": 0, "output": 10}])
            zero_traj = parse_trace(zero_trace)
            self.assertEqual(zero_traj["cache_read"], 0)
            self.assertEqual(zero_traj["cache_write"], 0)
            self.assertEqual(zero_traj["cache_hit_rate"], 0.0)

            mixed_trace = root / "mixed.jsonl"
            _write_trace(
                mixed_trace,
                [
                    {"type": "usage", "input": 200, "output": 50, "cache_read": 600, "cache_write": 100},
                    {"type": "usage", "input": 100, "output": 30, "cacheRead": 100, "cacheWrite": 50},
                    {"type": "usage", "input": 0, "output": 10, "cache_read": 0, "cacheRead": 999},
                ],
            )
            traj = parse_trace(mixed_trace)
            self.assertEqual(traj["tokens_in"], 300)
            self.assertEqual(traj["cache_read"], 700)
            self.assertEqual(traj["cache_write"], 150)
            self.assertAlmostEqual(traj["cache_hit_rate"], 700 / 1000)

            all_cached = root / "all_cached.jsonl"
            _write_trace(all_cached, [{"type": "usage", "input": 0, "output": 5, "cacheRead": 400}])
            self.assertAlmostEqual(parse_trace(all_cached)["cache_hit_rate"], 1.0)

    def test_enrich_run_curves_and_cache_telemetry(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            run_dir = Path(td) / "run_stats"
            # task1: 3 trials, 2 pass -> pass@1=2/3, pass@2=1.0, pass^2=1/3
            # task2: 2 trials, 2 pass -> pass@1=1.0, pass@2=1.0, pass^2=1.0
            _seed_trial(
                run_dir,
                task_id="task1",
                category="coding",
                trial_num=1,
                model="model-a",
                passed=True,
                usage_events=[{"type": "usage", "input": 100, "output": 20, "cache_read": 300, "cache_write": 50}],
            )
            _seed_trial(
                run_dir,
                task_id="task1",
                category="coding",
                trial_num=2,
                model="model-a",
                passed=True,
                usage_events=[{"type": "usage", "input": 200, "output": 20, "cacheRead": 200, "cacheWrite": 10}],
            )
            _seed_trial(
                run_dir,
                task_id="task1",
                category="coding",
                trial_num=3,
                model="model-a",
                passed=False,
                usage_events=[{"type": "usage", "input": 400, "output": 20}],
            )
            _seed_trial(
                run_dir,
                task_id="task2",
                category="shell_data",
                trial_num=1,
                model="model-a",
                passed=True,
                usage_events=[{"type": "usage", "input": 100, "output": 20, "cache_read": 100, "cache_write": 20}],
            )
            _seed_trial(
                run_dir,
                task_id="task2",
                category="shell_data",
                trial_num=2,
                model="model-a",
                passed=True,
                usage_events=[{"type": "usage", "input": 100, "output": 20, "cache_read": 300, "cache_write": 0}],
            )

            rep = enrich_run(run_dir)
            self.assertAlmostEqual(rep["pass_rate"], 4 / 5)
            # min_n = 2 across tasks; pass_hat_k = (1/3 + 1.0) / 2 = 2/3
            self.assertAlmostEqual(rep["pass_hat_k"], (1 / 3 + 1.0) / 2)
            self.assertEqual(sorted(rep["pass_at_k_curve"]), [1, 2])
            self.assertEqual(sorted(rep["pass_hat_k_curve"]), [1, 2])
            self.assertAlmostEqual(rep["pass_at_k_curve"][1], (2 / 3 + 1.0) / 2)
            self.assertAlmostEqual(rep["pass_at_k_curve"][2], 1.0)
            self.assertAlmostEqual(rep["pass_hat_k_curve"][2], (1 / 3 + 1.0) / 2)

            # Cache hit rates per trial: 0.75, 0.50, 0.00, 0.50, 0.75 -> mean = 0.50
            self.assertEqual(rep["total_cache_read"], 900)
            self.assertEqual(rep["total_cache_write"], 80)
            self.assertAlmostEqual(rep["mean_cache_hit_rate"], 0.5)

            records = [
                json.loads(line)
                for line in (run_dir / "results.jsonl").read_text(encoding="utf-8").splitlines()
                if line.strip()
            ]
            self.assertEqual(len(records), 5)
            for rec in records:
                self.assertIn("cache_read", rec["meta"])
                self.assertIn("cache_write", rec["meta"])
                self.assertIn("cache_hit_rate", rec["meta"])

            summary = (run_dir / "summary.md").read_text(encoding="utf-8")
            self.assertIn("Pass curves", summary)
            self.assertIn("`pass@2`=100.0%", summary)
            self.assertIn("`pass^2`=66.7%", summary)
            self.assertIn("Prompt cache", summary)
            self.assertIn("50.0% mean hit rate", summary)
            self.assertIn("900 read / 80 write", summary)

    def test_compare_runs_and_leaderboard_with_bootstrap_and_holm(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            dir_top = root / "backend_top"
            dir_mid = root / "backend_mid"
            dir_low = root / "backend_low"

            # 8 tasks, 1 trial each:
            # backend_top: 8/8 pass
            # backend_mid: 4/8 pass (4 wins vs top -> raw p = 2/16 = 0.125)
            # backend_low: 0/8 pass (8 wins vs top -> raw p = 2/256 = 0.0078125)
            for i in range(8):
                tid = f"t{i}"
                _seed_trial(
                    dir_top,
                    task_id=tid,
                    category="coding",
                    trial_num=1,
                    model="model-top",
                    passed=True,
                    usage_events=[{"type": "usage", "input": 100, "output": 20, "cache_read": 100}],
                )
                _seed_trial(
                    dir_mid,
                    task_id=tid,
                    category="coding",
                    trial_num=1,
                    model="model-mid",
                    passed=(i < 4),
                    usage_events=[{"type": "usage", "input": 100, "output": 20}],
                )
                _seed_trial(
                    dir_low,
                    task_id=tid,
                    category="coding",
                    trial_num=1,
                    model="model-low",
                    passed=False,
                    usage_events=[{"type": "usage", "input": 100, "output": 20}],
                )

            md1 = compare_runs(dir_mid, dir_top)
            md2 = compare_runs(dir_mid, dir_top)
            self.assertEqual(md1, md2)
            self.assertIn("95% CI [", md1)
            self.assertIn("Δ = +50.0 pp", md1)

            board = leaderboard(
                [("low", dir_low), ("mid", dir_mid), ("top", dir_top)]
            )
            p_low = _exact_sign_pvalue(8, 0)
            p_mid = _exact_sign_pvalue(4, 0)
            adj_mid, adj_low = holm_bonferroni([p_mid, p_low])
            self.assertAlmostEqual(adj_low, min(1.0, p_low * 2))
            self.assertAlmostEqual(adj_mid, p_mid)

            self.assertIn("| Comparison | Paired Trials | Δ (pp) | 95% CI (pp) | Raw p | Holm p_adj |", board)
            self.assertIn(f"| {p_low:.4f} | {adj_low:.4f} |", board)
            self.assertIn(f"| {p_mid:.4f} | {adj_mid:.4f} |", board)
            self.assertIn("# Paired A/B Comparison: `backend_top` (B) vs `backend_mid` (A)", board)
            self.assertIn("# Paired A/B Comparison: `backend_top` (B) vs `backend_low` (A)", board)


if __name__ == "__main__":
    unittest.main()
