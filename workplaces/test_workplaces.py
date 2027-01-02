"""Unit and integration tests for workplaces/pack.py, counter/server.py, ghidra/server.py,
and BateServer.java.

Run with:
    python3 -W error::ResourceWarning -m unittest workplaces/test_workplaces.py
"""
import hashlib
import importlib.util
import io
import json
import os
import queue
import socket
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest
from unittest import mock

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WORKPLACES = os.path.join(REPO, "workplaces")


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def wait_for_socket(path, timeout=5.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if os.path.exists(path):
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                s.connect(path)
                return
            except OSError:
                pass
            finally:
                s.close()
        time.sleep(0.02)
    raise AssertionError(f"socket {path} did not become ready within {timeout}s")


def raw_unix_http(sock_path, request_bytes, timeout=5.0):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(timeout)
        s.connect(sock_path)
        s.sendall(request_bytes)
        chunks = []
        while True:
            try:
                data = s.recv(65536)
            except socket.timeout:
                break
            if not data:
                break
            chunks.append(data)
            joined = b"".join(chunks)
            if b"\r\n\r\n" in joined:
                head, body = joined.split(b"\r\n\r\n", 1)
                headers = {}
                for line in head.decode("latin1").split("\r\n")[1:]:
                    if ":" in line:
                        k, v = line.split(":", 1)
                        headers[k.strip().lower()] = v.strip()
                if "content-length" in headers:
                    expected = int(headers["content-length"])
                    if len(body) >= expected:
                        break
        raw = b"".join(chunks)
    head, _, body = raw.partition(b"\r\n\r\n")
    status_line = head.decode("latin1").split("\r\n", 1)[0]
    status_code = int(status_line.split(" ", 2)[1])
    return status_code, head.decode("latin1"), body


def post_json(sock_path, payload):
    raw = json.dumps(payload).encode()
    req = (
        f"POST / HTTP/1.1\r\nHost: unix\r\nContent-Type: application/json\r\n"
        f"Content-Length: {len(raw)}\r\nConnection: close\r\n\r\n"
    ).encode() + raw
    status, _, body = raw_unix_http(sock_path, req)
    return status, json.loads(body) if body else None


class TestPackPy(unittest.TestCase):
    def setUp(self):
        self.pack_mod = load_module("workplaces_pack", os.path.join(WORKPLACES, "pack.py"))

    def test_deterministic_and_no_resource_warning(self):
        with tempfile.TemporaryDirectory() as tmp:
            os.makedirs(os.path.join(tmp, "sub", "__pycache__"))
            with open(os.path.join(tmp, ".DS_Store"), "wb") as f:
                f.write(b"junk")
            with open(os.path.join(tmp, "sub", "__pycache__", "x.pyc"), "wb") as f:
                f.write(b"pyc")
            with open(os.path.join(tmp, "a.txt"), "wb") as f:
                f.write(b"hello")
            script = os.path.join(tmp, "sub", "run.sh")
            with open(script, "wb") as f:
                f.write(b"#!/bin/sh\necho hi\n")
            os.chmod(script, 0o755)

            a1 = self.pack_mod.pack(tmp)
            a2 = self.pack_mod.pack(tmp)
            self.assertEqual(a1, a2)

            with tarfile.open(fileobj=io.BytesIO(a1), mode="r:gz") as tf:
                names = tf.getnames()
                self.assertEqual(names, ["sub", "a.txt", "sub/run.sh"])
                for member in tf.getmembers():
                    self.assertEqual(member.mtime, 0)
                    self.assertEqual(member.uid, 0)
                    self.assertEqual(member.gid, 0)
                    self.assertEqual(member.uname, "")
                    self.assertEqual(member.gname, "")
                self.assertEqual(tf.getmember("a.txt").mode, 0o644)
                self.assertEqual(tf.getmember("sub/run.sh").mode, 0o755)

    def test_catalog_workplaces_hashes_match_packed_folders(self):
        with open(os.path.join(REPO, "catalog", "workplaces.json"), "r", encoding="utf-8") as f:
            catalog = json.load(f)
        for entry in catalog["workplaces"]:
            folder = os.path.join(WORKPLACES, entry["name"])
            archive = self.pack_mod.pack(folder)
            self.assertEqual(entry["size"], len(archive), f"{entry['name']} size mismatch")
            self.assertEqual(
                entry["sha256"],
                hashlib.sha256(archive).hexdigest(),
                f"{entry['name']} sha256 mismatch",
            )


class TestCounterServer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="bate-cnt-")
        self.sock_path = os.path.join(self.tmp.name, "mcp.sock")
        env = dict(os.environ, BATE_MCP_SOCKET=self.sock_path)
        self.proc = subprocess.Popen(
            [sys.executable, os.path.join(WORKPLACES, "counter", "server.py")],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
        )
        wait_for_socket(self.sock_path)

    def tearDown(self):
        if self.proc.stdin:
            try:
                self.proc.stdin.close()
            except OSError:
                pass
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=5)
        if self.proc.stdout:
            self.proc.stdout.close()
        if self.proc.stderr:
            self.proc.stderr.close()
        self.tmp.cleanup()

    def test_http_framing_and_jsonrpc_errors(self):
        # Missing Content-Length -> 411
        code, _, _ = raw_unix_http(
            self.sock_path, b"POST / HTTP/1.1\r\nHost: unix\r\nConnection: close\r\n\r\n"
        )
        self.assertEqual(code, 411)

        # Invalid/negative/duplicate Content-Length -> 400
        for hdr in (
            b"Content-Length: -1\r\n",
            b"Content-Length: abc\r\n",
            b"Content-Length: 2\r\nContent-Length: 2\r\n",
        ):
            code, _, _ = raw_unix_http(
                self.sock_path, b"POST / HTTP/1.1\r\nHost: unix\r\n" + hdr + b"Connection: close\r\n\r\n"
            )
            self.assertEqual(code, 400)

        # Oversized Content-Length -> 413
        code, _, _ = raw_unix_http(
            self.sock_path,
            f"POST / HTTP/1.1\r\nHost: unix\r\nContent-Length: {16 * 1024 * 1024 + 1}\r\nConnection: close\r\n\r\n".encode(),
        )
        self.assertEqual(code, 413)

        # Invalid JSON -> -32700
        bad_json = b"{not json"
        code, _, body = raw_unix_http(
            self.sock_path,
            f"POST / HTTP/1.1\r\nHost: unix\r\nContent-Length: {len(bad_json)}\r\nConnection: close\r\n\r\n".encode()
            + bad_json,
        )
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(body)["error"]["code"], -32700)

        # Non-object JSON -> -32600
        code, resp = post_json(self.sock_path, [1, 2, 3])
        self.assertEqual(code, 200)
        self.assertEqual(resp["error"]["code"], -32600)

        # Missing method -> -32600
        code, resp = post_json(self.sock_path, {"jsonrpc": "2.0", "id": 1})
        self.assertEqual(code, 200)
        self.assertEqual(resp["error"]["code"], -32600)

        # Notification -> 202
        code, resp = post_json(self.sock_path, {"jsonrpc": "2.0", "method": "notifications/initialized"})
        self.assertEqual(code, 202)
        self.assertIsNone(resp)

        # Unknown method -> -32601
        code, resp = post_json(self.sock_path, {"jsonrpc": "2.0", "id": 2, "method": "unknown/method"})
        self.assertEqual(code, 200)
        self.assertEqual(resp["error"]["code"], -32601)

    def test_tools_and_unknown_tool_does_not_mutate_opened(self):
        # Backward-compatible no-params tools/call (used by appd/tests/service.rs:11331)
        code, resp = post_json(self.sock_path, {"jsonrpc": "2.0", "id": 7, "method": "tools/call"})
        self.assertEqual(code, 200)
        self.assertEqual(resp["result"]["count"], 1)

        # Unknown tool name and missing tool name in params -> -32602, no mutation of `opened`
        for params in (
            {"name": "nonexistent", "arguments": {"target": "1"}},
            {"name": None, "arguments": {"target": "1"}},
            {},
        ):
            code, resp = post_json(
                self.sock_path,
                {"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": params},
            )
            self.assertEqual(code, 200)
            self.assertEqual(resp["error"]["code"], -32602)

        # Verify `opened` is still None via counter://report
        code, resp = post_json(
            self.sock_path,
            {"jsonrpc": "2.0", "id": 9, "method": "resources/read", "params": {"uri": "counter://report"}},
        )
        self.assertEqual(code, 200)
        doc = json.loads(resp["result"]["contents"][0]["text"])
        state = json.loads("\n".join(doc["lines"]))
        self.assertEqual(state, {"count": 1, "picked": None, "opened": None})

        # Valid peek mutates `opened`
        code, resp = post_json(
            self.sock_path,
            {"jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": {"name": "peek", "arguments": {"target": "1"}}},
        )
        self.assertEqual(code, 200)
        self.assertEqual(resp["result"]["content"][0]["text"], "tick 1 of 1")

        # Invalid params/arguments/bool types -> -32602
        for body in (
            {"jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": []},
            {"jsonrpc": "2.0", "id": 12, "method": "tools/call", "params": {"name": "tick", "arguments": []}},
            {"jsonrpc": "2.0", "id": 13, "method": "tools/call", "params": {"name": "tick", "arguments": {"times": True}}},
            {"jsonrpc": "2.0", "id": 14, "method": "tools/call", "params": {"name": "tick", "arguments": {"times": 1.5}}},
            {"jsonrpc": "2.0", "id": 15, "method": "tools/call", "params": {"name": "pick", "arguments": {"target": True}}},
        ):
            code, resp = post_json(self.sock_path, body)
            self.assertEqual(code, 200)
            self.assertEqual(resp["error"]["code"], -32602)

    def test_subscribe_unsubscribe_and_bounded_sse_queue(self):
        # Reject unknown or non-string URIs
        for uri in ("counter://unknown", 123, ["counter://ticks"]):
            for method in ("resources/subscribe", "resources/unsubscribe"):
                code, resp = post_json(
                    self.sock_path,
                    {"jsonrpc": "2.0", "id": 20, "method": method, "params": {"uri": uri}},
                )
                self.assertEqual(code, 200)
                self.assertEqual(resp["error"]["code"], -32602)

        # Subscribe to counter://ticks
        code, resp = post_json(
            self.sock_path,
            {"jsonrpc": "2.0", "id": 21, "method": "resources/subscribe", "params": {"uri": "counter://ticks"}},
        )
        self.assertEqual(code, 200)
        self.assertEqual(resp["result"], {})

        # Open an SSE stream and verify it receives an update
        sse = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sse.settimeout(3.0)
        try:
            sse.connect(self.sock_path)
            sse.sendall(b"GET / HTTP/1.1\r\nHost: unix\r\nAccept: text/event-stream\r\n\r\n")
            headers = b""
            while b"\r\n\r\n" not in headers:
                headers += sse.recv(4096)
            self.assertIn(b"200", headers.split(b"\r\n", 1)[0])

            code, resp = post_json(
                self.sock_path,
                {"jsonrpc": "2.0", "id": 22, "method": "tools/call", "params": {"name": "tick", "arguments": {}}},
            )
            self.assertEqual(code, 200)
            data = sse.recv(4096)
            self.assertIn(b"notifications/resources/updated", data)
            self.assertIn(b"counter://ticks", data)

            # Unsubscribe stops updates
            code, resp = post_json(
                self.sock_path,
                {"jsonrpc": "2.0", "id": 23, "method": "resources/unsubscribe", "params": {"uri": "counter://ticks"}},
            )
            self.assertEqual(code, 200)
            self.assertEqual(resp["result"], {})
        finally:
            sse.close()

        # Stalled SSE client must not block or crash server even after >256 events
        code, _ = post_json(
            self.sock_path,
            {"jsonrpc": "2.0", "id": 24, "method": "resources/subscribe", "params": {"uri": "counter://ticks"}},
        )
        self.assertEqual(code, 200)
        stalled = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            stalled.connect(self.sock_path)
            stalled.sendall(b"GET / HTTP/1.1\r\nHost: unix\r\n\r\n")
            # Shrink receive buffer so kernel stalls the writer if server ever blocks
            try:
                stalled.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1024)
            except OSError:
                pass
            for i in range(300):
                code, resp = post_json(
                    self.sock_path,
                    {"jsonrpc": "2.0", "id": 100 + i, "method": "tools/call", "params": {"name": "tick", "arguments": {}}},
                )
                self.assertEqual(code, 200)
                self.assertEqual(resp["result"]["count"], i + 2)
        finally:
            stalled.close()


