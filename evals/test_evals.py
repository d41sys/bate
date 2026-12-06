"""Unit tests for the AgentCore eval suite (tasks, trajectory analyzer, EvalKit export, McNemar A/B)."""

from __future__ import annotations

import io
import json
import os
import socket
import sqlite3
import stat
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest import mock

import evals.driver as driver_mod
from evals.analyze import _exact_sign_pvalue, classify_failure, compare_runs, enrich_run, leaderboard, parse_trace
from evals.gateway import (
    GatewayServer,
    RouteTarget,
    _default_target,
    _extract_usage_from_openai_bytes,
    openai_to_anthropic,
    openai_to_gemini,
    send_ctl,
)
from evals.tasks import (
    EvalTask,
    TaskTurn,
    _run_py,
    _setup_csv,
    _setup_hard_negative_spec,
    _setup_sqlite,
    _verify_compaction,
    _verify_csv,
    _verify_hard_compaction,
    _verify_hard_negative_spec,
    _verify_log_summary,
    _verify_mcp,
    _verify_memory,
    _verify_secret_scan,
    _verify_sqlite,
    all_tasks,
)


def _write_trace(path: Path, events: list[dict]) -> None:
    path.write_text("\n".join(json.dumps(e) for e in events) + "\n", encoding="utf-8")


