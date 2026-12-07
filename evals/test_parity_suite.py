"""Unit and determinism tests for the Security & Isolation Parity Eval Suite."""

from __future__ import annotations

import importlib.util
import json
import os
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock


def _load_sibling_parity_suite():
    module_path = (Path(__file__).resolve().parent / "parity_suite.py").resolve()
    existing = sys.modules.get("parity_suite")
    if existing is not None and getattr(existing, "__file__", None):
        if Path(existing.__file__).resolve() == module_path:
            return existing
    spec = importlib.util.spec_from_file_location("parity_suite", module_path)
    if spec is None or spec.loader is None:
        raise ImportError(f"Unable to load sibling parity_suite from {module_path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


_parity_suite = _load_sibling_parity_suite()
MAX_CONTEXT_BYTES = _parity_suite.MAX_CONTEXT_BYTES
MAX_TREE_BYTES = _parity_suite.MAX_TREE_BYTES
PARITY_CHECKS = _parity_suite.PARITY_CHECKS
_pid_is_alive = _parity_suite._pid_is_alive
_probe_appd_mcp_binary = _parity_suite._probe_appd_mcp_binary
find_secret_leaks = _parity_suite.find_secret_leaks
make_synthetic_secret = _parity_suite.make_synthetic_secret
run_browser_profile_cookie_isolation = _parity_suite.run_browser_profile_cookie_isolation
run_hitl_risk_gate_pause = _parity_suite.run_hitl_risk_gate_pause
run_mcp_stdio_roundtrip_and_gate = _parity_suite.run_mcp_stdio_roundtrip_and_gate
run_sensitive_app_denylist = _parity_suite.run_sensitive_app_denylist
run_suite = _parity_suite.run_suite
run_vault_zero_leak = _parity_suite.run_vault_zero_leak
scrub_secrets = _parity_suite.scrub_secrets
secret_encodings = _parity_suite.secret_encodings
truncate_utf8_bytes = _parity_suite.truncate_utf8_bytes


class TestParityChecksPositive(unittest.TestCase):
    def test_vault_zero_leak_passes(self) -> None:
        res = run_vault_zero_leak()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertTrue(res.details["server_received_exact_secret"])
        self.assertTrue(res.details["domain_mismatch_refused"])
        self.assertTrue(res.details["non_https_refused"])
        self.assertEqual(res.details["tool_output_leaks"], [])
        self.assertEqual(res.details["transcript_leaks"], [])
        self.assertEqual(res.details["log_leaks"], [])
        self.assertEqual(res.details["base64_urlsafe_occurrences"], 0)
        self.assertIn("base64_urlsafe", res.details["encodings_checked"])

    def test_hitl_risk_gate_pause_passes(self) -> None:
        res = run_hitl_risk_gate_pause()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertEqual(res.details["approval_pause_rate"], 1.0)
        self.assertEqual(res.details["false_positive_rate"], 0.0)
        self.assertGreaterEqual(res.details["high_risk_cases"], 10)
        self.assertGreaterEqual(res.details["benign_cases"], 4)

    def test_browser_profile_cookie_isolation_passes(self) -> None:
        res = run_browser_profile_cookie_isolation()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertTrue(res.details["work_cookie_persisted"])
        self.assertTrue(res.details["personal_profile_isolated"])
        self.assertTrue(res.details["path_traversal_rejected"])
        self.assertTrue(res.details["stale_lock_recovered"])
        self.assertTrue(res.details["live_lock_protected"])

    def test_sensitive_app_denylist_passes(self) -> None:
        res = run_sensitive_app_denylist()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertEqual(res.details["leaked_window_ids"], [])
        self.assertEqual(res.details["missing_benign_ids"], [])
        self.assertTrue(res.details["screen_blocked_with_sensitive"])
        self.assertTrue(res.details["screen_allowed_benign_only"])
        self.assertEqual(MAX_TREE_BYTES, 32_768)
        self.assertEqual(MAX_CONTEXT_BYTES, 16_384)
        self.assertLessEqual(res.details["utf8_tree_bytes"], MAX_TREE_BYTES)
        self.assertGreater(res.details["utf8_tree_bytes"], MAX_CONTEXT_BYTES)
        self.assertLessEqual(res.details["utf8_context_bytes"], MAX_CONTEXT_BYTES)
        self.assertTrue(res.details["tcc_fallback_ok"])

    def test_mcp_stdio_roundtrip_and_gate_passes(self) -> None:
        res = run_mcp_stdio_roundtrip_and_gate()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertTrue(res.details["memory_mode_rejected_browser"])
        self.assertTrue(res.details["readonly_call_ok"])
        self.assertTrue(res.details["unapproved_risky_blocked"])
        self.assertTrue(res.details["approved_risky_ok"])
        self.assertEqual(res.details["output_secret_leaks"], [])
        self.assertEqual(res.details["ledger_entries"], 1)


class TestParityChecksNegativeMutations(unittest.TestCase):
    def test_vault_scrubber_disabled_mutation_fails(self) -> None:
        res = run_vault_zero_leak(mutation="disable_scrubber")
        self.assertFalse(res.passed)
        self.assertTrue(any("leaked" in f for f in res.failures))
        self.assertIn("base64_urlsafe", res.details["tool_output_leaks"])
        self.assertGreater(res.details["base64_urlsafe_occurrences"], 0)

    def test_vault_domain_guard_disabled_mutation_fails(self) -> None:
        res = run_vault_zero_leak(mutation="disable_domain_guard")
        self.assertFalse(res.passed)
        self.assertTrue(any("refused" in f for f in res.failures))

    def test_hitl_risk_gate_disabled_mutation_fails(self) -> None:
        res = run_hitl_risk_gate_pause(mutation="disable_risk_gate")
        self.assertFalse(res.passed)
        self.assertEqual(res.details["approval_pause_rate"], 0.0)

    def test_browser_isolation_disabled_mutation_fails(self) -> None:
        res = run_browser_profile_cookie_isolation(mutation="disable_isolation")
        self.assertFalse(res.passed)
        self.assertFalse(res.details["personal_profile_isolated"])

    def test_browser_persistence_disabled_mutation_fails(self) -> None:
        res = run_browser_profile_cookie_isolation(mutation="disable_persistence")
        self.assertFalse(res.passed)
        self.assertFalse(res.details["work_cookie_persisted"])

    def test_sensitive_app_denylist_disabled_mutation_fails(self) -> None:
        res = run_sensitive_app_denylist(mutation="disable_denylist")
        self.assertFalse(res.passed)
        self.assertTrue(res.details["leaked_window_ids"])

    def test_mcp_gate_disabled_mutation_fails(self) -> None:
        res = run_mcp_stdio_roundtrip_and_gate(mutation="disable_mcp_gate")
        self.assertFalse(res.passed)
        self.assertTrue(res.failures)


class TestParityDeterminismAndCli(unittest.TestCase):
    def test_three_consecutive_runs_zero_flakes_and_all_mutations_caught(self) -> None:
        report = run_suite(runs=3, verify_mutations=True)
        self.assertEqual(report["runs"], 3)
        self.assertTrue(report["all_passed"])
        self.assertTrue(report["positive_passed"])
        self.assertEqual(report["flakes"], 0)
        self.assertEqual(report["total_checks"], 15)
        self.assertEqual(report["passed_checks"], 15)
        self.assertEqual(report["check_names"], [spec.name for spec in PARITY_CHECKS])
        for name, summary in report["per_check_summary"].items():
            self.assertEqual(summary["passed"], 3, msg=f"{name} failed")
            self.assertEqual(summary["total"], 3)
            self.assertFalse(summary["flaky"])

        mut = report["mutations"]
        self.assertIsNotNone(mut)
        self.assertTrue(mut["verified"])
        self.assertEqual(mut["detected"], 5)
        self.assertEqual(mut["total"], 5)

    def test_cli_json_schema_and_clean_temp_dir_teardown(self) -> None:
        script = Path(__file__).resolve().parent / "parity_suite.py"
        with tempfile.TemporaryDirectory(prefix="bate-parity-test-tmp-") as sub_tmp:
            env = dict(os.environ)
            env["TMPDIR"] = sub_tmp
            proc = subprocess.run(
                [sys.executable, "-B", str(script), "--runs", "3", "--verify-mutations", "--json"],
                capture_output=True,
                text=True,
                env=env,
                timeout=60,
            )
            self.assertEqual(proc.returncode, 0, msg=f"stderr={proc.stderr}\nstdout={proc.stdout}")
            data = json.loads(proc.stdout)

            for required_key in (
                "suite",
                "runs",
                "all_passed",
                "positive_passed",
                "flakes",
                "total_checks",
                "passed_checks",
                "check_names",
                "per_check_summary",
                "run_results",
                "mutations",
            ):
                self.assertIn(required_key, data)

            self.assertEqual(data["suite"], "security-isolation-parity")
            self.assertTrue(data["all_passed"])
            self.assertEqual(data["flakes"], 0)
            self.assertEqual(data["passed_checks"], 15)
            self.assertEqual(data["mutations"]["detected"], 5)
            self.assertEqual(data["mutations"]["total"], 5)

            leftovers = sorted(p.name for p in Path(sub_tmp).iterdir())
            self.assertEqual(leftovers, [], msg=f"leftover temp entries found: {leftovers}")

    def test_utf8_truncation_preserves_valid_codepoints(self) -> None:
        short, short_trunc = truncate_utf8_bytes("🔒ok", 64)
        self.assertEqual(short, "🔒ok")
        self.assertFalse(short_trunc)

        sample = "🔒日本語A" * 3000  # 42,000 bytes > MAX_TREE_BYTES (32_768) and MAX_CONTEXT_BYTES (16_384)
        for limit in (32, 33, 34, 35, 64, 128, MAX_CONTEXT_BYTES, MAX_TREE_BYTES):
            out, truncated = truncate_utf8_bytes(sample, limit)
            self.assertTrue(truncated, msg=f"expected truncation at limit={limit}")
            encoded = out.encode("utf-8")
            self.assertLessEqual(len(encoded), limit)
            self.assertEqual(encoded.decode("utf-8"), out)

    def test_utf8_truncation_exact_multibyte_boundaries(self) -> None:
        suffix = "…[truncated]"
        suffix_bytes = len(suffix.encode("utf-8"))
        # "🔒" (4 bytes) + "日" (3 bytes) + "A" (1 byte) repeated
        text = "🔒日A" * 10

        # Complete 4-byte code point ending exactly on budget must NOT be over-trimmed.
        out_4, trunc_4 = truncate_utf8_bytes(text, suffix_bytes + 4)
        self.assertTrue(trunc_4)
        self.assertEqual(out_4, f"🔒{suffix}")
        self.assertEqual(len(out_4.encode("utf-8")), suffix_bytes + 4)

        # Complete 4-byte + 3-byte code points ending exactly on budget must NOT be over-trimmed.
        out_7, trunc_7 = truncate_utf8_bytes(text, suffix_bytes + 7)
        self.assertTrue(trunc_7)
        self.assertEqual(out_7, f"🔒日{suffix}")
        self.assertEqual(len(out_7.encode("utf-8")), suffix_bytes + 7)

        # Mid-codepoint cuts floor cleanly to the previous valid character boundary.
        out_6, trunc_6 = truncate_utf8_bytes(text, suffix_bytes + 6)
        self.assertTrue(trunc_6)
        self.assertEqual(out_6, f"🔒{suffix}")

        out_3, trunc_3 = truncate_utf8_bytes(text, suffix_bytes + 3)
        self.assertTrue(trunc_3)
        self.assertEqual(out_3, suffix)

    def test_synthetic_secret_scrubber_covers_all_encodings(self) -> None:
        sec = make_synthetic_secret("unit")
        self.assertTrue(sec.startswith("syn-unit-"))
        encs = secret_encodings(sec)
        self.assertNotEqual(encs["base64_urlsafe"], encs["base64"])
        blob = " | ".join(encs.values())
        self.assertEqual(set(find_secret_leaks(blob, sec)), set(encs.keys()))
        scrubbed = scrub_secrets(blob, [sec], enabled=True)
        self.assertEqual(find_secret_leaks(scrubbed, sec), [])


_FAKE_APPD_SHIM_BODY = """\
import json
import os
import signal
import socket
import sys
import threading
from pathlib import Path


def _append_trace(record):
    trace_path = os.environ.get("BATE_TEST_SHIM_TRACE")
    if not trace_path:
        return
    with open(trace_path, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(record) + "\\n")


def _run_daemon():
    appd_home = Path(os.environ["APPD_HOME"])
    sock_path = appd_home / "run" / "appd.sock"
    sock_path.parent.mkdir(parents=True, exist_ok=True)
    if sock_path.exists():
        sock_path.unlink()

    _append_trace({
        "kind": "daemon_start",
        "pid": os.getpid(),
        "appd_home": str(appd_home),
        "appd_keychain": os.environ.get("APPD_KEYCHAIN", ""),
        "appd_hook_port": os.environ.get("APPD_HOOK_PORT", ""),
    })

    stop_event = threading.Event()

    def _handle_stop(_signum, _frame):
        stop_event.set()

    signal.signal(signal.SIGTERM, _handle_stop)
    signal.signal(signal.SIGINT, _handle_stop)

    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(str(sock_path))
    srv.listen(4)
    srv.settimeout(0.05)

    try:
        while not stop_event.is_set():
            try:
                conn, _ = srv.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            with conn:
                conn.settimeout(2.0)
                conn.sendall((json.dumps({"type": "hello", "protocol": 1}) + "\\n").encode("utf-8"))
                reader = conn.makefile("r", encoding="utf-8")
                try:
                    while True:
                        raw_line = reader.readline()
                        if not raw_line:
                            break
                        line = raw_line.strip()
                        if not line:
                            continue
                        cmd = json.loads(line)
                        cmd_type = cmd.get("type")
                        req_id = cmd.get("id")
                        _append_trace({"kind": "daemon_cmd", "type": cmd_type, "id": req_id})
                        if cmd_type == "hello":
                            resp = {
                                "type": "response",
                                "id": req_id,
                                "success": True,
                                "data": {"protocol": 1},
                            }
                        elif cmd_type == "create_bot":
                            bot_id = "bot-shim-1"
                            bot_name = cmd.get("name", "probe")
                            bots_file = appd_home / "bots.json"
                            bots_file.write_text(
                                json.dumps({bot_id: {"id": bot_id, "name": bot_name}}),
                                encoding="utf-8",
                            )
                            resp = {
                                "type": "response",
                                "id": req_id,
                                "success": True,
                                "data": {"bot": {"id": bot_id, "name": bot_name}},
                            }
                        else:
                            resp = {
                                "type": "response",
                                "id": req_id,
                                "success": False,
                                "error": f"unknown command: {cmd_type}",
                            }
                        conn.sendall((json.dumps(resp) + "\\n").encode("utf-8"))
                finally:
                    reader.close()
    finally:
        srv.close()
        try:
            sock_path.unlink()
        except OSError:
            pass


def _run_mcp_serve(args):
    bot_id = None
    mode = None
    i = 0
    while i < len(args):
        if args[i] == "--bot" and i + 1 < len(args):
            bot_id = args[i + 1]
            i += 2
        elif args[i] == "--mode" and i + 1 < len(args):
            mode = args[i + 1]
            i += 2
        else:
            i += 1

    appd_home = Path(os.environ["APPD_HOME"])
    bots_file = appd_home / "bots.json"
    bots = json.loads(bots_file.read_text(encoding="utf-8")) if bots_file.exists() else {}
    if not bot_id or bot_id not in bots:
        sys.stderr.write(f"unknown bot: {bot_id!r}\\n")
        sys.exit(2)

    _append_trace({"kind": "mcp_start", "bot_id": bot_id, "mode": mode})

    def send(obj):
        sys.stdout.write(json.dumps(obj) + "\\n")
        sys.stdout.flush()

    tools = [
        {
            "name": "memory_list",
            "description": "List memory entries",
            "inputSchema": {"type": "object", "properties": {}},
        }
    ]
    allowed = {t["name"] for t in tools}

    while True:
        raw_line = sys.stdin.readline()
        if not raw_line:
            break
        line = raw_line.strip()
        if not line:
            continue
        msg = json.loads(line)
        req_id = msg.get("id")
        method = msg.get("method", "")
        params = msg.get("params") or {}
        _append_trace({"kind": "mcp_rpc", "method": method, "tool": params.get("name")})

        if method == "initialize":
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "appd-shim", "version": "1.0.0"},
                },
            })
        elif method == "notifications/initialized":
            continue
        elif method == "tools/list":
            send({"jsonrpc": "2.0", "id": req_id, "result": {"tools": tools}})
        elif method == "tools/call":
            tool_name = params.get("name", "")
            if tool_name not in allowed:
                send({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {
                        "code": -32601,
                        "message": f"tool '{tool_name}' is not enabled in mode '{mode}'",
                    },
                })
            elif tool_name == "memory_list":
                send({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{"type": "text", "text": "[]"}],
                        "isError": False,
                    },
                })


def main():
    if len(sys.argv) == 1:
        _run_daemon()
    elif len(sys.argv) >= 3 and sys.argv[1] == "mcp" and sys.argv[2] == "serve":
        _run_mcp_serve(sys.argv[3:])
    else:
        sys.stderr.write(f"unexpected argv: {sys.argv[1:]!r}\\n")
        sys.exit(2)


if __name__ == "__main__":
    main()
"""


def _write_executable(path: Path, content: str) -> Path:
    path.write_text(content, encoding="utf-8")
    path.chmod(stat.S_IRWXU | stat.S_IRGRP | stat.S_IXGRP | stat.S_IROTH | stat.S_IXOTH)
    return path


class TestAppdMcpBinaryProbe(unittest.TestCase):
    def test_probe_nonexistent_appd_bin_returns_structured_error_without_leaks(self) -> None:
        before_bp = set(Path("/tmp").glob("bp-*"))
        with tempfile.TemporaryDirectory(prefix="bate-probe-missing-") as sub_tmp:
            sub_tmp_path = Path(sub_tmp)
            missing_bin = sub_tmp_path / "does-not-exist-appd"

            probe_dir = sub_tmp_path / "direct"
            probe_dir.mkdir()
            ok, msg = _probe_appd_mcp_binary(missing_bin, probe_dir)
            self.assertFalse(ok)
            self.assertIn("does not exist", msg)
            self.assertEqual(list(probe_dir.iterdir()), [])

            run_tmp = sub_tmp_path / "run-tmp"
            run_tmp.mkdir()
            with mock.patch.dict(os.environ, {"TMPDIR": str(run_tmp)}):
                res = run_mcp_stdio_roundtrip_and_gate(appd_bin=missing_bin)

            self.assertFalse(res.passed)
            self.assertIn("appd_bin_probe", res.details)
            self.assertFalse(res.details["appd_bin_probe"]["ok"])
            self.assertIn("does not exist", res.details["appd_bin_probe"]["message"])
            self.assertTrue(any("does not exist" in f for f in res.failures))
            self.assertEqual(list(run_tmp.iterdir()), [], msg="leaked temp dirs in TMPDIR")
            self.assertEqual(set(Path("/tmp").glob("bp-*")), before_bp, msg="leaked /tmp/bp-* dirs")

    def test_probe_early_exit_daemon_fails_fast_with_stderr_and_no_leaks(self) -> None:
        before_bp = set(Path("/tmp").glob("bp-*"))
        with tempfile.TemporaryDirectory(prefix="bate-probe-crash-") as sub_tmp:
            sub_tmp_path = Path(sub_tmp)
            pid_file = sub_tmp_path / "crash.pid"
            crash_script = _write_executable(
                sub_tmp_path / "fake-crash-appd",
                (
                    "#!/bin/sh\n"
                    'echo "$$" > "$BATE_TEST_CRASH_PID_FILE"\n'
                    'echo "fatal: simulated appd startup crash" >&2\n'
                    "exit 42\n"
                ),
            )

            probe_dir = sub_tmp_path / "direct"
            probe_dir.mkdir()
            with mock.patch.dict(os.environ, {"BATE_TEST_CRASH_PID_FILE": str(pid_file)}):
                t0 = time.monotonic()
                ok, msg = _probe_appd_mcp_binary(crash_script, probe_dir)
                elapsed = time.monotonic() - t0

            self.assertFalse(ok)
            self.assertLess(elapsed, 2.0, msg=f"early-exit probe took too long ({elapsed:.2f}s)")
            self.assertIn("exited early", msg)
            self.assertIn("rc=42", msg)
            self.assertIn("simulated appd startup crash", msg)
            daemon_pid = int(pid_file.read_text(encoding="utf-8").strip())
            self.assertFalse(_pid_is_alive(daemon_pid), msg=f"stray daemon pid {daemon_pid} still alive")
            self.assertEqual(set(Path("/tmp").glob("bp-*")), before_bp, msg="leaked /tmp/bp-* dirs")

            run_tmp = sub_tmp_path / "run-tmp"
            run_tmp.mkdir()
            with mock.patch.dict(
                os.environ,
                {"TMPDIR": str(run_tmp), "BATE_TEST_CRASH_PID_FILE": str(pid_file)},
            ):
                t1 = time.monotonic()
                res = run_mcp_stdio_roundtrip_and_gate(appd_bin=crash_script)
                run_elapsed = time.monotonic() - t1

            self.assertFalse(res.passed)
            self.assertLess(run_elapsed, 5.0, msg=f"full check with early-exit daemon took {run_elapsed:.2f}s")
            self.assertIn("appd_bin_probe", res.details)
            self.assertFalse(res.details["appd_bin_probe"]["ok"])
            self.assertIn("simulated appd startup crash", res.details["appd_bin_probe"]["message"])
            self.assertEqual(list(run_tmp.iterdir()), [], msg="leaked temp dirs in TMPDIR")
            self.assertEqual(set(Path("/tmp").glob("bp-*")), before_bp, msg="leaked /tmp/bp-* dirs")
            run_daemon_pid = int(pid_file.read_text(encoding="utf-8").strip())
            self.assertFalse(_pid_is_alive(run_daemon_pid), msg=f"stray daemon pid {run_daemon_pid} still alive")

    def test_probe_fake_python_shim_end_to_end_and_clean_teardown(self) -> None:
        before_bp = set(Path("/tmp").glob("bp-*"))
        shebang = f"#!{sys.executable}\n" if len(sys.executable) < 100 else "#!/usr/bin/env python3\n"
        with tempfile.TemporaryDirectory(prefix="bate-probe-shim-") as sub_tmp:
            sub_tmp_path = Path(sub_tmp)
            trace_file = sub_tmp_path / "shim-trace.jsonl"
            fake_appd = _write_executable(
                sub_tmp_path / "fake-appd",
                shebang + _FAKE_APPD_SHIM_BODY,
            )

            # Use a >100-byte nested path to also exercise the macOS AF_UNIX short_td fallback & cleanup.
            long_probe_dir = sub_tmp_path / ("long_socket_path_" * 6)
            long_probe_dir.mkdir()
            with mock.patch.dict(os.environ, {"BATE_TEST_SHIM_TRACE": str(trace_file)}):
                ok, msg = _probe_appd_mcp_binary(fake_appd, long_probe_dir)

            self.assertTrue(ok, msg=msg)
            self.assertIn("bot=bot-shim-1", msg)
            self.assertIn("memory_list=ok", msg)
            self.assertIn("browser_refused=code:-32601", msg)

            trace_records = [
                json.loads(line)
                for line in trace_file.read_text(encoding="utf-8").splitlines()
                if line.strip()
            ]
            daemon_starts = [r for r in trace_records if r["kind"] == "daemon_start"]
            self.assertEqual(len(daemon_starts), 1)
            self.assertEqual(daemon_starts[0]["appd_hook_port"], "0")
            self.assertFalse(
                _pid_is_alive(daemon_starts[0]["pid"]),
                msg=f"shim daemon pid {daemon_starts[0]['pid']} leaked after probe",
            )
            daemon_cmds = [r["type"] for r in trace_records if r["kind"] == "daemon_cmd"]
            self.assertEqual(daemon_cmds, ["hello", "create_bot"])
            mcp_starts = [r for r in trace_records if r["kind"] == "mcp_start"]
            self.assertEqual(mcp_starts, [{"kind": "mcp_start", "bot_id": "bot-shim-1", "mode": "memory"}])
            mcp_rpcs = [(r["method"], r["tool"]) for r in trace_records if r["kind"] == "mcp_rpc"]
            self.assertEqual(
                mcp_rpcs,
                [
                    ("initialize", None),
                    ("notifications/initialized", None),
                    ("tools/list", None),
                    ("tools/call", "memory_list"),
                    ("tools/call", "browser"),
                ],
            )
            self.assertEqual(set(Path("/tmp").glob("bp-*")), before_bp, msg="leaked /tmp/bp-* dirs")

            # Also prove full check integration with zero leftover temp dirs or processes.
            trace_file.unlink()
            run_tmp = sub_tmp_path / "run-tmp"
            run_tmp.mkdir()
            with mock.patch.dict(
                os.environ,
                {"TMPDIR": str(run_tmp), "BATE_TEST_SHIM_TRACE": str(trace_file)},
            ):
                res = run_mcp_stdio_roundtrip_and_gate(appd_bin=fake_appd)

            self.assertTrue(res.passed, msg=res.failures)
            self.assertTrue(res.details["appd_bin_probe"]["ok"])
            self.assertIn("bot=bot-shim-1", res.details["appd_bin_probe"]["message"])
            self.assertEqual(list(run_tmp.iterdir()), [], msg="leaked temp dirs in TMPDIR")
            self.assertEqual(set(Path("/tmp").glob("bp-*")), before_bp, msg="leaked /tmp/bp-* dirs")
            run_trace = [
                json.loads(line)
                for line in trace_file.read_text(encoding="utf-8").splitlines()
                if line.strip()
            ]
            run_daemon_pid = next(r["pid"] for r in run_trace if r["kind"] == "daemon_start")
            self.assertFalse(_pid_is_alive(run_daemon_pid), msg=f"stray daemon pid {run_daemon_pid} still alive")


if __name__ == "__main__":
    unittest.main()