class TestGhidraServer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="bate-gh-")
        self.data_dir = os.path.join(self.tmp.name, "data")
        self.work_dir = os.path.join(self.tmp.name, "work")
        os.makedirs(self.data_dir)
        os.makedirs(os.path.join(self.work_dir, "binaries"))
        self.sock_path = os.path.join(self.data_dir, "mcp.sock")

        with mock.patch.dict(
            os.environ,
            {"BATE_MCP_SOCKET": self.sock_path, "BATE_WORK_DIR": self.work_dir},
        ):
            self.mod = load_module("workplaces_ghidra_server", os.path.join(WORKPLACES, "ghidra", "server.py"))

    def tearDown(self):
        self.tmp.cleanup()

    def test_java_tool_options_quoting_and_rejection(self):
        opts = self.mod.java_tool_options("/tmp/my data", "/tmp/my tmp")
        self.assertEqual(opts, '-Duser.home="/tmp/my data" -Djava.io.tmpdir="/tmp/my tmp"')

        opts_default = self.mod.java_tool_options("/tmp/my data", None)
        self.assertEqual(opts_default, '-Duser.home="/tmp/my data" -Djava.io.tmpdir="/tmp/my data"')

        opts_empty = self.mod.java_tool_options("/tmp/my data", "")
        self.assertEqual(opts_empty, '-Duser.home="/tmp/my data" -Djava.io.tmpdir="/tmp/my data"')

        for bad in ('/tmp/bad"quote', "/tmp/bad\nline", "/tmp/bad\rline", "/tmp/bad\x00nul"):
            with self.assertRaises(self.mod.Failed):
                self.mod.java_tool_options(bad, "/tmp/ok")
            with self.assertRaises(self.mod.Failed):
                self.mod.java_tool_options("/tmp/ok", bad)

    def test_ghidra_http_protocol_guards(self):
        env = dict(os.environ, BATE_MCP_SOCKET=self.sock_path, BATE_WORK_DIR=self.work_dir)
        proc = subprocess.Popen(
            [sys.executable, os.path.join(WORKPLACES, "ghidra", "server.py")],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
        )
        try:
            wait_for_socket(self.sock_path)
            # Missing Content-Length -> 411
            code, _, _ = raw_unix_http(
                self.sock_path, b"POST / HTTP/1.1\r\nHost: unix\r\nConnection: close\r\n\r\n"
            )
            self.assertEqual(code, 411)
            # Oversized Content-Length -> 413
            code, _, _ = raw_unix_http(
                self.sock_path,
                f"POST / HTTP/1.1\r\nHost: unix\r\nContent-Length: {16 * 1024 * 1024 + 1}\r\nConnection: close\r\n\r\n".encode(),
            )
            self.assertEqual(code, 413)
            # Notification -> 202
            code, resp = post_json(self.sock_path, {"jsonrpc": "2.0", "method": "notifications/initialized"})
            self.assertEqual(code, 202)
            self.assertIsNone(resp)
            # Unknown method -> -32601
            code, resp = post_json(self.sock_path, {"jsonrpc": "2.0", "id": 1, "method": "bogus/method"})
            self.assertEqual(resp["error"]["code"], -32601)
            # Subscribe / unsubscribe validation
            code, resp = post_json(
                self.sock_path,
                {"jsonrpc": "2.0", "id": 2, "method": "resources/subscribe", "params": {"uri": "ghidra://nope"}},
            )
            self.assertEqual(resp["error"]["code"], -32602)
            code, resp = post_json(
                self.sock_path,
                {"jsonrpc": "2.0", "id": 3, "method": "resources/subscribe", "params": {"uri": "ghidra://binaries"}},
            )
            self.assertEqual(resp["result"], {})
            code, resp = post_json(
                self.sock_path,
                {"jsonrpc": "2.0", "id": 4, "method": "resources/unsubscribe", "params": {"uri": "ghidra://binaries"}},
            )
            self.assertEqual(resp["result"], {})
            # Invalid tool / non-dict args -> -32602
            code, resp = post_json(
                self.sock_path,
                {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "no_such_tool", "arguments": {}}},
            )
            self.assertEqual(resp["error"]["code"], -32602)
            code, resp = post_json(
                self.sock_path,
                {"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "add_binary", "arguments": {"path": 123}}},
            )
            self.assertEqual(resp["error"]["code"], -32602)
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
            proc.stdout.close()
            proc.stderr.close()

    def test_sse_queue_bounded_drop_oldest(self):
        q = queue.Queue(maxsize=self.mod.MAX_STREAM_QUEUE)
        self.assertEqual(self.mod.MAX_STREAM_QUEUE, 256)
        with self.mod.lock:
            self.mod.streams.append(q)
            try:
                for i in range(300):
                    self.mod.publish(f"msg-{i}".encode())
            finally:
                self.mod.streams.remove(q)
        self.assertEqual(q.qsize(), 256)
        # Oldest items (0..43) dropped; first remaining is 44, last is 299
        self.assertEqual(q.get_nowait(), b"msg-44")
        last = None
        while not q.empty():
            last = q.get_nowait()
        self.assertEqual(last, b"msg-299")

    def test_ghidra_timeout_reaps_process_and_clears_proc(self):
        g = self.mod.Ghidra()
        fake_proc = mock.MagicMock()
        fake_proc.poll.return_value = None
        g.proc = fake_proc
        with self.assertRaises(self.mod.Failed):
            g.wait(0.01)
        fake_proc.kill.assert_called_once()
        fake_proc.wait.assert_called_once_with(timeout=5)
        self.assertIsNone(g.proc)

    def test_ghidra_oserror_kills_reaps_and_fails_immediately(self):
        g = self.mod.Ghidra()
        fake_proc = mock.MagicMock()
        fake_proc.poll.return_value = None
        fake_proc.stdin.write.side_effect = BrokenPipeError("pipe gone")
        g.proc = fake_proc
        # Even if an unrelated item sits in answers, OSError must not continue into wait(timeout)
        g.answers.put({"id": 1, "result": "stale"})
        t0 = time.monotonic()
        with self.assertRaises(self.mod.Failed):
            g.ask("programs", timeout=30)
        self.assertLess(time.monotonic() - t0, 2.0)
        fake_proc.kill.assert_called_once()
        fake_proc.wait.assert_called_once_with(timeout=5)
        self.assertIsNone(g.proc)

    def test_ghidra_reader_malformed_json_does_not_hang(self):
        g = self.mod.Ghidra()
        # Fake launcher script that prints ready, then malformed JSON on request
        fake_ghidra = os.path.join(self.tmp.name, "ghidra", "12.0", "support")
        fake_jdk = os.path.join(self.tmp.name, "jdk", "21", "Contents", "Home")
        os.makedirs(fake_ghidra)
        os.makedirs(fake_jdk)
        launcher = os.path.join(fake_ghidra, "analyzeHeadless")
        with open(launcher, "w", encoding="utf-8") as f:
            f.write(
                f"#!{sys.executable}\n"
                "import sys\n"
                'print(\'BATE> {"ready": true}\', flush=True)\n'
                "sys.stdin.readline()\n"
                'print("BATE> {broken-json", flush=True)\n'
            )
        os.chmod(launcher, 0o755)
        self.mod.FOLDER = self.tmp.name
        with mock.patch.object(self.mod, "natives"):
            t0 = time.monotonic()
            with self.assertRaises(self.mod.Failed) as ctx:
                g.ask("programs", timeout=10)
            self.assertLess(time.monotonic() - t0, 3.0)
            self.assertIn("invalid JSON", str(ctx.exception))
            self.assertIsNone(g.proc)

    def test_ghidra_drains_stale_id_and_fails_on_desync_or_missing_result(self):
        g = self.mod.Ghidra()
        fake_proc = mock.MagicMock()
        fake_proc.poll.return_value = None
        g.proc = fake_proc
        g.n = 5  # next ask will be id=6
        # Stale id=4 followed by matching id=6
        g.answers.put({"id": 4, "result": "old"})
        g.answers.put({"id": 6, "result": ["prog1"]})
        self.assertEqual(g.ask("programs", timeout=5), ["prog1"])

        # Future/unexpected id -> kills proc and raises Failed
        g.answers.put({"id": 999, "result": "wrong"})
        with self.assertRaises(self.mod.Failed):
            g.ask("programs", timeout=5)
        self.assertIsNone(g.proc)

        # Missing both "result" and "error" -> kills proc and raises Failed
        fake_proc2 = mock.MagicMock()
        fake_proc2.poll.return_value = None
        g.proc = fake_proc2
        g.answers.put({"id": g.n + 1})
        with self.assertRaises(self.mod.Failed):
            g.ask("programs", timeout=5)
        self.assertIsNone(g.proc)

    def test_ask_snapshots_binaries_under_lock(self):
        # Concurrent mutation of `binaries` during `ask()` must not raise RuntimeError
        stop = threading.Event()
        errors = []

        def mutator():
            i = 0
            while not stop.is_set():
                with self.mod.lock:
                    self.mod.binaries[f"b{i}"] = {"state": "ready", "error": ""}
                    if i > 5:
                        self.mod.binaries.pop(f"b{i - 5}", None)
                i += 1

        t = threading.Thread(target=mutator)
        t.start()
        try:
            g = self.mod.Ghidra()
            fake_proc = mock.MagicMock()
            fake_proc.poll.return_value = None
            g.proc = fake_proc
            for k in range(1, 51):
                g.answers.put({"id": k, "result": []})
                try:
                    g.ask("programs", timeout=2)
                except Exception as e:
                    errors.append(e)
                    break
        finally:
            stop.set()
            t.join(timeout=2)
        self.assertEqual(errors, [])

    def test_natives_atomic_install_and_three_file_check(self):
        root = os.path.join(self.tmp.name, "ghidra", "ghidra_12.1.4_PUBLIC")
        launcher = os.path.join(root, "support", "analyzeHeadless")
        cpp_dir = os.path.join(root, "Ghidra", "Features", "Decompiler", "src", "decompile", "cpp")
        os.makedirs(os.path.dirname(launcher), exist_ok=True)
        os.makedirs(cpp_dir, exist_ok=True)
        with open(os.path.join(cpp_dir, "Makefile"), "w", encoding="utf-8") as f:
            f.write("all:\n")

        add_on = os.path.join(self.data_dir, "Library", "ghidra", "ghidra_12.1.4_PUBLIC", "Extensions", "BateNatives")
        out = os.path.join(add_on, "os", "mac_arm_64", "decompile")
        manifest = os.path.join(add_on, "Module.manifest")
        props = os.path.join(add_on, "extension.properties")

        # Partial state: `decompile` exists, but metadata files are missing -> must NOT early return
        os.makedirs(os.path.dirname(out), exist_ok=True)
        with open(out, "wb") as f:
            f.write(b"stale")

        replace_checks = []
        real_replace = os.replace

        def checked_replace(src, dst):
            replace_checks.append((
                os.path.dirname(src) == os.path.dirname(dst),
                os.path.isfile(manifest),
                os.path.isfile(props),
                dst == out,
            ))
            return real_replace(src, dst)

        def fake_make(cmd, cwd, **kwargs):
            with open(os.path.join(cwd, "ghidra_opt"), "wb") as f:
                f.write(b"compiled-binary")
            return mock.Mock(returncode=0, stderr="")

        with mock.patch.object(sys, "platform", "darwin"), \
             mock.patch.object(self.mod.platform, "machine", return_value="arm64"), \
             mock.patch.object(self.mod.subprocess, "run", side_effect=fake_make) as mock_run, \
             mock.patch.object(self.mod.os, "replace", side_effect=checked_replace):
            self.mod.natives(launcher)
            self.assertEqual(mock_run.call_count, 1)
            self.assertEqual(replace_checks, [(True, True, True, True)])
            with open(out, "rb") as f:
                self.assertEqual(f.read(), b"compiled-binary")

            # Second call with all 3 files present -> early return without rebuilding
            self.mod.natives(launcher)
            self.assertEqual(mock_run.call_count, 1)

    def test_watch_ignores_symlinks_and_analyse_reconciles_name_and_clears_cache(self):
        # Create an outside secret file and a symlink to it inside INBOX, plus a regular file
        outside = os.path.join(self.tmp.name, "secret.bin")
        with open(outside, "wb") as f:
            f.write(b"secret")
        os.symlink(outside, os.path.join(self.mod.INBOX, "link.bin"))
        regular = os.path.join(self.mod.INBOX, "real.bin")
        with open(regular, "wb") as f:
            f.write(b"ELF")

        self.mod.loaded = True
        last, tried = {}, set()
        # First scan sees regular file only (not symlink); second scan sees settled file and adds it
        last = self.mod.watch_step(last, tried)
        self.assertIn("real.bin", last)
        self.assertNotIn("link.bin", last)
        self.assertNotIn("real.bin", self.mod.binaries)

        last = self.mod.watch_step(last, tried)
        self.assertIn("real.bin", self.mod.binaries)
        self.assertEqual(self.mod.binaries["real.bin"]["state"], "analysing")
        self.assertNotIn("link.bin", self.mod.binaries)

        # Drain queued job and test analyse_one reconciling returned program name + clearing cache
        queued_path, queued_name = self.mod.jobs.get_nowait()
        self.assertEqual(queued_name, "real.bin")
        self.mod.cache[("functions", "old", ())] = ["stale"]
        q = queue.Queue(maxsize=16)
        with self.mod.lock:
            self.mod.subscribed.add(self.mod.BINARIES)
            self.mod.streams.append(q)
        try:
            with mock.patch.object(
                self.mod.ghidra, "ask", return_value={"program": "real.bin.1", "functions": 3}
            ):
                self.mod.analyse_one(queued_path, queued_name)
        finally:
            with self.mod.lock:
                self.mod.streams.remove(q)

        self.assertNotIn("real.bin", self.mod.binaries)
        self.assertEqual(self.mod.binaries["real.bin.1"], {"state": "ready", "error": ""})
        self.assertEqual(self.mod.shown["binary"], "real.bin.1")
        self.assertEqual(self.mod.cache, {})
        self.assertFalse(q.empty())

    def test_ghidra_analyses_the_next_binary_after_an_error_of_the_system(self):
        for name in ("a.bin", "b.bin"):
            self.mod.binaries[name] = {"state": "analysing", "error": ""}
            self.mod.jobs.put((f"/made/up/{name}", name))
        answers = [OSError(28, "No space left on device"), {"program": "b.bin"}]
        with mock.patch.object(self.mod.ghidra, "ask", side_effect=answers):
            threading.Thread(target=self.mod.analyse, daemon=True).start()
            deadline = time.monotonic() + 20
            while self.mod.binaries["b.bin"]["state"] == "analysing" and time.monotonic() < deadline:
                time.sleep(0.01)
        self.assertEqual(self.mod.binaries["a.bin"]["state"], "failed")
        self.assertIn("No space left", self.mod.binaries["a.bin"]["error"])
        self.assertEqual(self.mod.binaries["b.bin"]["state"], "ready")


class TestBateServerJavaHardening(unittest.TestCase):
    def test_java_hardening_invariants(self):
        java_path = os.path.join(WORKPLACES, "ghidra", "ghidra_scripts", "BateServer.java")
        with open(java_path, "r", encoding="utf-8") as f:
            src = f.read()

        # No unconditional endTransaction(tx, true) remaining
        self.assertNotIn("endTransaction(tx, true)", src)
        # All 3 transactions use boolean ok = false ... endTransaction(tx, ok)
        self.assertEqual(src.count("boolean ok = false;"), 3)
        self.assertEqual(src.count("p.endTransaction(tx, ok);"), 3)
        # Disposes DecompInterface if openProgram fails
        self.assertIn("ifc.dispose();", src)
        # Null checks for decompiled function, C text, external label, path, comment text
        self.assertIn("res.getDecompiledFunction()", src)
        self.assertIn("df == null ? null : df.getC()", src)
        self.assertIn("loc.getLabel()", src)
        self.assertIn('path == null || path.isEmpty()', src)
        self.assertIn("if (text == null)", src)
        # text() validates primitive string
        self.assertIn("e.isJsonPrimitive()", src)
        self.assertIn("opElem.isJsonPrimitive()", src)


if __name__ == "__main__":
    unittest.main()
