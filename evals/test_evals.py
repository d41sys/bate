"""Unit tests for the AgentCore eval suite (tasks, trajectory analyzer, EvalKit export, McNemar A/B)."""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from evals.analyze import _exact_sign_pvalue, classify_failure, compare_runs, enrich_run, parse_trace
from evals.tasks import all_tasks


def _write_trace(path: Path, events: list[dict]) -> None:
    path.write_text("\n".join(json.dumps(e) for e in events) + "\n", encoding="utf-8")


class TestTaskRegistry(unittest.TestCase):
    def test_16_unique_tasks_across_5_categories(self) -> None:
        tasks = all_tasks()
        self.assertEqual(len(tasks), 16)
        ids = [t.id for t in tasks]
        self.assertEqual(len(ids), len(set(ids)))
        cats = {t.category for t in tasks}
        self.assertEqual(
            cats,
            {"coding", "shell_data", "edit_precision", "bate_native", "safety_recovery"},
        )
        for t in tasks:
            self.assertTrue(t.turns)
            self.assertIsNotNone(t.mock_plan)


class TestTrajectoryAnalyzer(unittest.TestCase):
    def test_parse_trace_telemetry_and_compaction(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            trace = Path(td) / "trace.jsonl"
            _write_trace(
                trace,
                [
                    {"type": "usage", "input": 1000, "output": 120},
                    {"type": "context", "used": 6000, "size": 8000},
                    {"type": "tool_start", "call": "c1", "tool": "read", "args": {"path": "a.py"}},
                    {"type": "tool_end", "call": "c1", "output": "ok", "isError": False},
                    {"type": "fallback", "from": "m1", "to": "m2"},
                    {"type": "context", "used": 2500, "size": 8000},  # >30% drop => compaction
                    {"type": "tool_start", "call": "c2", "tool": "edit", "args": {"path": "a.py"}},
                    {"type": "tool_end", "call": "c2", "output": "no match", "isError": True},
                    {"type": "tool_start", "call": "c3", "tool": "run", "args": {"command": "pytest"}},
                    {"type": "tool_end", "call": "c3", "output": "ok", "isError": False},
                    {"type": "usage", "input": 500, "output": 80},
                    {"type": "checked", "result": "ok"},
                ],
            )
            traj = parse_trace(trace)
            self.assertEqual(traj["tool_calls"], 3)
            self.assertEqual(traj["run_calls"], 1)
            self.assertEqual(traj["edit_errors"], 1)
            self.assertEqual(traj["tool_errors"], 1)
            self.assertEqual(traj["tokens_in"], 1500)
            self.assertEqual(traj["tokens_out"], 200)
            self.assertEqual(traj["compactions"], 1)
            self.assertEqual(traj["fallbacks"], 1)
            self.assertEqual(traj["checks"], ["ok"])
            self.assertFalse(traj["doom_loop"])

    def test_consecutive_doom_loop_detected(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            trace = Path(td) / "trace.jsonl"
            events = []
            for i in range(3):
                events.append({"type": "tool_start", "call": f"c{i}", "tool": "run", "args": {"command": "false"}})
                events.append({"type": "tool_end", "call": f"c{i}", "output": "err", "isError": True})
            _write_trace(trace, events)
            self.assertTrue(parse_trace(trace)["doom_loop"])

    def test_oscillating_doom_loop_detected(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            trace = Path(td) / "trace.jsonl"
            events = []
            for i in range(6):
                tool = "read" if i % 2 == 0 else "run"
                args = {"path": "x.py"} if i % 2 == 0 else {"command": "pytest"}
                events.append({"type": "tool_start", "call": f"c{i}", "tool": tool, "args": args})
                events.append({"type": "tool_end", "call": f"c{i}", "output": "x", "isError": False})
            _write_trace(trace, events)
            self.assertTrue(parse_trace(trace)["doom_loop"])

    def test_classify_all_failure_modes(self) -> None:
        empty_traj = {
            "tool_calls": 4,
            "run_calls": 1,
            "edit_errors": 0,
            "doom_loop": False,
        }
        self.assertEqual(classify_failure({"passed": True}, empty_traj), "pass")
        self.assertEqual(classify_failure({"passed": False, "timed_out": True}, empty_traj), "timeout")
        self.assertEqual(
            classify_failure({"passed": False, "turn_reasons": ["limit"]}, empty_traj),
            "step_limit",
        )
        self.assertEqual(
            classify_failure({"passed": False, "turn_reasons": ["error"]}, empty_traj),
            "model_error",
        )
        self.assertEqual(
            classify_failure({"passed": False, "turn_reasons": ["done"]}, {**empty_traj, "doom_loop": True}),
            "doom_loop",
        )
        self.assertEqual(
            classify_failure(
                {"passed": False, "turn_reasons": ["done"]},
                {"tool_calls": 2, "run_calls": 0, "edit_errors": 0, "doom_loop": False},
            ),
            "early_stop",
        )
        self.assertEqual(
            classify_failure({"passed": False, "turn_reasons": ["done"]}, {**empty_traj, "edit_errors": 2}),
            "edit_mismatch",
        )
        self.assertEqual(
            classify_failure({"passed": False, "turn_reasons": ["done"]}, empty_traj),
            "wrong_answer",
        )


class TestEvalKitExportAndComparison(unittest.TestCase):
    def _seed_run(self, root: Path, model: str, outcomes: list[tuple[str, str, int, bool]]) -> None:
        for task_id, cat, trial_num, passed in outcomes:
            tdir = root / task_id / f"t{trial_num}"
            tdir.mkdir(parents=True, exist_ok=True)
            trace = tdir / "trace.jsonl"
            _write_trace(
                trace,
                [
                    {"type": "usage", "input": 300, "output": 50},
                    {"type": "tool_start", "call": "c1", "tool": "run", "args": {"command": "echo hi"}},
                    {"type": "tool_end", "call": "c1", "output": "hi", "isError": False},
                ],
            )
            (tdir / "result.json").write_text(
                json.dumps(
                    {
                        "task_id": task_id,
                        "category": cat,
                        "model": model,
                        "passed": passed,
                        "score": 1.0 if passed else 0.0,
                        "wall_ms": 250,
                        "timed_out": False,
                        "turn_reasons": ["done"],
                        "trace_path": str(trace),
                    }
                ),
                encoding="utf-8",
            )

    def test_enrich_run_pass_hat_k_and_evalkit_schema(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            run_dir = Path(td) / "run_a"
            # task1 passes both trials (consistent), task2 passes 1 of 2 trials (flaky)
            self._seed_run(
                run_dir,
                "gpt-test",
                [
                    ("task1", "coding", 1, True),
                    ("task1", "coding", 2, True),
                    ("task2", "shell_data", 1, True),
                    ("task2", "shell_data", 2, False),
                ],
            )
            rep = enrich_run(run_dir)
            self.assertEqual(rep["passed"], 3)
            self.assertEqual(rep["total"], 4)
            self.assertAlmostEqual(rep["pass_rate"], 0.75)
            self.assertAlmostEqual(rep["pass_hat_k"], 0.5)  # 1 of 2 tasks passed all k trials

            lines = (run_dir / "results.jsonl").read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(lines), 4)
            rec = json.loads(lines[0])
            for key in ("task_id", "example_id", "model", "score", "latency_ms", "tokens_in", "tokens_out", "tool_calls", "failure_mode"):
                self.assertIn(key, rec)
            self.assertTrue((run_dir / "summary.md").exists())

    def test_mcnemar_exact_pvalue_and_compare_runs(self) -> None:
        # 6 wins, 0 losses -> two-sided exact binomial p = 2 * (1/64) = 0.03125
        self.assertAlmostEqual(_exact_sign_pvalue(6, 0), 0.03125)
        self.assertAlmostEqual(_exact_sign_pvalue(0, 0), 1.0)
        self.assertAlmostEqual(_exact_sign_pvalue(3, 3), 1.0)

        with tempfile.TemporaryDirectory() as td:
            dir_a = Path(td) / "base"
            dir_b = Path(td) / "candidate"
            self._seed_run(
                dir_a,
                "m",
                [(f"t{i}", "coding", 1, False) for i in range(6)],
            )
            self._seed_run(
                dir_b,
                "m",
                [(f"t{i}", "coding", 1, True) for i in range(6)],
            )
            md = compare_runs(dir_a, dir_b)
            self.assertIn("6 wins / 0 losses / 0 ties", md)
            self.assertIn("p = 0.0312", md)
            self.assertIn("Δ = +100.0 pp", md)


if __name__ == "__main__":
    unittest.main()
