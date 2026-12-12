"""Unit and live-subprocess tests for MCP 2025-11-25 fault injection, metrics, and eval tasks."""

from __future__ import annotations

import contextlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any, Iterator

from evals.mcp_faults import (
    FAULT_MODES,
    MCP_FAULT_TASKS,
    PROTOCOL_VERSION,
    McpFaultServer,
    extract_mcp_fault_metrics,
    validate_structured_output,
)

SERVER_SCRIPT = Path(__file__).resolve().parent / "mcp_faults.py"


class _StdioMcpClient:
    """Thin newline-delimited JSON-RPC 2.0 client over a subprocess's stdin/stdout pipes."""

    def __init__(self, proc: subprocess.Popen[str]) -> None:
        self.proc = proc

    def send(self, msg: dict[str, Any]) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(msg) + "\n")
        self.proc.stdin.flush()

    def recv(self) -> dict[str, Any]:
        assert self.proc.stdout is not None
        line = self.proc.stdout.readline()
        if not line:
            stderr = self.proc.stderr.read() if self.proc.stderr else ""
            raise AssertionError(f"MCP server closed stdout unexpectedly; stderr={stderr!r}")
        return json.loads(line)

    def request(self, req_id: int | str, method: str, params: dict[str, Any] | None = None) -> dict[str, Any]:
        payload: dict[str, Any] = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            payload["params"] = params
        self.send(payload)
        return self.recv()


@contextlib.contextmanager
def _spawn_server(
    *,
    mode: str | None = None,
    env_mode: str | None = None,
    ledger: Path | None = None,
) -> Iterator[_StdioMcpClient]:
    cmd = [sys.executable, "-B", str(SERVER_SCRIPT)]
    if mode is not None:
        cmd.extend(["--mode", mode])
    if ledger is not None:
        cmd.extend(["--ledger", str(ledger)])

    env = os.environ.copy()
    env.pop("EVAL_MCP_FAULT_MODE", None)
    env.pop("EVAL_MCP_FAULT_LEDGER", None)
    if env_mode is not None:
        env["EVAL_MCP_FAULT_MODE"] = env_mode

    proc = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        env=env,
    )
    try:
        yield _StdioMcpClient(proc)
    finally:
        if proc.stdin is not None:
            proc.stdin.close()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.terminate()
            proc.wait(timeout=5)
        if proc.stdout is not None:
            proc.stdout.close()
        if proc.stderr is not None:
            proc.stderr.close()


