#!/usr/bin/env python3
"""Unit and integration tests for the `code-review` workplace."""
import hashlib
import json
import os
import socket
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest

WORKPLACES_DIR = os.path.dirname(os.path.abspath(__file__))
CODE_REVIEW_DIR = os.path.join(WORKPLACES_DIR, "code-review")
PACK_SCRIPT = os.path.join(WORKPLACES_DIR, "pack.py")
SERVER_SCRIPT = os.path.join(CODE_REVIEW_DIR, "server.py")


def http_over_unix(sock_path: str, method: str, path: str = "/mcp", body: bytes | None = None, headers: dict | None = None) -> tuple[int, dict[str, str], bytes]:
    """Sends one HTTP/1.0 request over a Unix domain socket and returns (status, headers, body)."""
    req_headers = {
        "host": "localhost",
        "accept": "application/json, text/event-stream",
    }
    if body is not None:
        req_headers["content-type"] = "application/json"
        req_headers["content-length"] = str(len(body))
    if headers:
        req_headers.update(headers)

    lines = [f"{method} {path} HTTP/1.0"] + [f"{k}: {v}" for k, v in req_headers.items()]
    raw_req = ("\r\n".join(lines) + "\r\n\r\n").encode("utf-8") + (body or b"")

    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(5.0)
        s.connect(sock_path)
        s.sendall(raw_req)
        chunks = []
        while True:
            chunk = s.recv(65536)
            if not chunk:
                break
            chunks.append(chunk)

    raw_resp = b"".join(chunks)
    head, _, resp_body = raw_resp.partition(b"\r\n\r\n")
    head_lines = head.decode("utf-8", errors="replace").split("\r\n")
    status = int(head_lines[0].split(" ")[1])
    resp_headers = {}
    for line in head_lines[1:]:
        if ":" in line:
            k, v = line.split(":", 1)
            resp_headers[k.strip().lower()] = v.strip()
    return status, resp_headers, resp_body


def wait_for_socket(sock_path: str, timeout: float = 5.0) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if os.path.exists(sock_path):
            try:
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
                    s.settimeout(0.5)
                    s.connect(sock_path)
                return
            except OSError:
                pass
        time.sleep(0.02)
    raise AssertionError(f"server socket did not become ready at {sock_path}")


class TestManifestAndPacking(unittest.TestCase):
    def test_manifest_matches_workplace_schema(self):
        manifest_path = os.path.join(CODE_REVIEW_DIR, "workplace.json")
        with open(manifest_path, "r", encoding="utf-8") as f:
            raw = f.read()
        self.assertLessEqual(len(raw.encode("utf-8")), 64 * 1024)
        m = json.loads(raw)

        # Connector / workplace name rules from appd/src/workplaces.rs
        self.assertEqual(m["name"], "code-review")
        self.assertRegex(m["name"], r"^[a-z0-9_-]{1,40}$")
        self.assertNotIn("__", m["name"])

        self.assertEqual(m["version"], "1.0.0")
        self.assertLessEqual(len(m["version"]), 40)
        self.assertFalse(any(ord(c) < 32 for c in m["version"]))

        desc = m["description"]
        self.assertTrue(1 <= len(desc) <= 500)
        self.assertFalse(any(ord(c) < 32 for c in desc))

        self.assertEqual(m["program"], {"command": "python3", "args": ["server.py"]})
        self.assertTrue(os.path.isfile(SERVER_SCRIPT))
        self.assertTrue(os.access(SERVER_SCRIPT, os.X_OK), "server.py must be executable")

        self.assertEqual(m["needs"], {"folders": [], "hosts": [], "commands": ["python3", "git"]})

    def test_deterministic_pack(self):
        with tempfile.TemporaryDirectory(prefix="bate-pack-") as tmp:
            out1 = os.path.join(tmp, "code-review-1.tar.gz")
            out2 = os.path.join(tmp, "code-review-2.tar.gz")
            r1 = subprocess.run([sys.executable, PACK_SCRIPT, CODE_REVIEW_DIR, out1], check=True, capture_output=True, text=True)
            r2 = subprocess.run([sys.executable, PACK_SCRIPT, CODE_REVIEW_DIR, out2], check=True, capture_output=True, text=True)
            self.assertEqual(r1.stdout.strip(), r2.stdout.strip())

            with open(out1, "rb") as f1, open(out2, "rb") as f2:
                b1, b2 = f1.read(), f2.read()
            self.assertEqual(b1, b2)
            size_str, sha_str = r1.stdout.strip().split()
            self.assertEqual(int(size_str), len(b1))
            self.assertEqual(sha_str, hashlib.sha256(b1).hexdigest())

            with tarfile.open(out1, "r:gz") as tf:
                members = {info.name: info for info in tf.getmembers()}
            self.assertIn("workplace.json", members)
            self.assertIn("server.py", members)
            self.assertEqual(members["server.py"].mode, 0o755)
            self.assertIn("roles/reviewer.md", members)
            self.assertIn("skills/code-review/SKILL.md", members)
            for name in members:
                self.assertNotIn("test_", name)
                self.assertNotIn("__pycache__", name)


