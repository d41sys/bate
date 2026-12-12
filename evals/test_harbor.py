"""Unit tests for the Harbor / Terminal-Bench 2.0 eval adapter (`evals/harbor.py`)."""

from __future__ import annotations

import contextlib
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from evals.analyze import enrich_run
from evals.harbor import (
    HARBOR_JOB_SCHEMA_VERSION,
    HarborTask,
    OracleResult,
    export_harbor,
    harbor_to_eval_task,
    load_harbor_task,
    load_harbor_tasks,
    main,
    verify_oracle,
)
from evals.tasks import EvalTask, TaskTurn


def _make_task(
    root: Path,
    folder: str,
    *,
    task_toml: str | None = None,
    instruction: str | None = "Fix `answer.txt` so it contains `42`.\n",
    test_script: str | None = (
        '#!/bin/sh\n'
        'set -eu\n'
        '[ -n "${WORK_DIR:-}" ] || exit 9\n'
        '[ -n "${TEST_DIR:-}" ] || exit 9\n'
        '[ -f answer.txt ] || exit 1\n'
        '[ "$(cat answer.txt)" = "42" ] || exit 1\n'
    ),
    use_verify_sh: bool = False,
    oracle_script: str | None = '#!/bin/sh\nset -eu\nprintf "42" > answer.txt\n',
    env_files: dict[str, str] | None = None,
) -> Path:
    tdir = root / folder
    tdir.mkdir(parents=True, exist_ok=True)
    if task_toml is None:
        task_toml = (
            'version = "1.0"\n'
            "[metadata]\n"
            f'name = "{folder}"\n'
            'category = "coding"\n'
            'difficulty = "easy"\n'
            "[verifier]\n"
            "timeout_sec = 15\n"
        )
    if task_toml != "__OMIT__":
        (tdir / "task.toml").write_text(task_toml, encoding="utf-8")

    if instruction is not None:
        (tdir / "instruction.md").write_text(instruction, encoding="utf-8")

    if test_script is not None:
        if use_verify_sh:
            (tdir / "verify.sh").write_text(test_script, encoding="utf-8")
        else:
            tests_dir = tdir / "tests"
            tests_dir.mkdir(exist_ok=True)
            (tests_dir / "test.sh").write_text(test_script, encoding="utf-8")

    if oracle_script is not None:
        sol_dir = tdir / "solution"
        sol_dir.mkdir(exist_ok=True)
        (sol_dir / "solve.sh").write_text(oracle_script, encoding="utf-8")

    if env_files is not None:
        env_dir = tdir / "environment"
        env_dir.mkdir(exist_ok=True)
        for rel, content in env_files.items():
            target = env_dir / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content, encoding="utf-8")

    return tdir


def _seed_bate_run(root: Path, outcomes: list[tuple[str, str, int, bool]]) -> None:
    for task_id, cat, trial_num, passed in outcomes:
        tdir = root / task_id / f"t{trial_num}"
        tdir.mkdir(parents=True, exist_ok=True)
        trace = tdir / "trace.jsonl"
        trace.write_text(
            "\n".join(
                json.dumps(ev)
                for ev in [
                    {"type": "usage", "input": 200, "output": 40},
                    {"type": "tool_start", "call": "c1", "tool": "run", "args": {"command": "sh check.sh"}},
                    {"type": "tool_end", "call": "c1", "output": "ok", "isError": False},
                ]
            )
            + "\n",
            encoding="utf-8",
        )
        (tdir / "result.json").write_text(
            json.dumps(
                {
                    "task_id": task_id,
                    "category": cat,
                    "model": "test-model",
                    "passed": passed,
                    "score": 1.0 if passed else 0.0,
                    "wall_ms": 125,
                    "timed_out": False,
                    "turn_reasons": ["done"],
                    "trace_path": str(trace),
                }
            ),
            encoding="utf-8",
        )


