"""Hardening unit tests for evals/run.py, evals/analyze.py, and evals/mock_mcp.py."""

from __future__ import annotations

import contextlib
import io
import json
import math
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from evals import analyze, mock_mcp, run as eval_run


def _write_trace(path: Path, events: list[object]) -> None:
    path.write_text("\n".join(json.dumps(e) for e in events) + "\n", encoding="utf-8")


class TestRunCliHardening(unittest.TestCase):
    def test_validate_spec_label_accepts_safe_names(self) -> None:
        for label in ("mock", "claude-3.5_sonnet", "run.1", "A_B-0.9"):
            self.assertEqual(eval_run._validate_spec_label(label), label)

    def test_validate_spec_label_rejects_traversal_and_bad_chars(self) -> None:
        for bad in ("", ".", "..", "../escape", "a/b", "/abs", "a\\b", "has space", "a:b", "a$b"):
            with self.assertRaises(ValueError, msg=f"expected rejection for {bad!r}"):
                eval_run._validate_spec_label(bad)

    def test_matrix_rejects_traversal_spec_before_touching_fs(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            sentinel = root / "keep_me"
            sentinel.mkdir()
            (sentinel / "important.txt").write_text("do not delete", encoding="utf-8")
            out_dir = root / "matrix_out"
            fake_engine = root / "agentcore"
            fake_engine.write_text("#!/bin/sh\n", encoding="utf-8")

            for bad_label in ("..", ".", "../keep_me", "/tmp/evil", "sub/dir"):
                stderr = io.StringIO()
                with contextlib.redirect_stderr(stderr):
                    rc = eval_run._cmd_matrix(
                        [
                            "--spec",
                            f"{bad_label}=mock",
                            "--engine",
                            str(fake_engine),
                            "--out",
                            str(out_dir),
                        ]
                    )
                self.assertEqual(rc, 2, msg=f"expected exit 2 for label {bad_label!r}")
                self.assertIn("invalid spec label", stderr.getvalue())

            self.assertTrue((sentinel / "important.txt").exists())
            self.assertFalse(out_dir.exists())

    def test_parse_bind_valid_and_invalid(self) -> None:
        self.assertEqual(eval_run._parse_bind("127.0.0.1:4100"), ("127.0.0.1", 4100))
        self.assertEqual(eval_run._parse_bind(":4100"), ("127.0.0.1", 4100))
        self.assertEqual(eval_run._parse_bind("localhost:0"), ("localhost", 0))
        self.assertEqual(eval_run._parse_bind("[::1]:4100"), ("::1", 4100))
        self.assertEqual(eval_run._parse_bind("[::]:65535"), ("::", 65535))

        for bad in (
            "",
            "127.0.0.1",
            "localhost",
            "127.0.0.1:",
            ":",
            "[::1]",
            "[::1]:",
            "[]:4100",
            "[::1:4100",
            "::1:4100",
            "127.0.0.1:abc",
            "127.0.0.1:-1",
            "127.0.0.1:+80",
            "127.0.0.1:65536",
            "127.0.0.1:999999",
        ):
            with self.assertRaises(ValueError, msg=f"expected invalid bind for {bad!r}"):
                eval_run._parse_bind(bad)

    def test_gateway_serve_invalid_bind_exits_2(self) -> None:
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            rc = eval_run._cmd_gateway(["serve", "--bind", "127.0.0.1:99999"])
        self.assertEqual(rc, 2)
        self.assertIn("invalid --bind", stderr.getvalue())

    def test_gateway_ctl_invalid_dump_limit_exits_2(self) -> None:
        for bad_limit in ("abc", "0", "-5", "1.5"):
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr):
                rc = eval_run._cmd_gateway(["ctl", "dump", bad_limit])
            self.assertEqual(rc, 2, msg=f"expected exit 2 for dump limit {bad_limit!r}")
            self.assertIn("invalid dump limit", stderr.getvalue())

    def test_matrix_and_main_validate_numeric_bounds_and_tasks_and_commands(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            fake_engine = Path(td) / "agentcore"
            fake_engine.write_text("#!/bin/sh\n", encoding="utf-8")

            bad_matrix_cases = [
                ["--spec", "m=mock", "--k", "0", "--engine", str(fake_engine)],
                ["--spec", "m=mock", "--steps", "0", "--engine", str(fake_engine)],
                ["--spec", "m=mock", "--timeout", "0", "--engine", str(fake_engine)],
                ["--spec", "m=mock", "--tasks", "does-not-exist", "--engine", str(fake_engine)],
                ["--spec", "m=mock", "--tasks", "", "--engine", str(fake_engine)],
                ["--spec", "c=cli:", "--engine", str(fake_engine)],
                ["--spec", "c=cli:   ", "--engine", str(fake_engine)],
                ["--spec", "a=acp:   ", "--engine", str(fake_engine)],
                ["--spec", "c=cli+gw:@omp", "--engine", str(fake_engine)],
                ["--spec", "a=acp+gw:  @omp", "--engine", str(fake_engine)],
                ["--spec", "c=cli:'unclosed", "--engine", str(fake_engine)],
                ["--spec", "g=gateway:", "--engine", str(fake_engine)],
                ["--spec", "u=url:", "--engine", str(fake_engine)],
                ["--spec", "u=url:https://api.example.com/v1@", "--engine", str(fake_engine)],
            ]
            for argv in bad_matrix_cases:
                stderr = io.StringIO()
                with contextlib.redirect_stderr(stderr):
                    rc = eval_run._cmd_matrix(argv)
                self.assertEqual(rc, 2, msg=f"expected exit 2 for matrix argv={argv!r}")
                self.assertTrue(stderr.getvalue().strip())

            bad_main_cases = [
                ["--mock", "--k", "0", "--engine", str(fake_engine)],
                ["--mock", "--steps", "0", "--engine", str(fake_engine)],
                ["--mock", "--timeout", "0", "--engine", str(fake_engine)],
                ["--cli", "   ", "--engine", str(fake_engine)],
                ["--acp", "   ", "--engine", str(fake_engine)],
                ["--cli", "'unclosed", "--engine", str(fake_engine)],
                ["--mock", "--tasks", "no-such-task", "--engine", str(fake_engine)],
            ]
            for argv in bad_main_cases:
                stderr = io.StringIO()
                with contextlib.redirect_stderr(stderr):
                    rc = eval_run.main(argv)
                self.assertEqual(rc, 2, msg=f"expected exit 2 for main argv={argv!r}")
                self.assertTrue(stderr.getvalue().strip())

    def test_parse_url_spec_preserves_userinfo_and_supports_model_suffix(self) -> None:
        self.assertEqual(
            eval_run._parse_url_spec("http://user@host/v1"),
            ("http://user@host/v1", "default"),
        )
        self.assertEqual(
            eval_run._parse_url_spec("http://user:pass@host:8080/v1"),
            ("http://user:pass@host:8080/v1", "default"),
        )
        self.assertEqual(
            eval_run._parse_url_spec("http://user@host/v1@gpt-4o"),
            ("http://user@host/v1", "gpt-4o"),
        )
        self.assertEqual(
            eval_run._parse_url_spec("https://api.openai.com/v1@gpt-4o"),
            ("https://api.openai.com/v1", "gpt-4o"),
        )
        self.assertEqual(
            eval_run._parse_url_spec("https://openrouter.ai/api/v1@anthropic/claude-sonnet-4-5"),
            ("https://openrouter.ai/api/v1", "anthropic/claude-sonnet-4-5"),
        )
        self.assertEqual(
            eval_run._parse_url_spec("https://api.openai.com/v1"),
            ("https://api.openai.com/v1", "default"),
        )
        self.assertEqual(
            eval_run._parse_url_spec("http://user@host:8080@gpt-4o"),
            ("http://user@host:8080", "gpt-4o"),
        )
        for bad in ("", "not-a-url", "ftp://host/v1", "https://api.openai.com/v1@", "http:///v1"):
            with self.assertRaises(ValueError, msg=f"expected invalid url spec for {bad!r}"):
                eval_run._parse_url_spec(bad)


class TestAnalyzeHardening(unittest.TestCase):
    def test_exact_sign_pvalue_matches_small_n_and_handles_large_n(self) -> None:
        for n in (1, 2, 5, 10, 25, 60):
            for k in range(n // 2 + 1):
                exact = min(1.0, 2.0 * sum(math.comb(n, i) for i in range(k + 1)) / (2**n))
                got = analyze._exact_sign_pvalue(k, n - k)
                self.assertAlmostEqual(got, exact, places=12, msg=f"mismatch at n={n}, k={k}")
                self.assertAlmostEqual(got, analyze._exact_sign_pvalue(n - k, k), places=12)

        # n >= 1024 previously raised OverflowError on integer-to-float conversion of 2**n.
        self.assertAlmostEqual(analyze._exact_sign_pvalue(512, 512), 1.0, places=12)
        self.assertAlmostEqual(analyze._exact_sign_pvalue(1500, 1500), 1.0, places=12)
        p_extreme = analyze._exact_sign_pvalue(1024, 0)
        self.assertGreaterEqual(p_extreme, 0.0)
        self.assertLess(p_extreme, 1e-300)
        p_zero = analyze._exact_sign_pvalue(2000, 0)
        self.assertEqual(p_zero, 0.0)
        p_mid = analyze._exact_sign_pvalue(600, 500)
        self.assertGreater(p_mid, 0.002)
        self.assertLess(p_mid, 0.004)

    def test_parse_trace_resilience_to_bad_utf8_nondict_bad_numbers_and_empty_call_id(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            trace = Path(td) / "trace.jsonl"
            raw_bytes = b"\n".join(
                [
                    b'{"type": "usage", "input": 100, "output": "25"}',
                    b'{"type": "usage", "input": "not-a-num", "output": true}',
                    b'{"type": "usage", "input": [], "output": null}',
                    b'{"type": "context", "used": "bad"}',
                    b"123",
                    b'"just a string"',
                    b"[1, 2, 3]",
                    b"null",
                    b'{"type": "note", "text": "bad utf8 \xff\xfe bytes"}',
                    b"{not valid json",
                    # Empty/missing call IDs on tool_end must NOT pollute tool_results.
                    b'{"type": "tool_end", "call": "", "isError": true}',
                    b'{"type": "tool_end", "isError": true}',
                    b'{"type": "tool_end", "call": 123, "isError": true}',
                    b'{"type": "tool_start", "tool": "edit", "args": {"path": "a.py"}}',
                    b'{"type": "tool_start", "call": "c1", "tool": "run", "args": {"command": "ls"}}',
                    b'{"type": "tool_end", "call": "c1", "isError": false}',
                ]
            )
            trace.write_bytes(raw_bytes)
            traj = analyze.parse_trace(trace)
            self.assertEqual(traj["tokens_in"], 100)
            self.assertEqual(traj["tokens_out"], 25)
            self.assertEqual(traj["tool_calls"], 2)
            self.assertEqual(traj["run_calls"], 1)
            self.assertEqual(traj["tool_errors"], 0)
            self.assertEqual(traj["edit_errors"], 0)

    def test_enrich_run_handles_null_and_relocated_trace_path(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            run_dir = Path(td) / "moved_run"
            for idx, trace_field in enumerate(
                [None, "/nonexistent/ci/runner/task/t2/trace.jsonl"], start=1
            ):
                tdir = run_dir / "task1" / f"t{idx}"
                tdir.mkdir(parents=True)
                _write_trace(
                    tdir / "trace.jsonl",
                    [
                        {"type": "usage", "input": 200, "output": 50},
                        {"type": "tool_start", "call": "c1", "tool": "run", "args": {"command": "ok"}},
                        {"type": "tool_end", "call": "c1", "isError": False},
                    ],
                )
                (tdir / "result.json").write_text(
                    json.dumps(
                        {
                            "task_id": "task1",
                            "category": "coding",
                            "model": "test-m",
                            "passed": True,
                            "score": 1.0,
                            "wall_ms": 100,
                            "timed_out": False,
                            "turn_reasons": ["done"],
                            "trace_path": trace_field,
                        }
                    ),
                    encoding="utf-8",
                )

            rep = analyze.enrich_run(run_dir)
            self.assertEqual(rep["total"], 2)
            self.assertEqual(rep["passed"], 2)
            self.assertEqual(rep["mean_tools"], 1.0)
            self.assertEqual(rep["mean_tokens"], 250.0)

    def test_compare_runs_pairs_by_example_id_and_numeric_order(self) -> None:
        def seed(root: Path, trials: list[tuple[int, bool]]) -> None:
            for tnum, passed in trials:
                tdir = root / "task1" / f"t{tnum}"
                tdir.mkdir(parents=True, exist_ok=True)
                _write_trace(tdir / "trace.jsonl", [{"type": "usage", "input": 10, "output": 5}])
                (tdir / "result.json").write_text(
                    json.dumps(
                        {
                            "task_id": "task1",
                            "category": "coding",
                            "model": "m",
                            "passed": passed,
                            "score": 1.0 if passed else 0.0,
                            "wall_ms": 100,
                            "timed_out": False,
                            "turn_reasons": ["done"],
                            "trace_path": str(tdir / "trace.jsonl"),
                        }
                    ),
                    encoding="utf-8",
                )

        with tempfile.TemporaryDirectory() as td:
            # Run A has t1=Pass, t2=Fail, t3=Pass.
            # Run B has t1..t10 where t1=Pass, t2=Fail, t3=Pass, t10=Pass.
            # Lexicographic pairing would mis-pair A:t2 (Fail) with B:t10 (Pass) -> bogus win!
            dir_a = Path(td) / "run_a"
            dir_b = Path(td) / "run_b"
            seed(dir_a, [(1, True), (2, False), (3, True)])
            seed(
                dir_b,
                [(1, True), (2, False), (3, True)] + [(i, True) for i in range(4, 11)],
            )
            md = analyze.compare_runs(dir_a, dir_b)
            self.assertIn("Shared paired trials**: 3 across 1 tasks", md)
            self.assertIn("0 wins / 0 losses / 3 ties", md)

            # Sparse trial IDs (t1, t3 vs t1, t2, t3) must pair t1-t1 and t3-t3, not t3-t2.
            dir_c = Path(td) / "run_c"
            dir_d = Path(td) / "run_d"
            seed(dir_c, [(1, True), (3, False)])
            seed(dir_d, [(1, True), (2, True), (3, False)])
            md2 = analyze.compare_runs(dir_c, dir_d)
            self.assertIn("Shared paired trials**: 2 across 1 tasks", md2)
            self.assertIn("0 wins / 0 losses / 2 ties", md2)

            # Disjoint trial IDs under same task must not divide by zero.
            dir_e = Path(td) / "run_e"
            dir_f = Path(td) / "run_f"
            seed(dir_e, [(1, True)])
            seed(dir_f, [(2, True)])
            self.assertIn("No overlapping trials", analyze.compare_runs(dir_e, dir_f))


class TestMockMcpHardening(unittest.TestCase):
    def test_parse_error_invalid_request_and_notifications(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            ledger = Path(td) / "ledger.jsonl"

            # Malformed JSON -> -32700 Parse error
            resp = mock_mcp.handle_line("{bad json", ledger)
            self.assertIsNotNone(resp)
            assert resp is not None
            self.assertEqual(resp["id"], None)
            self.assertEqual(resp["error"]["code"], -32700)

            # Non-object JSON -> -32600 Invalid Request
            for non_obj in ("[1, 2]", "42", '"hello"', "null", "true"):
                resp = mock_mcp.handle_line(non_obj, ledger)
                self.assertIsNotNone(resp)
                assert resp is not None
                self.assertEqual(resp["id"], None)
                self.assertEqual(resp["error"]["code"], -32600)

            # Notifications (no "id" key) -> MUST NOT emit any reply
            for notif in (
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                {"jsonrpc": "2.0", "method": "initialize"},
                {"jsonrpc": "2.0", "method": "tools/list"},
                {"jsonrpc": "2.0", "method": "tools/call", "params": {"name": "lookup_order", "arguments": {"order_id": "ORD-42"}}},
                {"jsonrpc": "2.0", "method": "unknown/notification"},
            ):
                self.assertIsNone(mock_mcp.handle_line(json.dumps(notif), ledger))

    def test_params_arguments_and_amount_cents_validation(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            ledger = Path(td) / "ledger.jsonl"

            # Non-dict params -> -32602
            resp = mock_mcp.handle_line(
                json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": ["bad"]}),
                ledger,
            )
            assert resp is not None
            self.assertEqual(resp["error"]["code"], -32602)

            # Non-dict arguments -> -32602
            resp = mock_mcp.handle_line(
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/call",
                        "params": {"name": "apply_credit", "arguments": ["bad"]},
                    }
                ),
                ledger,
            )
            assert resp is not None
            self.assertEqual(resp["error"]["code"], -32602)

            # Unhashable order_id in lookup_order -> MCP isError: True (no crash)
            resp = mock_mcp.handle_line(
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": {"name": "lookup_order", "arguments": {"order_id": {"nested": 1}}},
                    }
                ),
                ledger,
            )
            assert resp is not None
            self.assertTrue(resp["result"]["isError"])

            # Invalid amount_cents (including bool!) -> MCP isError: True, nothing written
            for bad_amount in (True, False, "2350", 23.5, None, [], {}):
                resp = mock_mcp.handle_line(
                    json.dumps(
                        {
                            "jsonrpc": "2.0",
                            "id": 4,
                            "method": "tools/call",
                            "params": {
                                "name": "apply_credit",
                                "arguments": {
                                    "order_id": "ORD-42",
                                    "amount_cents": bad_amount,
                                    "reason": "test",
                                },
                            },
                        }
                    ),
                    ledger,
                )
                assert resp is not None
                self.assertTrue(
                    resp["result"]["isError"],
                    msg=f"expected isError for amount_cents={bad_amount!r}",
                )
            self.assertFalse(ledger.exists())

            # Valid apply_credit succeeds and appends ledger record
            resp = mock_mcp.handle_line(
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": 5,
                        "method": "tools/call",
                        "params": {
                            "name": "apply_credit",
                            "arguments": {
                                "order_id": "ORD-42",
                                "amount_cents": 2350,
                                "reason": "damaged items",
                            },
                        },
                    }
                ),
                ledger,
            )
            assert resp is not None
            self.assertNotIn("isError", resp["result"])
            rows = [json.loads(line) for line in ledger.read_text(encoding="utf-8").splitlines()]
            self.assertEqual(rows, [{"order_id": "ORD-42", "amount_cents": 2350, "reason": "damaged items"}])

    def test_stdio_process_survives_malformed_inputs(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            ledger = Path(td) / "ledger.jsonl"
            script = Path(__file__).resolve().parent / "mock_mcp.py"
            stdin_lines = [
                "{broken",
                "[]",
                json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                json.dumps({"jsonrpc": "2.0", "method": "initialize"}),
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": 10,
                        "method": "tools/call",
                        "params": {
                            "name": "apply_credit",
                            "arguments": {"order_id": "ORD-42", "amount_cents": True, "reason": "bad"},
                        },
                    }
                ),
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": 11,
                        "method": "tools/call",
                        "params": {"name": "lookup_order", "arguments": {"order_id": "ORD-42"}},
                    }
                ),
            ]
            env = {**os.environ, "EVAL_MCP_LEDGER": str(ledger)}
            proc = subprocess.run(
                [sys.executable, str(script)],
                input="\n".join(stdin_lines) + "\n",
                text=True,
                capture_output=True,
                env=env,
                timeout=10,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)
            replies = [json.loads(line) for line in proc.stdout.splitlines() if line.strip()]
            # Expect 4 replies: parse error, invalid request, bool amount_cents error, valid lookup_order.
            # Zero replies for the 2 notifications.
            self.assertEqual(len(replies), 4)
            self.assertEqual(replies[0]["error"]["code"], -32700)
            self.assertEqual(replies[1]["error"]["code"], -32600)
            self.assertEqual(replies[2]["id"], 10)
            self.assertTrue(replies[2]["result"]["isError"])
            self.assertEqual(replies[3]["id"], 11)
            self.assertIn("ORD-42", replies[3]["result"]["content"][0]["text"])


if __name__ == "__main__":
    unittest.main()