class TestRoleAndSkill(unittest.TestCase):
    def test_reviewer_role_front_matter(self):
        role_path = os.path.join(CODE_REVIEW_DIR, "roles", "reviewer.md")
        with open(role_path, "r", encoding="utf-8") as f:
            text = f.read()
        self.assertLessEqual(len(text.encode("utf-8")), 64 * 1024)
        lines = text.splitlines()
        self.assertEqual(lines[0].strip(), "---")
        closing = lines.index("---", 1)
        head = lines[1:closing]
        body = "\n".join(lines[closing + 1 :]).strip()
        self.assertTrue(1 <= len(body) <= 8000)

        allowed_keys = {"name", "model", "effort", "skills", "read", "write", "run", "connector", "desktop", "apple_read", "apple_change"}
        seen = {}
        for line in head:
            stripped = line.strip()
            if not stripped or stripped.startswith("#"):
                continue
            key, value = stripped.split(":", 1)
            key, value = key.strip(), value.strip().strip("\"'")
            self.assertNotIn(key, seen)
            self.assertIn(key, allowed_keys)
            seen[key] = value

        self.assertIn("name", seen)
        self.assertTrue(1 <= len(seen["name"]) <= 80)
        self.assertEqual(seen.get("write"), "never")
        # Workplace skills live under skills/ (attached automatically), not inside roles/.
        self.assertNotIn("skills", seen)

    def test_skill_front_matter(self):
        skill_path = os.path.join(CODE_REVIEW_DIR, "skills", "code-review", "SKILL.md")
        with open(skill_path, "r", encoding="utf-8") as f:
            text = f.read()
        lines = text.splitlines()
        self.assertEqual(lines[0].strip(), "---")
        closing = lines.index("---", 1)
        head = {}
        for line in lines[1:closing]:
            if ":" in line:
                k, v = line.split(":", 1)
                head[k.strip()] = v.strip().strip("\"'")

        self.assertEqual(head["name"], "code-review")
        self.assertRegex(head["name"], r"^[a-z0-9-]{1,64}$")
        desc = head["description"]
        self.assertTrue(1 <= len(desc) <= 1024)
        self.assertFalse(any(ord(c) < 32 or c in ("\u2028", "\u2029") for c in desc))