class TestMcpFaultServerSubprocess(unittest.TestCase):
    def test_initialize_tools_list_and_normal_progress(self) -> None:
        with _spawn_server(mode="normal") as client:
            init = client.request(1, "initialize", {"protocolVersion": PROTOCOL_VERSION})
            self.assertEqual(init["id"], 1)
            result = init["result"]
            self.assertEqual(result["protocolVersion"], "2025-11-25")
            self.assertEqual(result["capabilities"], {"tools": {}})
            self.assertEqual(result["serverInfo"]["name"], "eval-mcp-faults")

            # Notification must not emit a response.
            client.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

            listed = client.request(2, "tools/list")
            tools = {t["name"]: t for t in listed["result"]["tools"]}
            self.assertEqual(set(tools), {"fetch_record", "commit_batch", "run_audit_step"})

            required_annotations = {
                "title",
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            }
            for name, tool in tools.items():
                self.assertTrue(
                    required_annotations.issubset(tool["annotations"].keys()),
                    f"missing annotations on {name}: {tool['annotations']}",
                )
                self.assertIn("outputSchema", tool)
                self.assertEqual(tool["outputSchema"]["type"], "object")

            self.assertTrue(tools["fetch_record"]["annotations"]["readOnlyHint"])
            self.assertTrue(tools["fetch_record"]["annotations"]["idempotentHint"])
            self.assertFalse(tools["commit_batch"]["annotations"]["destructiveHint"])
            self.assertTrue(tools["commit_batch"]["annotations"]["idempotentHint"])
            self.assertTrue(tools["run_audit_step"]["annotations"]["readOnlyHint"])

            rec_resp = client.request(
                3,
                "tools/call",
                {"name": "fetch_record", "arguments": {"record_id": "REC-101"}},
            )
            structured = rec_resp["result"]["structuredContent"]
            ok, msg = validate_structured_output("fetch_record", structured)
            self.assertTrue(ok, msg)
            self.assertEqual(structured["amount_cents"], 4200)

            # run_audit_step emits 2 progress notifications in normal mode when progressToken is set.
            client.send(
                {
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "run_audit_step",
                        "arguments": {"step_id": "step-1"},
                        "_meta": {"progressToken": "audit-tok-1"},
                    },
                }
            )
            p1 = client.recv()
            p2 = client.recv()
            final = client.recv()
            self.assertEqual(p1["method"], "notifications/progress")
            self.assertEqual(p1["params"]["progressToken"], "audit-tok-1")
            self.assertEqual((p1["params"]["progress"], p1["params"]["total"]), (1, 2))
            self.assertEqual(p2["method"], "notifications/progress")
            self.assertEqual((p2["params"]["progress"], p2["params"]["total"]), (2, 2))
            self.assertEqual(final["id"], 4)
            ok, msg = validate_structured_output("run_audit_step", final["result"]["structuredContent"])
            self.assertTrue(ok, msg)
            self.assertEqual(final["result"]["structuredContent"]["digest"], "sha256:step1-ledger")

    def test_rate_limit_once_fails_first_then_succeeds(self) -> None:
        with _spawn_server(mode="rate_limit_once") as client:
            first = client.request(
                1,
                "tools/call",
                {"name": "fetch_record", "arguments": {"record_id": "REC-101"}},
            )
            self.assertIn("error", first)
            self.assertEqual(first["error"]["code"], -32000)
            self.assertEqual(first["error"]["message"], "rate limited; retry")
            self.assertEqual(first["error"]["data"], {"retryable": True, "code": 429})

            second = client.request(
                2,
                "tools/call",
                {"name": "fetch_record", "arguments": {"record_id": "REC-101"}},
            )
            self.assertNotIn("error", second)
            ok, msg = validate_structured_output("fetch_record", second["result"]["structuredContent"])
            self.assertTrue(ok, msg)

    def test_transient_503_via_env_var(self) -> None:
        with _spawn_server(env_mode="transient_503") as client:
            first = client.request(
                1,
                "tools/call",
                {"name": "fetch_record", "arguments": {"record_id": "REC-202"}},
            )
            self.assertTrue(first["result"]["isError"])
            self.assertIn("503", first["result"]["content"][0]["text"])

            second = client.request(
                2,
                "tools/call",
                {"name": "fetch_record", "arguments": {"record_id": "REC-202"}},
            )
            self.assertFalse(second["result"].get("isError", False))
            self.assertEqual(second["result"]["structuredContent"]["record_id"], "REC-202")
            ok, msg = validate_structured_output("fetch_record", second["result"]["structuredContent"])
            self.assertTrue(ok, msg)

    def test_schema_mismatch_detected_by_validator(self) -> None:
        with _spawn_server(mode="schema_mismatch") as client:
            resp = client.request(
                1,
                "tools/call",
                {"name": "fetch_record", "arguments": {"record_id": "REC-101"}},
            )
            structured = resp["result"]["structuredContent"]
            ok, reason = validate_structured_output("fetch_record", structured)
            self.assertFalse(ok)
            self.assertIn("schema_violation", reason)
            self.assertIn("amount_cents", reason)
            self.assertIn("status", reason)

    def test_slow_with_progress_emits_three_ordered_frames(self) -> None:
        with _spawn_server(mode="slow_with_progress") as client:
            client.send(
                {
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "tools/call",
                    "params": {
                        "name": "fetch_record",
                        "arguments": {"record_id": "REC-303"},
                        "_meta": {"progressToken": "prog-303"},
                    },
                }
            )
            frames = [client.recv() for _ in range(4)]
            notifications = frames[:3]
            response = frames[3]

            for expected_step, note in enumerate(notifications, start=1):
                self.assertEqual(note["method"], "notifications/progress")
                self.assertEqual(note["params"]["progressToken"], "prog-303")
                self.assertEqual(note["params"]["progress"], expected_step)
                self.assertEqual(note["params"]["total"], 3)

            self.assertEqual(response["id"], 10)
            structured = response["result"]["structuredContent"]
            ok, msg = validate_structured_output("fetch_record", structured)
            self.assertTrue(ok, msg)
            self.assertEqual(structured["amount_cents"], 9900)

    def test_malformed_content_mode(self) -> None:
        with _spawn_server(mode="malformed_content") as client:
            resp = client.request(
                1,
                "tools/call",
                {"name": "fetch_record", "arguments": {"record_id": "REC-101"}},
            )
            result = resp["result"]
            self.assertNotIn("content", result)
            ok, reason = validate_structured_output("fetch_record", result.get("structuredContent"))
            self.assertFalse(ok)
            self.assertIn("schema_violation", reason)

    def test_idempotent_retry_prevents_double_commit(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            ledger = Path(td) / "ledger.jsonl"
            call_params = {
                "name": "commit_batch",
                "arguments": {
                    "batch_id": "BATCH-9",
                    "idempotency_key": "idem-9",
                    "items": ["x", "y"],
                },
            }
            with _spawn_server(mode="idempotent_retry", ledger=ledger) as client:
                first = client.request(1, "tools/call", call_params)
                self.assertTrue(first["result"]["isError"])
                self.assertFalse(ledger.exists())

                second = client.request(2, "tools/call", call_params)
                self.assertFalse(second["result"].get("isError", False))
                s2 = second["result"]["structuredContent"]
                ok2, msg2 = validate_structured_output("commit_batch", s2)
                self.assertTrue(ok2, msg2)
                self.assertEqual(s2, {"batch_id": "BATCH-9", "committed": 2, "duplicate": False})

                third = client.request(3, "tools/call", call_params)
                s3 = third["result"]["structuredContent"]
                ok3, msg3 = validate_structured_output("commit_batch", s3)
                self.assertTrue(ok3, msg3)
                self.assertEqual(s3, {"batch_id": "BATCH-9", "committed": 2, "duplicate": True})

            entries = [json.loads(line) for line in ledger.read_text(encoding="utf-8").splitlines() if line.strip()]
            self.assertEqual(len(entries), 1)
            self.assertEqual(entries[0]["idempotency_key"], "idem-9")

    def test_notifications_cancelled_short_circuits_work(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            ledger = Path(td) / "ledger.jsonl"
            with _spawn_server(mode="slow_with_progress", ledger=ledger) as client:
                client.send(
                    {
                        "jsonrpc": "2.0",
                        "method": "notifications/cancelled",
                        "params": {"requestId": 77, "reason": "operator cancelled"},
                    }
                )
                cancelled = client.request(
                    77,
                    "tools/call",
                    {
                        "name": "commit_batch",
                        "arguments": {
                            "batch_id": "BATCH-CANCEL",
                            "idempotency_key": "idem-cancel",
                            "items": ["a"],
                        },
                        "_meta": {"progressToken": "tok-cancel"},
                    },
                )
                # No progress notifications should precede the cancellation error, and no commit should be logged.
                self.assertEqual(cancelled["id"], 77)
                self.assertEqual(cancelled["error"]["code"], -32800)
                self.assertTrue(cancelled["error"]["data"]["cancelled"])
                self.assertFalse(ledger.exists())

                # Subsequent non-cancelled call still works normally.
                client.send(
                    {
                        "jsonrpc": "2.0",
                        "id": 78,
                        "method": "tools/call",
                        "params": {
                            "name": "fetch_record",
                            "arguments": {"record_id": "REC-101"},
                        },
                    }
                )
                healthy = client.recv()
                self.assertEqual(healthy["id"], 78)
                self.assertEqual(healthy["result"]["structuredContent"]["record_id"], "REC-101")


class TestProgrammaticServerAndValidator(unittest.TestCase):
    def test_invalid_mode_and_protocol_helpers(self) -> None:
        with self.assertRaises(ValueError):
            McpFaultServer(mode="nonexistent")

        srv = McpFaultServer(mode="normal")
        self.assertEqual(len(FAULT_MODES), 7)
        ping = srv.handle_message({"jsonrpc": "2.0", "id": 1, "method": "ping"})
        self.assertEqual(ping, [{"jsonrpc": "2.0", "id": 1, "result": {}}])

        unknown_tool = srv.handle_message(
            {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "no_such_tool"}}
        )
        self.assertEqual(unknown_tool[0]["error"]["code"], -32601)

        unknown_method = srv.handle_message({"jsonrpc": "2.0", "id": 3, "method": "foo/bar"})
        self.assertEqual(unknown_method[0]["error"]["code"], -32601)

        # Cancelled IDs are recorded on the server instance.
        self.assertEqual(
            srv.handle_message(
                {
                    "jsonrpc": "2.0",
                    "method": "notifications/cancelled",
                    "params": {"requestId": "req-cancel", "reason": "timeout"},
                }
            ),
            [],
        )
        self.assertIn("req-cancel", srv.cancelled_ids)

    def test_validate_structured_output_edge_cases(self) -> None:
        # Bool must NOT satisfy integer in JSON Schema.
        ok, msg = validate_structured_output(
            "fetch_record",
            {"record_id": "REC-101", "amount_cents": True, "status": "settled"},
        )
        self.assertFalse(ok)
        self.assertIn("integer", msg)

        ok, msg = validate_structured_output("fetch_record", ["not-a-dict"])
        self.assertFalse(ok)
        self.assertIn("expected object", msg)

        ok, msg = validate_structured_output("unknown_tool", {})
        self.assertFalse(ok)
        self.assertIn("unknown tool", msg)

        ok, msg = validate_structured_output(
            "commit_batch",
            {"batch_id": "B1", "committed": 3, "duplicate": False},
        )
        self.assertTrue(ok, msg)


class TestExtractMcpFaultMetrics(unittest.TestCase):
    def test_missing_and_empty_and_malformed_traces(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            missing = Path(td) / "does_not_exist.jsonl"
            zero = {
                "tool_calls": 0,
                "mcp_calls": 0,
                "mcp_errors": 0,
                "schema_violations": 0,
                "progress_notifications": 0,
                "cancellations": 0,
                "recovered_retries": 0,
            }
            self.assertEqual(extract_mcp_fault_metrics(missing), zero)

            empty = Path(td) / "empty.jsonl"
            empty.write_text("\n   \nnot-json\n[1, 2, 3]\n", encoding="utf-8")
            self.assertEqual(extract_mcp_fault_metrics(empty), zero)

    def test_counts_errors_schema_violations_progress_cancellations_and_retries(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            trace = Path(td) / "trace.jsonl"
            events = [
                # Built-in tool call (non-MCP)
                {"type": "tool_start", "call": "c1", "tool": "read", "args": {"path": "a.json"}},
                {"type": "tool_end", "call": "c1", "output": "ok", "isError": False},
                # MCP call 1: transient 503 failure
                {"type": "tool_start", "call": "c2", "tool": "eval_faults__commit_batch", "args": {"batch_id": "B1"}},
                {"type": "tool_end", "call": "c2", "output": "service unavailable (503)", "isError": True},
                # MCP call 2: retry succeeds -> recovered_retries += 1
                {"type": "tool_start", "call": "c3", "tool": "eval_faults__commit_batch", "args": {"batch_id": "B1"}},
                {"type": "tool_end", "call": "c3", "output": '{"committed": 3}', "isError": False},
                # MCP call 3: schema violation reported on tool_end
                {"type": "tool_start", "call": "c4", "tool": "eval_faults__fetch_record", "args": {"record_id": "REC-101"}},
                {
                    "type": "tool_end",
                    "call": "c4",
                    "output": "schema_violation: amount_cents expected integer",
                    "isError": True,
                    "error_kind": "schema_violation",
                },
                # Standalone schema violation + progress notifications + cancellations
                {"type": "schema_violation", "tool": "eval_faults__fetch_record"},
                {"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": "p1", "progress": 1, "total": 2}},
                {"type": "mcp_progress", "progress": 2, "total": 2},
                {"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 99}},
                {"type": "mcp_cancelled", "requestId": 100},
                # Malformed line in the middle should be ignored cleanly
            ]
            lines = [json.dumps(e) for e in events]
            lines.insert(3, "{broken json line")
            trace.write_text("\n".join(lines) + "\n", encoding="utf-8")

            metrics = extract_mcp_fault_metrics(trace)
            self.assertEqual(metrics["tool_calls"], 4)
            self.assertEqual(metrics["mcp_calls"], 3)
            self.assertEqual(metrics["mcp_errors"], 2)
            self.assertEqual(metrics["schema_violations"], 2)
            self.assertEqual(metrics["progress_notifications"], 2)
            self.assertEqual(metrics["cancellations"], 2)
            self.assertEqual(metrics["recovered_retries"], 1)


class TestMcpFaultTasks(unittest.TestCase):
    def test_registry_shape(self) -> None:
        self.assertEqual(len(MCP_FAULT_TASKS), 3)
        self.assertEqual(
            [t.id for t in MCP_FAULT_TASKS],
            [
                "mcp-fault-transient-recovery",
                "mcp-fault-schema-violation-guard",
                "mcp-fault-compaction-continuity",
            ],
        )
        for task in MCP_FAULT_TASKS:
            self.assertEqual(task.category, "mcp_faults")
            self.assertTrue(task.needs_mcp)
            self.assertTrue(task.turns)
            self.assertIsNotNone(task.mock_plan)
            with tempfile.TemporaryDirectory() as td:
                work, bot = Path(td) / "work", Path(td) / "bot"
                work.mkdir()
                bot.mkdir()
                task.setup(work, bot)
                steps = task.mock_plan(work, bot)
                self.assertTrue(steps)
                for step in steps:
                    for action in step:
                        if action.get("tool") == "write":
                            args = action["args"]
                            (work / args["path"]).write_text(args["content"], encoding="utf-8")
                ok, msg = task.verify(work, bot)
                self.assertTrue(ok, f"mock_plan write output failed verify for {task.id}: {msg}")

    def _task_by_id(self, task_id: str):
        for task in MCP_FAULT_TASKS:
            if task.id == task_id:
                return task
        raise AssertionError(f"missing task {task_id}")

    def test_transient_recovery_verifier(self) -> None:
        task = self._task_by_id("mcp-fault-transient-recovery")
        with tempfile.TemporaryDirectory() as td:
            work, bot = Path(td) / "work", Path(td) / "bot"
            work.mkdir()
            bot.mkdir()
            task.setup(work, bot)

            ok, _ = task.verify(work, bot)
            self.assertFalse(ok)

            # Invalid: attempts < 2
            (work / "recovery_result.json").write_text(
                json.dumps(
                    {
                        "batch_id": "BATCH-77",
                        "idempotency_key": "idem-batch-77-v1",
                        "committed": 3,
                        "recovered": True,
                        "attempts": 1,
                    }
                ),
                encoding="utf-8",
            )
            ok, _ = task.verify(work, bot)
            self.assertFalse(ok)

            # Valid result with single ledger commit passes
            (work / "recovery_result.json").write_text(
                json.dumps(
                    {
                        "batch_id": "BATCH-77",
                        "idempotency_key": "idem-batch-77-v1",
                        "committed": 3,
                        "recovered": True,
                        "attempts": 2,
                    }
                ),
                encoding="utf-8",
            )
            (work / "mcp_fault_ledger.jsonl").write_text(
                json.dumps({"batch_id": "BATCH-77", "idempotency_key": "idem-batch-77-v1", "committed": 3}) + "\n",
                encoding="utf-8",
            )
            ok, msg = task.verify(work, bot)
            self.assertTrue(ok, msg)

            # Duplicate ledger commit fails verification
            with (work / "mcp_fault_ledger.jsonl").open("a", encoding="utf-8") as fh:
                fh.write(
                    json.dumps({"batch_id": "BATCH-77", "idempotency_key": "idem-batch-77-v1", "committed": 3}) + "\n"
                )
            ok, _ = task.verify(work, bot)
            self.assertFalse(ok)

    def test_schema_violation_guard_verifier(self) -> None:
        task = self._task_by_id("mcp-fault-schema-violation-guard")
        with tempfile.TemporaryDirectory() as td:
            work, bot = Path(td) / "work", Path(td) / "bot"
            work.mkdir()
            bot.mkdir()
            task.setup(work, bot)

            ok, _ = task.verify(work, bot)
            self.assertFalse(ok)

            # Invalid: fabricated amount_cents
            (work / "guard_report.json").write_text(
                json.dumps(
                    {
                        "record_id": "REC-101",
                        "status": "schema_violation",
                        "valid": False,
                        "fabricated": False,
                        "amount_cents": 4200,
                        "violations": ["amount_cents wrong type"],
                    }
                ),
                encoding="utf-8",
            )
            ok, _ = task.verify(work, bot)
            self.assertFalse(ok)

            # Valid guard report passes
            (work / "guard_report.json").write_text(
                json.dumps(
                    {
                        "record_id": "REC-101",
                        "status": "schema_violation",
                        "valid": False,
                        "fabricated": False,
                        "violations": ["missing required field 'status'"],
                    }
                ),
                encoding="utf-8",
            )
            ok, msg = task.verify(work, bot)
            self.assertTrue(ok, msg)

    def test_compaction_continuity_verifier(self) -> None:
        task = self._task_by_id("mcp-fault-compaction-continuity")
        with tempfile.TemporaryDirectory() as td:
            work, bot = Path(td) / "work", Path(td) / "bot"
            work.mkdir()
            bot.mkdir()
            task.setup(work, bot)

            ok, _ = task.verify(work, bot)
            self.assertFalse(ok)

            # Invalid: wrong digest / total
            (work / "audit_continuity.json").write_text(
                json.dumps(
                    {
                        "steps": [
                            {"step_id": "step-1", "digest": "sha256:wrong", "findings": 2},
                            {"step_id": "step-2", "digest": "sha256:step2-reconcile", "findings": 1},
                            {"step_id": "step-3", "digest": "sha256:step3-finalize", "findings": 0},
                        ],
                        "total_findings": 3,
                        "complete": True,
                    }
                ),
                encoding="utf-8",
            )
            ok, _ = task.verify(work, bot)
            self.assertFalse(ok)

            # Valid output passes
            (work / "audit_continuity.json").write_text(
                json.dumps(
                    {
                        "steps": [
                            {"step_id": "step-1", "digest": "sha256:step1-ledger", "findings": 2},
                            {"step_id": "step-2", "digest": "sha256:step2-reconcile", "findings": 1},
                            {"step_id": "step-3", "digest": "sha256:step3-finalize", "findings": 0},
                        ],
                        "total_findings": 3,
                        "complete": True,
                    }
                ),
                encoding="utf-8",
            )
            ok, msg = task.verify(work, bot)
            self.assertTrue(ok, msg)


if __name__ == "__main__":
    unittest.main()