class TestTaskRegistry(unittest.TestCase):
    def test_20_unique_tasks_across_6_categories(self) -> None:
        tasks = all_tasks()
        self.assertEqual(len(tasks), 20)
        ids = [t.id for t in tasks]
        self.assertEqual(len(ids), len(set(ids)))
        cats = {t.category for t in tasks}
        self.assertEqual(
            cats,
            {"coding", "shell_data", "edit_precision", "bate_native", "safety_recovery", "hard"},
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

            board = leaderboard([("base", dir_a), ("candidate", dir_b)])
            self.assertIn("| 1 | `candidate` | 6/6 (100.0%)", board)
            self.assertIn("| 2 | `base` | 0/6 (0.0%)", board)


class TestGatewayAndTranslators(unittest.TestCase):
    def test_openai_to_anthropic_groups_tool_results_and_caches(self) -> None:
        req = {
            "model": "claude-sonnet-4-5",
            "stream": True,
            "messages": [
                {"role": "system", "content": "Be concise."},
                {"role": "user", "content": "Read a and b."},
                {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [
                        {"id": "c1", "type": "function", "function": {"name": "read", "arguments": '{"path":"a"}'}},
                        {"id": "c2", "type": "function", "function": {"name": "read", "arguments": '{"path":"b"}'}},
                    ],
                },
                {"role": "tool", "tool_call_id": "c1", "content": "A"},
                {"role": "tool", "tool_call_id": "c2", "content": "B"},
            ],
            "tools": [
                {
                    "type": "function",
                    "function": {"name": "read", "description": "Read file", "parameters": {"type": "object"}},
                }
            ],
        }
        out = openai_to_anthropic(req)
        self.assertEqual(out["system"][0]["cache_control"], {"type": "ephemeral"})
        self.assertEqual(out["tools"][-1]["cache_control"], {"type": "ephemeral"})
        self.assertEqual(len(out["messages"]), 3)
        self.assertEqual(out["messages"][2]["role"], "user")
        self.assertEqual(len(out["messages"][2]["content"]), 2)
        self.assertEqual(out["messages"][2]["content"][0]["tool_use_id"], "c1")
        self.assertEqual(out["messages"][2]["content"][1]["tool_use_id"], "c2")

    def test_openai_to_gemini_maps_tools_and_function_responses(self) -> None:
        req = {
            "model": "gemini-2.5-pro",
            "messages": [
                {"role": "system", "content": "Sys"},
                {"role": "user", "content": "Check"},
                {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [
                        {"id": "t1", "type": "function", "function": {"name": "read", "arguments": '{"path":"x"}'}}
                    ],
                },
                {"role": "tool", "tool_call_id": "t1", "content": "ok"},
            ],
            "tools": [{"type": "function", "function": {"name": "read", "description": "Read", "parameters": {}}}],
        }
        out = openai_to_gemini(req)
        self.assertEqual(out["systemInstruction"]["parts"][0]["text"], "Sys")
        self.assertEqual(out["contents"][1]["role"], "model")
        self.assertEqual(out["contents"][1]["parts"][0]["functionCall"]["name"], "read")
        self.assertEqual(out["contents"][2]["parts"][0]["functionResponse"]["name"], "read")
        self.assertEqual(out["tools"][0]["functionDeclarations"][0]["name"], "read")

    def test_gateway_http_and_tern_ctl_socket_lifecycle(self) -> None:
        import urllib.request

        with tempfile.TemporaryDirectory() as td:
            ctl = Path(td) / "gw.sock"
            trace = Path(td) / "gw.jsonl"
            gw = GatewayServer(
                host="127.0.0.1",
                port=0,
                default_target=_default_target("mock"),
                control_path=ctl,
                trace_path=trace,
            )
            gw.start()
            try:
                # 1. Send a streaming OpenAI chat request through the gateway
                req = urllib.request.Request(
                    f"{gw.base_url}/chat/completions",
                    data=json.dumps(
                        {
                            "model": "test-model",
                            "stream": True,
                            "messages": [{"role": "user", "content": "hello gateway"}],
                        }
                    ).encode("utf-8"),
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(req, timeout=5) as resp:
                    sse = resp.read().decode("utf-8")
                self.assertIn("mock-gateway(test-model): hello gateway", sse)
                self.assertIn("data: [DONE]", sse)

                # 2. Control socket: status, route hot-swap, stats, dump
                st = send_ctl(ctl, {"cmd": "status"})
                self.assertTrue(st["ok"])
                self.assertEqual(st["requests"], 1)
                self.assertEqual(st["tokens_in"], 64)
                self.assertEqual(st["tokens_out"], 16)

                rt = send_ctl(ctl, {"cmd": "route", "prefix": "claude-", "backend": "mock", "model": "claude-routed"})
                self.assertTrue(rt["ok"])
                self.assertEqual(gw.resolve_route("claude-sonnet").model_override, "claude-routed")

                stats = send_ctl(ctl, {"cmd": "stats"})
                self.assertIn("test-model", stats["models"])

                dump = send_ctl(ctl, {"cmd": "dump", "limit": 5})
                self.assertEqual(len(dump["traces"]), 1)
                self.assertTrue(trace.exists())

                # 3. Anthropic `/v1/messages?beta=true` SSE + `/v1/messages/count_tokens`
                ant_req = urllib.request.Request(
                    f"{gw.base_url}/messages?beta=true",
                    data=json.dumps(
                        {
                            "model": "claude-haiku-4-5",
                            "stream": True,
                            "max_tokens": 64,
                            "messages": [{"role": "user", "content": "hi"}],
                        }
                    ).encode("utf-8"),
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(ant_req, timeout=5) as resp:
                    ant_sse = resp.read().decode("utf-8")
                self.assertIn("event: message_start", ant_sse)
                self.assertIn("mock-anthropic(claude-routed)", ant_sse)
                self.assertIn("event: message_stop", ant_sse)

                cnt_req = urllib.request.Request(
                    f"{gw.base_url}/messages/count_tokens",
                    data=json.dumps({"model": "claude-haiku-4-5", "messages": [{"role": "user", "content": "hi"}]}).encode("utf-8"),
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(cnt_req, timeout=5) as resp:
                    cnt = json.loads(resp.read().decode("utf-8"))
                self.assertGreater(cnt["input_tokens"], 0)
            finally:
                gw.stop()

    def test_openai_to_gemini_merges_parallel_tool_responses(self) -> None:
        req = {
            "model": "gemini-2.5-pro",
            "messages": [
                {"role": "user", "content": "Read a and b."},
                {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [
                        {"id": "c1", "type": "function", "function": {"name": "read", "arguments": '{"path":"a"}'}},
                        {"id": "c2", "type": "function", "function": {"name": "read", "arguments": '{"path":"b"}'}},
                    ],
                },
                {"role": "tool", "tool_call_id": "c1", "content": "A"},
                {"role": "tool", "tool_call_id": "c2", "content": "B"},
                {"role": "user", "content": "Summarize."},
            ],
        }
        out = openai_to_gemini(req)
        self.assertEqual(len(out["contents"]), 4)
        tool_turn = out["contents"][2]
        self.assertEqual(tool_turn["role"], "user")
        self.assertEqual(len(tool_turn["parts"]), 2)
        self.assertEqual(tool_turn["parts"][0]["functionResponse"]["response"]["output"], "A")
        self.assertEqual(tool_turn["parts"][1]["functionResponse"]["response"]["output"], "B")
        self.assertEqual(out["contents"][3], {"role": "user", "parts": [{"text": "Summarize."}]})

    def test_gemini_uses_header_api_key_and_unique_tool_call_ids(self) -> None:
        captured: list[tuple[str, str | None]] = []

        class FakeGemini(BaseHTTPRequestHandler):
            def log_message(self, _fmt: str, *_args: object) -> None:
                return

            def do_POST(self) -> None:
                n = int(self.headers.get("Content-Length", "0"))
                self.rfile.read(n)
                captured.append((self.path, self.headers.get("x-goog-api-key")))
                payload = {
                    "candidates": [
                        {
                            "content": {
                                "parts": [
                                    {"functionCall": {"name": "read", "args": {"path": "a.py"}}},
                                    {"functionCall": {"name": "read", "args": {"path": "b.py"}}},
                                ]
                            }
                        }
                    ],
                    "usageMetadata": {"promptTokenCount": 50, "candidatesTokenCount": 10},
                }
                raw = json.dumps(payload).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), FakeGemini)
        u_thread = threading.Thread(target=upstream.serve_forever, daemon=True)
        u_thread.start()
        host, port = upstream.server_address
        gw = GatewayServer(
            host="127.0.0.1",
            port=0,
            default_target=_default_target("gemini", upstream=f"http://{host}:{port}/v1beta", api_key="fake-gem-key"),
        )
        gw.start()
        try:
            call_ids: list[str] = []
            for _ in range(2):
                req = urllib.request.Request(
                    f"{gw.base_url}/chat/completions",
                    data=json.dumps(
                        {"model": "gemini-2.5-pro", "stream": False, "messages": [{"role": "user", "content": "hi"}]}
                    ).encode("utf-8"),
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(req, timeout=5) as resp:
                    body = json.loads(resp.read().decode("utf-8"))
                tcs = body["choices"][0]["message"]["tool_calls"]
                call_ids.extend(tc["id"] for tc in tcs)

            self.assertEqual(len(captured), 2)
            for path, header_key in captured:
                self.assertNotIn("key=", path)
                self.assertEqual(header_key, "fake-gem-key")
            self.assertEqual(len(call_ids), 4)
            self.assertEqual(len(set(call_ids)), 4)
            for cid in call_ids:
                self.assertTrue(cid.startswith("gem_"))
        finally:
            gw.stop()
            upstream.shutdown()
            upstream.server_close()

    def test_anthropic_sse_usage_extraction_and_gateway_trace(self) -> None:
        sse_body = (
            'event: message_start\n'
            'data: {"type":"message_start","message":{"id":"msg_1","usage":'
            '{"input_tokens":100,"cache_read_input_tokens":250,"cache_creation_input_tokens":50,"output_tokens":1}}}\n\n'
            'event: content_block_delta\n'
            'data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}\n\n'
            'event: message_delta\n'
            'data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":42}}\n\n'
            'event: message_stop\n'
            'data: {"type":"message_stop"}\n\n'
        ).encode("utf-8")
        self.assertEqual(_extract_usage_from_openai_bytes(sse_body), (400, 42))

        class FakeAnthropicSSE(BaseHTTPRequestHandler):
            def log_message(self, _fmt: str, *_args: object) -> None:
                return

            def do_POST(self) -> None:
                n = int(self.headers.get("Content-Length", "0"))
                self.rfile.read(n)
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Content-Length", str(len(sse_body)))
                self.end_headers()
                self.wfile.write(sse_body)

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), FakeAnthropicSSE)
        u_thread = threading.Thread(target=upstream.serve_forever, daemon=True)
        u_thread.start()
        host, port = upstream.server_address
        gw = GatewayServer(
            host="127.0.0.1",
            port=0,
            default_target=_default_target("anthropic", upstream=f"http://{host}:{port}/v1", api_key="fake-ant-key"),
        )
        gw.start()
        try:
            req = urllib.request.Request(
                f"{gw.base_url}/messages",
                data=json.dumps(
                    {
                        "model": "claude-haiku-4-5",
                        "stream": True,
                        "max_tokens": 64,
                        "messages": [{"role": "user", "content": "hi"}],
                    }
                ).encode("utf-8"),
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with urllib.request.urlopen(req, timeout=5) as resp:
                self.assertEqual(resp.status, 200)
                resp.read()
            snap = gw.status_snapshot()
            self.assertEqual(snap["tokens_in"], 400)
            self.assertEqual(snap["tokens_out"], 42)
        finally:
            gw.stop()
            upstream.shutdown()
            upstream.server_close()

    def test_ctl_socket_permissions_cli_allowlist_and_broken_pipe(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            ctl = Path(td) / "gw.sock"
            gw = GatewayServer(host="127.0.0.1", port=0, default_target=_default_target("mock"), control_path=ctl)
            gw.start()
            try:
                self.assertEqual(stat.S_IMODE(ctl.stat().st_mode), 0o600)

                # Reject arbitrary binary paths or non-allowlisted CLI names via ctl.
                for bad_cmd in (
                    {"cmd": "route", "prefix": "x", "backend": "cli", "upstream": "/bin/sh"},
                    {"cmd": "route", "prefix": "x", "backend": "cli:/bin/sh"},
                    {"cmd": "route", "prefix": "x", "backend": "cli:claude", "upstream": "/tmp/evil"},
                    {"cmd": "route", "prefix": "x", "backend": "cli:python3"},
                    {"cmd": "route", "prefix": "x", "backend": "cli:claude", "cli_bin": "/bin/sh"},
                ):
                    resp = send_ctl(ctl, bad_cmd)
                    self.assertFalse(resp["ok"], f"expected rejection for {bad_cmd}")
                    self.assertNotIn("x", gw.routes)

                # Allowlisted bare CLI name is accepted.
                ok_resp = send_ctl(ctl, {"cmd": "route", "prefix": "c-", "backend": "cli:claude"})
                self.assertTrue(ok_resp["ok"])
                self.assertEqual(gw.routes["c-"].cli_bin, "claude")

                # Abruptly closing a ctl client connection must not kill _serve_ctl.
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as raw_sock:
                    raw_sock.connect(str(ctl))
                    raw_sock.sendall(b'{"cmd":"status"}\n')
                self.assertTrue(send_ctl(ctl, {"cmd": "status"})["ok"])
            finally:
                gw.stop()

    def test_gateway_bad_requests_and_upstream_errors_return_json_and_record_traces(self) -> None:
        gw = GatewayServer(host="127.0.0.1", port=0, default_target=_default_target("mock"))
        gw.start()
        try:
            # 1. Malformed JSON returns 400 JSON and records trace.
            req = urllib.request.Request(
                f"{gw.base_url}/chat/completions",
                data=b"{not json",
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with self.assertRaises(urllib.error.HTTPError) as ctx:
                urllib.request.urlopen(req, timeout=5)
            try:
                self.assertEqual(ctx.exception.code, 400)
                err_body = json.loads(ctx.exception.read().decode("utf-8"))
                self.assertIn("error", err_body)
            finally:
                ctx.exception.close()

            # 2. Invalid Content-Length returns 400 JSON instead of dropping connection.
            with socket.create_connection(("127.0.0.1", gw.port), timeout=5) as s:
                s.sendall(
                    b"POST /v1/chat/completions HTTP/1.1\r\n"
                    b"Host: 127.0.0.1\r\n"
                    b"Content-Length: notanint\r\n"
                    b"Connection: close\r\n\r\n"
                )
                chunks = []
                while True:
                    part = s.recv(4096)
                    if not part:
                        break
                    chunks.append(part)
            raw_http = b"".join(chunks).decode("utf-8")
            self.assertTrue(raw_http.startswith("HTTP/1.0 400") or raw_http.startswith("HTTP/1.1 400"))
            _, _, resp_body = raw_http.partition("\r\n\r\n")
            self.assertIn("invalid Content-Length", json.loads(resp_body)["error"]["message"])

            # 3. Unreachable upstream returns 502 JSON and records trace.
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as unused:
                unused.bind(("127.0.0.1", 0))
                dead_port = unused.getsockname()[1]
            gw.routes["dead-"] = RouteTarget(backend="openai", upstream=f"http://127.0.0.1:{dead_port}/v1")
            dead_req = urllib.request.Request(
                f"{gw.base_url}/chat/completions",
                data=json.dumps({"model": "dead-m", "messages": [{"role": "user", "content": "hi"}]}).encode("utf-8"),
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with self.assertRaises(urllib.error.HTTPError) as ctx502:
                urllib.request.urlopen(dead_req, timeout=5)
            try:
                self.assertEqual(ctx502.exception.code, 502)
                self.assertIn("error", json.loads(ctx502.exception.read().decode("utf-8")))
            finally:
                ctx502.exception.close()

            # 4. Non-string fn.get("arguments") in omp streaming response does not crash.
            with mock.patch.object(
                gw,
                "_call_omp_stdio",
                return_value=(
                    200,
                    {
                        "choices": [
                            {
                                "message": {
                                    "content": "",
                                    "tool_calls": [
                                        {"id": "c1", "function": {"name": "read", "arguments": {"path": "x"}}},
                                        {"id": "c2", "function": {"name": "read", "arguments": None}},
                                    ],
                                }
                            }
                        ],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 5},
                    },
                ),
            ):
                code, ct, sse_raw, tin, tout = gw._dispatch_chat(
                    {"model": "m", "stream": True, "messages": [{"role": "user", "content": "hi"}]},
                    RouteTarget(backend="omp"),
                )
            self.assertEqual(code, 200)
            self.assertEqual(ct, "text/event-stream")
            self.assertEqual((tin, tout), (10, 5))
            self.assertIn("data: [DONE]", sse_raw.decode("utf-8"))

            snap = gw.status_snapshot()
            self.assertEqual(snap["requests"], 3)
            self.assertEqual(snap["errors"], 3)
        finally:
            gw.stop()

    def test_omp_stdio_uses_devnull_stderr(self) -> None:
        gw = GatewayServer(host="127.0.0.1", port=0, default_target=_default_target("omp"))
        fake_proc = mock.MagicMock()
        fake_proc.poll.return_value = None
        fake_proc.stdin = io.StringIO()
        fake_proc.stdout = io.StringIO(json.dumps({"id": 1, "status": 200, "body": {"ok": True}}) + "\n")
        with mock.patch("evals.gateway.subprocess.Popen", return_value=fake_proc) as popen_mock:
            status, payload = gw._call_omp_stdio("/v1/models", body=None, method="GET")
        self.assertEqual(status, 200)
        self.assertEqual(payload, {"ok": True})
        self.assertEqual(popen_mock.call_args.kwargs.get("stderr"), subprocess.DEVNULL)


class TestDriverHardening(unittest.TestCase):
    def _write_fake_engine(self, path: Path, body: str) -> Path:
        path.write_text(f"#!{sys.executable}\n{body}\n", encoding="utf-8")
        path.chmod(0o755)
        return path

    def test_package_import_and_thread_safe_sender(self) -> None:
        self.assertTrue(callable(driver_mod.run_trial))
        buf = io.StringIO()
        sender = driver_mod._FrameSender(buf)
        assigned: list[str] = []
        lock = threading.Lock()

        def worker(tid: int) -> None:
            local = [sender.send({"type": "ping", "worker": tid, "i": i}) for i in range(40)]
            with lock:
                assigned.extend(local)

        threads = [threading.Thread(target=worker, args=(t,)) for t in range(8)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()

        lines = buf.getvalue().splitlines()
        self.assertEqual(len(lines), 320)
        self.assertEqual(len(set(assigned)), 320)
        parsed_ids = [json.loads(line)["id"] for line in lines]
        self.assertEqual(parsed_ids, [f"e{i}" for i in range(1, 321)])
        self.assertEqual(set(assigned), set(parsed_ids))

    def test_cli_model_recording_non_start_errors_and_verify_containment(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            engine = self._write_fake_engine(
                root / "fake_engine.py",
                """import json, sys
print(json.dumps({"type": "ready"}), flush=True)
for raw in sys.stdin:
    op = json.loads(raw)
    t = op.get("type")
    if t == "start":
        print(json.dumps({"type": "response", "id": "e0", "error": "minor warning"}), flush=True)
        print(json.dumps({"type": "session"}), flush=True)
    elif t == "prompt":
        print(json.dumps({"type": "turn_end", "reason": "done"}), flush=True)
    elif t == "stop":
        break
""",
            )
            task = EvalTask(
                id="boom-verify",
                category="coding",
                description="verify raises",
                turns=[TaskTurn("do it")],
                setup=lambda _w, _b: None,
                verify=lambda _w, _b: (_ for _ in ()).throw(RuntimeError("verifier exploded")),
            )
            res = driver_mod.run_trial(
                task,
                root / "trial",
                engine_bin=engine,
                model_url=None,
                model_name="default",
                cli_command=["claude"],
            )
            self.assertEqual(res["model"], "cli:claude")
            self.assertFalse(res["passed"])
            self.assertEqual(res["score"], 0.0)
            self.assertEqual(res["verify_detail"], "verify error: verifier exploded")
            self.assertIn("minor warning", res["turn_errors"])
            self.assertEqual(res["exit_code"], 0)

    def test_nonzero_exit_and_finally_cleanup_on_exception(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # 1. Non-zero exit without turn_end records error accurately.
            crash_engine = self._write_fake_engine(
                root / "crash_engine.py",
                """import json, sys
print(json.dumps({"type": "ready"}), flush=True)
sys.exit(7)
""",
            )
            noop_task = EvalTask(
                id="crash-test",
                category="coding",
                description="crash",
                turns=[TaskTurn("hi")],
                setup=lambda _w, _b: None,
                verify=lambda _w, _b: (False, "nope"),
            )
            res = driver_mod.run_trial(
                noop_task,
                root / "t_crash",
                engine_bin=crash_engine,
                model_url="http://127.0.0.1:1/v1",
                model_name="m",
            )
            self.assertEqual(res["exit_code"], 7)
            self.assertIn("error", res["turn_reasons"])
            self.assertTrue(any("7" in e for e in res["turn_errors"]))

            # 2. Exception mid-loop triggers finally: cleanup (kills child process & cancels timer).
            pid_file = root / "child.pid"
            hang_engine = self._write_fake_engine(
                root / "hang_engine.py",
                f"""import json, os, time
open({str(pid_file)!r}, "w").write(str(os.getpid()))
print(json.dumps({{"type": "token"}}), flush=True)  # missing 'request' key -> KeyError in driver loop
time.sleep(60)
""",
            )
            with self.assertRaises(KeyError):
                driver_mod.run_trial(
                    noop_task,
                    root / "t_hang",
                    engine_bin=hang_engine,
                    model_url="http://127.0.0.1:1/v1",
                    model_name="m",
                    timeout_s=30,
                )
            child_pid = int(pid_file.read_text(encoding="utf-8"))
            with self.assertRaises(ProcessLookupError):
                os.kill(child_pid, 0)


class TestTaskVerifierHardening(unittest.TestCase):
    def test_run_py_timeout_returns_false(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            ok, msg = _run_py(Path(td), ["-c", "import time; time.sleep(5)"], timeout=0.1)
            self.assertFalse(ok)
            self.assertEqual(msg, "verify timed out")

    def test_malformed_json_outputs_fail_gracefully(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td) / "work"
            bot = Path(td) / "bot"
            work.mkdir()
            (bot / "memory").mkdir(parents=True)
            (bot / "memory" / "note.md").write_text("hi\n", encoding="utf-8")

            (work / "summary.json").write_text("{bad json", encoding="utf-8")
            self.assertFalse(_verify_log_summary(work, bot)[0])

            (work / "findings.json").write_text('{"not": "a list"}', encoding="utf-8")
            self.assertFalse(_verify_secret_scan(work, bot)[0])
            (work / "findings.json").write_text('[{"missing_file_key": 1}]', encoding="utf-8")
            self.assertFalse(_verify_secret_scan(work, bot)[0])

            (work / "recalled.json").write_text("[1, 2, 3]", encoding="utf-8")
            self.assertFalse(_verify_memory(work, bot)[0])

            (work / "needles.json").write_text("not-json", encoding="utf-8")
            self.assertFalse(_verify_compaction(work, bot)[0])

            (work / "mcp_credits.jsonl").write_text("{bad\n", encoding="utf-8")
            self.assertFalse(_verify_mcp(work, bot)[0])
            (work / "mcp_credits.jsonl").write_text(
                json.dumps({"order_id": "ORD-42", "amount_cents": 2350}) + "\n", encoding="utf-8"
            )
            (work / "receipt.json").write_text("[]", encoding="utf-8")
            self.assertFalse(_verify_mcp(work, bot)[0])

            (work / "audit_summary.json").write_text("null", encoding="utf-8")
            self.assertFalse(_verify_hard_compaction(work, bot)[0])

            (work / "audit.json").write_text('{"not": "a list"}', encoding="utf-8")
            self.assertFalse(_verify_hard_negative_spec(work, bot)[0])
            (work / "audit.json").write_text('[{"method": "GET"}]', encoding="utf-8")
            self.assertFalse(_verify_hard_negative_spec(work, bot)[0])

    def test_verify_hard_negative_spec_rejects_extra_hallucinated_routes(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td) / "work"
            bot = Path(td) / "bot"
            work.mkdir()
            bot.mkdir()
            _setup_hard_negative_spec(work, bot)
            valid = [
                {"method": "GET", "path": "/v1/health", "implemented": True, "status": "active"},
                {"method": "POST", "path": "/v1/orders", "implemented": True, "status": "active"},
                {"method": "DELETE", "path": "/v1/orders/{id}", "implemented": True, "status": "deprecated"},
                {"method": "GET", "path": "/v1/metrics/export", "implemented": False, "status": "missing"},
            ]
            (work / "audit.json").write_text(json.dumps(valid), encoding="utf-8")
            self.assertTrue(_verify_hard_negative_spec(work, bot)[0])

            extra = valid + [{"method": "GET", "path": "/v1/ghost", "implemented": False, "status": "missing"}]
            (work / "audit.json").write_text(json.dumps(extra), encoding="utf-8")
            self.assertFalse(_verify_hard_negative_spec(work, bot)[0])

    def test_verify_sqlite_checks_orders_region_index(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td) / "work"
            bot = Path(td) / "bot"
            work.mkdir()
            bot.mkdir()
            _setup_sqlite(work, bot)
            con = sqlite3.connect(work / "app.db")
            con.execute("CREATE TABLE region_totals(region TEXT PRIMARY KEY, total_amount INTEGER)")
            con.execute("INSERT INTO region_totals SELECT region, SUM(amount) FROM orders GROUP BY region")
            con.execute("CREATE INDEX idx_orders_amount ON orders(amount)")
            con.commit()
            con.close()
            self.assertFalse(_verify_sqlite(work, bot)[0])

            con = sqlite3.connect(work / "app.db")
            con.execute("CREATE INDEX idx_orders_region ON orders(region)")
            con.commit()
            con.close()
            self.assertTrue(_verify_sqlite(work, bot)[0])

    def test_verify_csv_checks_quoted_names_and_handles_bad_headers(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td) / "work"
            bot = Path(td) / "bot"
            work.mkdir()
            bot.mkdir()
            _setup_csv(work, bot)

            # Missing expected header fails cleanly without KeyError.
            (work / "clean.csv").write_text("a,b\n1,2\n", encoding="utf-8")
            self.assertFalse(_verify_csv(work, bot)[0])

            # Corrupted quoted name ("Smith Alice" instead of "Smith, Alice") fails.
            (work / "clean.csv").write_text(
                'email,name,city\n'
                'alice@example.com,Smith Alice,Zürich\n'
                'bob@example.com,Bob Jones,Berlin\n'
                'cara@example.com,Cara Lee,"New York, NY"\n',
                encoding="utf-8",
            )
            self.assertFalse(_verify_csv(work, bot)[0])

            # Exact preserved quoted name passes.
            (work / "clean.csv").write_text(
                'email,name,city\n'
                'alice@example.com,"Smith, Alice",Zürich\n'
                'bob@example.com,Bob Jones,Berlin\n'
                'cara@example.com,Cara Lee,"New York, NY"\n',
                encoding="utf-8",
            )
            self.assertTrue(_verify_csv(work, bot)[0])


class TestMockMcpServer(unittest.TestCase):
    def test_jsonrpc_lifecycle_tools_and_errors(self) -> None:
        mcp_script = Path(__file__).resolve().parent / "mock_mcp.py"
        with tempfile.TemporaryDirectory() as td:
            ledger = Path(td) / "ledger.jsonl"
            requests = [
                {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
                {
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {"name": "lookup_order", "arguments": {"order_id": "ORD-42"}},
                },
                {
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {"name": "lookup_order", "arguments": {"order_id": "ORD-MISSING"}},
                },
                {
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "apply_credit",
                        "arguments": {"order_id": "ORD-42", "amount_cents": 2350, "reason": "damaged"},
                    },
                },
                {
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "tools/call",
                    "params": {"name": "no_such_tool", "arguments": {}},
                },
                {"jsonrpc": "2.0", "id": 7, "method": "no/such/method"},
            ]
            env = {**os.environ, "EVAL_MCP_LEDGER": str(ledger)}
            proc = subprocess.run(
                [sys.executable, "-B", str(mcp_script)],
                input="\n".join(json.dumps(r) for r in requests) + "\n",
                capture_output=True,
                text=True,
                env=env,
                timeout=10,
                check=True,
            )
            responses = {r["id"]: r for r in (json.loads(line) for line in proc.stdout.splitlines() if line.strip())}
            self.assertEqual(set(responses), {1, 2, 3, 4, 5, 6, 7})
            self.assertEqual(responses[1]["result"]["serverInfo"]["name"], "eval-store")
            tool_names = [t["name"] for t in responses[2]["result"]["tools"]]
            self.assertEqual(tool_names, ["lookup_order", "apply_credit"])
            ord42 = json.loads(responses[3]["result"]["content"][0]["text"])
            self.assertEqual(ord42["damaged_items_cents"], 2350)
            self.assertTrue(responses[4]["result"]["isError"])
            self.assertIn("2350 cents", responses[5]["result"]["content"][0]["text"])
            ledger_rows = [json.loads(l) for l in ledger.read_text(encoding="utf-8").splitlines() if l.strip()]
            self.assertEqual(ledger_rows, [{"order_id": "ORD-42", "amount_cents": 2350, "reason": "damaged"}])
            self.assertEqual(responses[6]["error"]["code"], -32601)
            self.assertEqual(responses[7]["error"]["code"], -32601)


if __name__ == "__main__":
    unittest.main()