class TestHarborTaskLoading(unittest.TestCase):
    def test_load_valid_task_and_root_discovery(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "tasks"
            root.mkdir()
            (root / "README.md").write_text("Ignored doc\n", encoding="utf-8")
            (root / ".hidden").mkdir()

            _make_task(
                root,
                "alpha-fix",
                env_files={"answer.txt": "0", "nested/note.txt": "seed\n"},
            )
            _make_task(
                root,
                "beta-verify",
                task_toml='category = "shell"\ndifficulty = "medium"\ntimeout_sec = 30\n',
                use_verify_sh=True,
                oracle_script=None,
                env_files=None,
            )

            tasks = load_harbor_tasks(root)
            self.assertEqual([t.id for t in tasks], ["alpha-fix", "beta-verify"])

            alpha = tasks[0]
            self.assertIsInstance(alpha, HarborTask)
            self.assertEqual(alpha.category, "coding")
            self.assertEqual(alpha.difficulty, "easy")
            self.assertEqual(alpha.timeout_sec, 15)
            self.assertIsNotNone(alpha.oracle_script)
            self.assertIsNotNone(alpha.environment_dir)
            self.assertEqual(alpha.test_script.name, "test.sh")

            beta = tasks[1]
            self.assertEqual(beta.category, "shell")
            self.assertEqual(beta.difficulty, "medium")
            self.assertEqual(beta.timeout_sec, 30)
            self.assertIsNone(beta.oracle_script)
            self.assertIsNone(beta.environment_dir)
            self.assertEqual(beta.test_script.name, "verify.sh")

            # Also supports pointing load_harbor_tasks directly at a single task directory.
            single = load_harbor_tasks(root / "alpha-fix")
            self.assertEqual([t.id for t in single], ["alpha-fix"])

    def test_rejects_malformed_toml_and_missing_required_fields(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)

            bad_toml = _make_task(root, "bad-toml", task_toml="[metadata\nname = 'unterminated\n")
            with self.assertRaises(ValueError):
                load_harbor_task(bad_toml)

            no_toml = _make_task(root, "no-toml", task_toml="__OMIT__")
            with self.assertRaises(ValueError):
                load_harbor_task(no_toml)

            empty_instr = _make_task(root, "empty-instr", instruction="   \n\t  ")
            with self.assertRaises(ValueError):
                load_harbor_task(empty_instr)

            no_test = _make_task(root, "no-test", test_script=None)
            with self.assertRaises(ValueError):
                load_harbor_task(no_test)

            bad_id = _make_task(root, "bad-id", task_toml='[metadata]\nname = "../escape"\n')
            with self.assertRaises(ValueError):
                load_harbor_task(bad_id)

            long_id = _make_task(root, "long-id", task_toml=f'[metadata]\nname = "{"a" * 129}"\n')
            with self.assertRaises(ValueError):
                load_harbor_task(long_id)

            bad_timeout = _make_task(root, "bad-timeout", task_toml="[verifier]\ntimeout_sec = true\n")
            with self.assertRaises(ValueError):
                load_harbor_task(bad_timeout)

            neg_timeout = _make_task(root, "neg-timeout", task_toml="[verifier]\ntimeout_sec = 0\n")
            with self.assertRaises(ValueError):
                load_harbor_task(neg_timeout)

    def test_rejects_symlinks_and_path_traversal(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            outside = base / "outside.txt"
            outside.write_text("external content\n", encoding="utf-8")

            # 1. Symlinked instruction.md escaping task_dir
            t1 = _make_task(base, "sym-instr", instruction=None)
            (t1 / "instruction.md").symlink_to(outside)
            with self.assertRaises(ValueError):
                load_harbor_task(t1)

            # 2. Symlinked tests/test.sh escaping task_dir
            t2 = _make_task(base, "sym-test", test_script=None)
            (t2 / "tests").mkdir()
            (t2 / "tests" / "test.sh").symlink_to(outside)
            with self.assertRaises(ValueError):
                load_harbor_task(t2)

            # 3. Symlinked solution/solve.sh escaping task_dir
            t3 = _make_task(base, "sym-oracle", oracle_script=None)
            (t3 / "solution").mkdir()
            (t3 / "solution" / "solve.sh").symlink_to(outside)
            with self.assertRaises(ValueError):
                load_harbor_task(t3)

            # 4. Symlink inside environment/ escaping environment/
            t4 = _make_task(base, "sym-env", env_files={"ok.txt": "1"})
            (t4 / "environment" / "escape.txt").symlink_to(outside)
            with self.assertRaises(ValueError):
                load_harbor_task(t4)

            # 5. Path traversal override inside task.toml
            t5 = _make_task(
                base,
                "toml-traversal",
                task_toml='[metadata]\nname = "toml-traversal"\n[verifier]\ntest_script = "../outside.txt"\n',
            )
            with self.assertRaises(ValueError):
                load_harbor_task(t5)

            # 6. Symlinked task folder under tasks_root escaping root
            tasks_root = base / "tasks_root"
            tasks_root.mkdir()
            ext_task = _make_task(base, "external-task")
            (tasks_root / "linked-task").symlink_to(ext_task)
            with self.assertRaises(ValueError):
                load_harbor_tasks(tasks_root)


class TestHarborToEvalTask(unittest.TestCase):
    def test_setup_copies_environment_and_verify_checks_workspace(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            tdir = _make_task(
                base / "tasks",
                "seed-check",
                env_files={"answer.txt": "wrong", "sub/data.txt": "hello\n"},
            )
            ht = load_harbor_task(tdir)
            et = harbor_to_eval_task(ht)

            self.assertIsInstance(et, EvalTask)
            self.assertEqual(et.id, "seed-check")
            self.assertEqual(et.category, "coding")
            self.assertEqual(et.turns, [TaskTurn(ht.instruction)])

            work = base / "work"
            bot = base / "bot"
            et.setup(work, bot)

            self.assertEqual((work / "answer.txt").read_text(encoding="utf-8"), "wrong")
            self.assertEqual((work / "sub" / "data.txt").read_text(encoding="utf-8"), "hello\n")

            ok_before, _ = et.verify(work, bot)
            self.assertFalse(ok_before)

            (work / "answer.txt").write_text("42", encoding="utf-8")
            ok_after, _ = et.verify(work, bot)
            self.assertTrue(ok_after)

    def test_setup_rejects_late_planted_escape_symlink(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            outside = base / "outside.txt"
            outside.write_text("outside", encoding="utf-8")

            tdir = _make_task(base / "tasks", "late-sym", env_files={"a.txt": "ok"})
            ht = load_harbor_task(tdir)
            et = harbor_to_eval_task(ht)

            # Plant an escape symlink after load to verify setup() checks independently.
            (tdir / "environment" / "leak.txt").symlink_to(outside)
            with self.assertRaises(ValueError):
                et.setup(base / "work", base / "bot")


class TestVerifyOracle(unittest.TestCase):
    def test_valid_oracle_passes_and_cleans_temp_workspace(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            probe = base / "recorded_workdir.txt"
            oracle = (
                "#!/bin/sh\n"
                "set -eu\n"
                f'printf "%s" "$WORK_DIR" > "{probe}"\n'
                'printf "42" > answer.txt\n'
            )
            tdir = _make_task(
                base / "tasks",
                "valid-oracle",
                oracle_script=oracle,
                env_files={"answer.txt": "0"},
            )
            ht = load_harbor_task(tdir)
            res = verify_oracle(ht)

            self.assertIsInstance(res, OracleResult)
            self.assertEqual(res.task_id, "valid-oracle")
            self.assertTrue(res.passed)
            self.assertTrue(res.pre_oracle_failed)
            self.assertEqual(res.oracle_exit, 0)
            self.assertEqual(res.post_oracle_exit, 0)
            self.assertEqual(res.reason, "ok")
            self.assertGreaterEqual(res.wall_ms, 0)

            recorded = Path(probe.read_text(encoding="utf-8"))
            self.assertFalse(recorded.exists(), "temp workspace should be deleted in finally")

    def test_trivial_task_fails_pre_oracle_check(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tdir = _make_task(
                Path(td),
                "trivial-pass",
                test_script="#!/bin/sh\nexit 0\n",
                oracle_script="#!/bin/sh\nexit 0\n",
            )
            res = verify_oracle(load_harbor_task(tdir))
            self.assertFalse(res.passed)
            self.assertFalse(res.pre_oracle_failed)
            self.assertIsNone(res.oracle_exit)
            self.assertIsNone(res.post_oracle_exit)
            self.assertEqual(res.reason, "test_passed_before_oracle")

    def test_broken_oracle_nonzero_exit(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tdir = _make_task(
                Path(td),
                "broken-oracle",
                oracle_script="#!/bin/sh\nexit 2\n",
                env_files={"answer.txt": "0"},
            )
            res = verify_oracle(load_harbor_task(tdir))
            self.assertFalse(res.passed)
            self.assertTrue(res.pre_oracle_failed)
            self.assertEqual(res.oracle_exit, 2)
            self.assertIsNone(res.post_oracle_exit)
            self.assertEqual(res.reason, "oracle_failed:exit=2")

    def test_incomplete_oracle_fails_post_check(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tdir = _make_task(
                Path(td),
                "wrong-oracle",
                oracle_script='#!/bin/sh\nprintf "99" > answer.txt\n',
                env_files={"answer.txt": "0"},
            )
            res = verify_oracle(load_harbor_task(tdir))
            self.assertFalse(res.passed)
            self.assertTrue(res.pre_oracle_failed)
            self.assertEqual(res.oracle_exit, 0)
            self.assertEqual(res.post_oracle_exit, 1)
            self.assertEqual(res.reason, "post_oracle_test_failed:exit=1")

    def test_missing_oracle_returns_failure(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tdir = _make_task(Path(td), "no-oracle", oracle_script=None)
            res = verify_oracle(load_harbor_task(tdir))
            self.assertFalse(res.passed)
            self.assertFalse(res.pre_oracle_failed)
            self.assertIsNone(res.oracle_exit)
            self.assertIsNone(res.post_oracle_exit)
            self.assertEqual(res.reason, "missing_oracle")

    def test_oracle_timeout_bounded(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tdir = _make_task(
                Path(td),
                "slow-oracle",
                oracle_script="#!/bin/sh\nsleep 5\n",
                env_files={"answer.txt": "0"},
            )
            res = verify_oracle(load_harbor_task(tdir), timeout=1)
            self.assertFalse(res.passed)
            self.assertTrue(res.pre_oracle_failed)
            self.assertIsNone(res.oracle_exit)
            self.assertEqual(res.reason, "oracle_timeout")


class TestExportHarbor(unittest.TestCase):
    def test_export_from_results_jsonl_matches_harbor_schema(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            run_dir = base / "eval-run-01"
            _seed_bate_run(
                run_dir,
                [
                    ("task-a", "coding", 1, True),
                    ("task-a", "coding", 2, False),
                    ("task-b", "shell_data", 1, True),
                ],
            )
            enrich_run(run_dir)

            out_dir = base / "harbor-out"
            job_path = export_harbor(run_dir, out_dir)
            self.assertEqual(job_path, out_dir / "job.json")
            self.assertTrue(job_path.exists())

            job = json.loads(job_path.read_text(encoding="utf-8"))
            self.assertEqual(job["schema_version"], HARBOR_JOB_SCHEMA_VERSION)
            self.assertEqual(job["run_name"], "eval-run-01")
            self.assertEqual(job["n_trials"], 3)
            self.assertEqual(job["n_passed"], 2)
            self.assertAlmostEqual(job["mean_reward"], 2 / 3)
            self.assertEqual(job["total_tokens_in"], 600)
            self.assertEqual(job["total_tokens_out"], 120)
            self.assertEqual(
                job["trials"],
                [
                    "trials/task-a__t1/result.json",
                    "trials/task-a__t2/result.json",
                    "trials/task-b__t1/result.json",
                ],
            )

            t1 = json.loads((out_dir / job["trials"][0]).read_text(encoding="utf-8"))
            self.assertEqual(t1["task_name"], "task-a")
            self.assertEqual(t1["trial_name"], "t1")
            self.assertEqual(t1["model"], "test-model")
            self.assertEqual(t1["verifier_result"], {"rewards": {"reward": 1.0}})
            self.assertEqual(t1["failure_mode"], "pass")
            self.assertEqual(
                t1["agent_execution"],
                {"tokens_in": 200, "tokens_out": 40, "tool_calls": 1, "latency_ms": 125},
            )

            t2 = json.loads((out_dir / job["trials"][1]).read_text(encoding="utf-8"))
            self.assertEqual(t2["verifier_result"], {"rewards": {"reward": 0.0}})
            self.assertEqual(t2["failure_mode"], "wrong_answer")

    def test_export_fallback_scans_result_json_when_jsonl_absent(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            run_dir = base / "raw-run"
            _seed_bate_run(run_dir, [("task-x", "coding", 1, True)])
            self.assertFalse((run_dir / "results.jsonl").exists())

            out_dir = base / "exported"
            job_path = export_harbor(run_dir, out_dir)
            job = json.loads(job_path.read_text(encoding="utf-8"))
            self.assertEqual(job["n_trials"], 1)
            self.assertEqual(job["n_passed"], 1)
            self.assertEqual(job["total_tokens_in"], 200)
            self.assertEqual(job["total_tokens_out"], 40)

            res = json.loads((out_dir / job["trials"][0]).read_text(encoding="utf-8"))
            self.assertEqual(res["task_name"], "task-x")
            self.assertEqual(res["trial_name"], "t1")
            self.assertEqual(res["verifier_result"]["rewards"]["reward"], 1.0)
            self.assertEqual(res["agent_execution"]["tool_calls"], 1)

    def test_export_sanitizes_traversal_segments_and_prevents_escape(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            run_dir = base / "adversarial-run"
            run_dir.mkdir()
            rows = [
                {
                    "task_id": "cat",
                    "example_id": "../../etc/passwd::../t1",
                    "model": "test-model",
                    "score": 1.0,
                    "latency_ms": 50,
                    "tokens_in": 10,
                    "tokens_out": 5,
                    "tool_calls": 1,
                    "failure_mode": "pass",
                    "meta": {"task": "../../etc/passwd"},
                },
                {
                    "task_id": "cat",
                    "example_id": "etc_passwd::t1",
                    "model": "test-model",
                    "score": 0.0,
                    "latency_ms": 60,
                    "tokens_in": 20,
                    "tokens_out": 10,
                    "tool_calls": 2,
                    "failure_mode": "wrong_answer",
                    "meta": {"task": "etc_passwd"},
                },
            ]
            (run_dir / "results.jsonl").write_text(
                "\n".join(json.dumps(r) for r in rows) + "\n",
                encoding="utf-8",
            )

            out_dir = base / "safe-out"
            job_path = export_harbor(run_dir, out_dir)
            job = json.loads(job_path.read_text(encoding="utf-8"))
            self.assertEqual(len(job["trials"]), 2)
            self.assertEqual(len(set(job["trials"])), 2)

            trials_root = (out_dir / "trials").resolve(strict=True)
            for rel in job["trials"]:
                self.assertNotIn("..", rel)
                written = (out_dir / rel).resolve(strict=True)
                self.assertTrue(written.is_relative_to(trials_root))


class TestHarborCLI(unittest.TestCase):
    def _run_cli(self, argv: list[str]) -> tuple[int, str, str]:
        buf_out = io.StringIO()
        buf_err = io.StringIO()
        with contextlib.redirect_stdout(buf_out), contextlib.redirect_stderr(buf_err):
            code = main(argv)
        return code, buf_out.getvalue(), buf_err.getvalue()

    def test_cli_list_verify_oracle_and_export(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            tasks_root = base / "tasks"
            _make_task(tasks_root, "good-task", env_files={"answer.txt": "0"})
            _make_task(
                tasks_root,
                "trivial-task",
                test_script="#!/bin/sh\nexit 0\n",
                oracle_script="#!/bin/sh\nexit 0\n",
            )

            # list
            code, out, err = self._run_cli(["list", str(tasks_root)])
            self.assertEqual(code, 0, err)
            listed = json.loads(out)
            self.assertEqual([item["id"] for item in listed], ["good-task", "trivial-task"])

            # verify-oracle subcommand (pass)
            code, out, err = self._run_cli(["verify-oracle", str(tasks_root), "--task", "good-task"])
            self.assertEqual(code, 0, err)
            res = json.loads(out)
            self.assertEqual(len(res), 1)
            self.assertTrue(res[0]["passed"])

            # --verify-oracle shorthand flag (pass)
            code, out, err = self._run_cli(["--verify-oracle", str(tasks_root), "--task", "good-task"])
            self.assertEqual(code, 0, err)
            self.assertTrue(json.loads(out)[0]["passed"])

            # --verify-oracle shorthand on trivial task -> exit 1
            code, out, _ = self._run_cli(["--verify-oracle", str(tasks_root), "--task", "trivial-task"])
            self.assertEqual(code, 1)
            self.assertEqual(json.loads(out)[0]["reason"], "test_passed_before_oracle")

            # unknown task -> exit 1
            code, _, err = self._run_cli(["verify-oracle", str(tasks_root), "--task", "missing"])
            self.assertEqual(code, 1)
            self.assertIn("Task not found", err)

            # export-harbor
            run_dir = base / "run"
            _seed_bate_run(run_dir, [("good-task", "coding", 1, True)])
            out_dir = base / "harbor"
            code, out, err = self._run_cli(["export-harbor", str(run_dir), "--out", str(out_dir)])
            self.assertEqual(code, 0, err)
            summary = json.loads(out)
            self.assertEqual(summary["n_trials"], 1)
            self.assertTrue((out_dir / "job.json").exists())

    def test_direct_script_invocation(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tasks_root = Path(td) / "tasks"
            _make_task(tasks_root, "cli-smoke", env_files={"answer.txt": "0"})
            script = Path(__file__).resolve().parent / "harbor.py"
            proc = subprocess.run(
                [sys.executable, "-B", "-W", "error", str(script), "list", str(tasks_root)],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            items = json.loads(proc.stdout)
            self.assertEqual(items[0]["id"], "cli-smoke")


if __name__ == "__main__":
    unittest.main()