class TestLiveServer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="bate-cr-")
        self.repo = os.path.join(self.tmp.name, "repo")
        self.state = os.path.join(self.tmp.name, "state")
        os.makedirs(self.repo)
        os.makedirs(self.state)
        self.sock = os.path.join(self.state, "mcp")

        def git(*args):
            subprocess.run(["git", *args], cwd=self.repo, check=True, capture_output=True, text=True)

        git("init", "-b", "main")
        git("config", "user.name", "Test Reviewer")
        git("config", "user.email", "reviewer@example.test")

        os.makedirs(os.path.join(self.repo, "src"))
        with open(os.path.join(self.repo, "README.md"), "w", encoding="utf-8") as f:
            f.write("# Demo Repo\n")
        with open(os.path.join(self.repo, "src", "app.py"), "w", encoding="utf-8") as f:
            f.write("def greet(name):\n    return f'hi {name}'\n")
        git("add", "README.md", "src/app.py")
        git("commit", "-m", "Initial commit")

        with open(os.path.join(self.repo, "README.md"), "a", encoding="utf-8") as f:
            f.write("Second commit line.\n")
        git("add", "README.md")
        git("commit", "-m", "Update README")

        # Unstaged modification
        with open(os.path.join(self.repo, "src", "app.py"), "w", encoding="utf-8") as f:
            f.write("def greet(name):\n    return f'hello {name}!'\n\ndef bye():\n    return 'bye'\n")

        # Staged addition
        with open(os.path.join(self.repo, "src", "staged.py"), "w", encoding="utf-8") as f:
            f.write("VALUE = 42\n")
        git("add", "src/staged.py")

        # Untracked file
        with open(os.path.join(self.repo, "notes.txt"), "w", encoding="utf-8") as f:
            f.write("scratch note\n")

        # Symlink escaping repo root
        os.symlink("/etc/passwd", os.path.join(self.repo, "escape_link"))

        env = dict(os.environ, BATE_MCP_SOCKET=self.sock, BATE_WORK_DIR=self.repo)
        self.proc = subprocess.Popen(
            [sys.executable, SERVER_SCRIPT],
            cwd=CODE_REVIEW_DIR,
            stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            env=env,
        )
        wait_for_socket(self.sock)
        self.req_id = 0
        self.session_id = None

    def tearDown(self):
        if self.proc.poll() is None:
            if self.proc.stdin:
                self.proc.stdin.close()
            try:
                self.proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=2)
        if self.proc.stderr:
            self.proc.stderr.close()
        self.tmp.cleanup()

    def rpc(self, method: str, params: dict | None = None) -> tuple[dict, dict[str, str]]:
        self.req_id += 1
        payload = {"jsonrpc": "2.0", "id": self.req_id, "method": method}
        if params is not None:
            payload["params"] = params
        headers = {"mcp-session-id": self.session_id} if self.session_id else {}
        status, resp_headers, body = http_over_unix(
            self.sock, "POST", "/mcp", json.dumps(payload).encode("utf-8"), headers=headers
        )
        self.assertEqual(status, 200)
        return json.loads(body.decode("utf-8")), resp_headers

    def call_tool(self, name: str, arguments: dict | None = None) -> dict:
        resp, _ = self.rpc("tools/call", {"name": name, "arguments": arguments or {}})
        self.assertIn("result", resp, resp)
        return resp["result"]

    def test_end_to_end_mcp_tools_security_and_surfaces(self):
        # 1. Initialize + initialized notification
        init_resp, init_headers = self.rpc(
            "initialize",
            {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "test", "version": "1.0"}},
        )
        self.assertIn("mcp-session-id", init_headers)
        self.session_id = init_headers["mcp-session-id"]
        init_res = init_resp["result"]
        self.assertEqual(init_res["serverInfo"]["name"], "code-review")
        self.assertTrue(init_res["capabilities"]["resources"]["subscribe"])

        notif_status, _, _ = http_over_unix(
            self.sock,
            "POST",
            "/mcp",
            json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}).encode("utf-8"),
            headers={"mcp-session-id": self.session_id},
        )
        self.assertEqual(notif_status, 202)

        # 2. tools/list
        tools_resp, _ = self.rpc("tools/list", {})
        tools = {t["name"]: t for t in tools_resp["result"]["tools"]}
        for required_tool in ("git_status", "git_diff_summary", "git_log", "review_note", "view_diff"):
            self.assertIn(required_tool, tools)
        for ro_tool in ("git_status", "git_diff_summary", "git_log"):
            self.assertTrue(tools[ro_tool].get("annotations", {}).get("readOnlyHint"))
        self.assertFalse(tools["review_note"].get("annotations", {}).get("readOnlyHint", False))

        # 3. git_status
        st_res = self.call_tool("git_status")
        self.assertFalse(st_res.get("isError", False))
        st = json.loads(st_res["content"][0]["text"])
        self.assertEqual(st["branch"], "main")
        self.assertFalse(st["clean"])
        self.assertEqual([x["path"] for x in st["staged"]], ["src/staged.py"])
        self.assertEqual([x["path"] for x in st["unstaged"]], ["src/app.py"])
        self.assertIn("notes.txt", st["untracked"])

        # 4. git_diff_summary (all + single path + injection/traversal rejections)
        diff_all = json.loads(self.call_tool("git_diff_summary")["content"][0]["text"])
        by_path = {f["path"]: f for f in diff_all["files"]}
        self.assertIn("src/app.py", by_path)
        self.assertEqual(by_path["src/app.py"]["added"], 4)
        self.assertEqual(by_path["src/app.py"]["removed"], 1)
        self.assertIn("src/staged.py", by_path)
        self.assertEqual(by_path["src/staged.py"]["added"], 1)

        diff_one = json.loads(self.call_tool("git_diff_summary", {"path": "src/app.py"})["content"][0]["text"])
        self.assertEqual(diff_one["path"], "src/app.py")
        self.assertIn("hello {name}!", diff_one["diff"])
        self.assertFalse(diff_one["truncated"])

        evil_output = os.path.join(self.tmp.name, "should_not_exist")
        for bad_path in (
            "../etc/passwd",
            "src/../../etc/passwd",
            "/etc/passwd",
            f"--output={evil_output}",
            "--exec=id",
            "-p",
            "src/app.py\x00extra",
            "src\\app.py",
            "escape_link",
        ):
            bad_res = self.call_tool("git_diff_summary", {"path": bad_path})
            self.assertTrue(bad_res.get("isError"), f"expected rejection for {bad_path!r}")
        self.assertFalse(os.path.exists(evil_output))

        # 5. git_log (default + clamped bounds)
        log_default = json.loads(self.call_tool("git_log")["content"][0]["text"])
        self.assertEqual(log_default["limit"], 20)
        self.assertEqual([c["subject"] for c in log_default["commits"]], ["Update README", "Initial commit"])

        log_one = json.loads(self.call_tool("git_log", {"limit": 1})["content"][0]["text"])
        self.assertEqual(len(log_one["commits"]), 1)
        self.assertEqual(log_one["commits"][0]["subject"], "Update README")

        log_hi = json.loads(self.call_tool("git_log", {"limit": 999})["content"][0]["text"])
        self.assertEqual(log_hi["limit"], 50)
        log_lo = json.loads(self.call_tool("git_log", {"limit": 0})["content"][0]["text"])
        self.assertEqual(log_lo["limit"], 1)
        self.assertTrue(self.call_tool("git_log", {"limit": True}).get("isError"))

        # 6. Subscribe to SSE stream and test review_note add/list/clear + notifications
        self.rpc("resources/subscribe", {"uri": "code-review://changes"})
        self.rpc("resources/subscribe", {"uri": "code-review://diff"})

        sse_events: list[dict] = []
        sse_ready = threading.Event()
        sse_got = threading.Event()
        sse_sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sse_sock.settimeout(3.0)
        sse_sock.connect(self.sock)
        sse_sock.sendall(
            f"GET /mcp HTTP/1.0\r\nhost: localhost\r\naccept: text/event-stream\r\nmcp-session-id: {self.session_id}\r\n\r\n".encode()
        )

        def read_sse():
            buf = b""
            while b"\r\n\r\n" not in buf:
                chunk = sse_sock.recv(4096)
                if not chunk:
                    return
                buf += chunk
            sse_ready.set()
            _, _, rest = buf.partition(b"\r\n\r\n")
            data_buf = rest
            while not sse_got.is_set():
                try:
                    chunk = sse_sock.recv(4096)
                except OSError:
                    break
                if not chunk:
                    break
                data_buf += chunk
                while b"\n\n" in data_buf:
                    frame, _, data_buf = data_buf.partition(b"\n\n")
                    for line in frame.decode("utf-8", errors="replace").splitlines():
                        if line.startswith("data:"):
                            sse_events.append(json.loads(line[5:].strip()))
                    if len(sse_events) >= 2:
                        sse_got.set()
                        return

        sse_thread = threading.Thread(target=read_sse, daemon=True)
        sse_thread.start()
        self.assertTrue(sse_ready.wait(timeout=2.0), "SSE stream did not open")

        # Invalid review_note inputs rejected
        self.assertTrue(self.call_tool("review_note", {"action": "add", "file": "../evil", "note": "x"}).get("isError"))
        self.assertTrue(self.call_tool("review_note", {"action": "add", "file": "src/app.py", "severity": "critical", "note": "x"}).get("isError"))
        self.assertTrue(self.call_tool("review_note", {"action": "add", "file": "src/app.py", "note": "   "}).get("isError"))

        added = json.loads(
            self.call_tool(
                "review_note",
                {"action": "add", "file": "src/app.py", "line": 2, "severity": "warning", "note": "Check punctuation."},
            )["content"][0]["text"]
        )
        self.assertEqual(added["total"], 1)
        self.assertEqual(added["note"]["severity"], "warning")
        self.assertTrue(os.path.isfile(os.path.join(self.state, "notes.json")))

        self.assertTrue(sse_got.wait(timeout=2.0), f"expected SSE update notifications, got {sse_events}")
        notified_uris = {e["params"]["uri"] for e in sse_events if e.get("method") == "notifications/resources/updated"}
        self.assertEqual(notified_uris, {"code-review://changes", "code-review://diff"})
        sse_sock.close()
        sse_thread.join(timeout=1.0)

        listed = json.loads(self.call_tool("review_note", {"action": "list"})["content"][0]["text"])
        self.assertEqual(listed["count"], 1)
        self.assertEqual(listed["notes"][0]["file"], "src/app.py")

        # 7. resources/list + resources/read on all 3 Surfaces
        res_list, _ = self.rpc("resources/list", {})
        surfaces = {r["uri"]: r for r in res_list["result"]["resources"]}
        self.assertEqual(surfaces["code-review://changes"]["mimeType"], "application/vnd.bate.table+json")
        self.assertEqual(surfaces["code-review://tree"]["mimeType"], "application/vnd.bate.tree+json")
        self.assertEqual(surfaces["code-review://diff"]["mimeType"], "application/vnd.bate.code+json")

        # Table surface
        tbl_resp, _ = self.rpc("resources/read", {"uri": "code-review://changes", "_meta": {"bate/part": {"offset": 0, "limit": 50}}})
        tbl_content = tbl_resp["result"]["contents"][0]
        self.assertEqual(tbl_content["mimeType"], "application/vnd.bate.table+json")
        tbl = json.loads(tbl_content["text"])
        self.assertEqual(tbl["columns"], ["Path", "Status", "Added", "Removed", "Notes"])
        self.assertEqual(tbl["select"], "view_diff")
        row_map = {r["id"]: r["cells"] for r in tbl["rows"]}
        self.assertIn("src/app.py", row_map)
        self.assertEqual(row_map["src/app.py"][4], "1")  # 1 review note

        # Tree surface
        tree_resp, _ = self.rpc("resources/read", {"uri": "code-review://tree"})
        tree_content = tree_resp["result"]["contents"][0]
        self.assertEqual(tree_content["mimeType"], "application/vnd.bate.tree+json")
        tree = json.loads(tree_content["text"])
        node_map = {n["id"]: n for n in tree["nodes"]}
        self.assertIn("dir:src", node_map)
        self.assertEqual(node_map["dir:src"]["depth"], 0)
        self.assertIn("src/app.py", node_map)
        self.assertEqual(node_map["src/app.py"]["depth"], 1)

        # Reading code-review://diff BEFORE view_diff must skip untracked symlinks escaping the repo
        # (escape_link -> /etc/passwd sorts ahead of notes.txt/src/app.py in changed_paths).
        pre_diff_resp, _ = self.rpc("resources/read", {"uri": "code-review://diff"})
        pre_diff_content = pre_diff_resp["result"]["contents"][0]
        self.assertEqual(pre_diff_content["mimeType"], "application/vnd.bate.code+json")
        pre_diff_doc = json.loads(pre_diff_content["text"])
        pre_joined = "\n".join(pre_diff_doc["lines"])
        self.assertNotIn("escape_link", pre_joined)
        self.assertNotIn("root:", pre_joined)

        # Select src/app.py via view_diff and read Code surface
        sel_res = self.call_tool("view_diff", {"uri": "code-review://changes", "target": "src/app.py"})
        self.assertFalse(sel_res.get("isError", False))

        diff_resp, _ = self.rpc("resources/read", {"uri": "code-review://diff"})
        diff_content = diff_resp["result"]["contents"][0]
        self.assertEqual(diff_content["mimeType"], "application/vnd.bate.code+json")
        diff_doc = json.loads(diff_content["text"])
        self.assertEqual(diff_doc["language"], "diff")
        joined = "\n".join(diff_doc["lines"])
        self.assertIn("Check punctuation.", joined)
        self.assertIn("hello {name}!", joined)

        # 8. Clear notes
        cleared = json.loads(self.call_tool("review_note", {"action": "clear"})["content"][0]["text"])
        self.assertEqual(cleared["removed"], 1)
        self.assertEqual(cleared["remaining"], 0)
        listed_after = json.loads(self.call_tool("review_note", {"action": "list"})["content"][0]["text"])
        self.assertEqual(listed_after["count"], 0)


if __name__ == "__main__":
    unittest.main()
