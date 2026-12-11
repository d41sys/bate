"""Unit tests for workplaces/conformance.py (zero external dependencies)."""

from __future__ import annotations

import json
import os
import pathlib
import sys
import tempfile
import textwrap
import unittest
from unittest import mock

WORKPLACES_DIR = pathlib.Path(__file__).resolve().parent
if str(WORKPLACES_DIR) not in sys.path:
    sys.path.insert(0, str(WORKPLACES_DIR))

import conformance  # noqa: E402


def _write_minimal_workplace(root: pathlib.Path, manifest: dict | None = None, server_code: str | None = None) -> pathlib.Path:
    root.mkdir(parents=True, exist_ok=True)
    if manifest is None:
        manifest = {
            "name": "sample",
            "version": "1.0.0",
            "description": "A sample workplace for conformance testing.",
            "program": {"command": "python3", "args": ["server.py"]},
            "needs": {"folders": [], "hosts": [], "commands": ["python3"]},
        }
    (root / "workplace.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    if server_code is not None:
        server = root / "server.py"
        server.write_text(textwrap.dedent(server_code), encoding="utf-8")
        server.chmod(0o755)
    return root


class ConformanceTests(unittest.TestCase):
    def test_counter_workplace_passes_full_live_conformance(self) -> None:
        counter = WORKPLACES_DIR / "counter"
        res = conformance.check_workplace(counter, live=True, require_live=True)
        self.assertTrue(res.passed, res.errors)
        self.assertEqual(res.live_status, "passed")
        self.assertIsNotNone(res.pack_sha256)
        self.assertEqual(len(res.pack_sha256 or ""), 64)
        self.assertGreaterEqual(res.tools_count or 0, 1)
        self.assertIn("counter://ticks (table)", res.surfaces_checked)
        self.assertIn("counter://report (code)", res.surfaces_checked)
        self.assertEqual(conformance.main(["--require-live", str(counter)]), 0)

    def test_ghidra_workplace_passes_static_and_skips_live_without_downloads(self) -> None:
        ghidra = WORKPLACES_DIR / "ghidra"
        res = conformance.check_workplace(ghidra, live=True, require_live=False)
        self.assertTrue(res.passed, res.errors)
        self.assertTrue(res.live_status.startswith("skipped"), res.live_status)
        self.assertIsNotNone(res.pack_sha256)

        strict = conformance.check_workplace(ghidra, live=True, require_live=True)
        self.assertFalse(strict.passed)
        self.assertTrue(any("external downloads" in e for e in strict.errors), strict.errors)

    def test_bad_manifests_are_rejected(self) -> None:
        cases = [
            ("bad_name", {"name": "Bad Name"}, "`name`"),
            ("double_underscore", {"name": "bad__name"}, "`name`"),
            ("non_semver", {"version": "1.0"}, "semver"),
            ("multiline_desc", {"description": "line1\nline2"}, "`description`"),
            ("long_desc", {"description": "x" * 501}, "`description`"),
            ("abs_command", {"program": {"command": "/bin/sh", "args": []}}, "program.command"),
            ("traversal_command", {"program": {"command": "../server.py", "args": []}}, "program.command"),
            ("bad_host", {"needs": {"hosts": ["https://example.com"]}}, "needs.hosts"),
            (
                "http_download",
                {
                    "downloads": [
                        {
                            "url": "http://example.com/a.tar.gz",
                            "size": 100,
                            "sha256": "a" * 64,
                            "dest": "tools",
                            "unpack": "tar.gz",
                        }
                    ]
                },
                "https://",
            ),
            (
                "bad_sha256",
                {
                    "downloads": [
                        {
                            "url": "https://example.com/a.tar.gz",
                            "size": 100,
                            "sha256": "ABCDEF",
                            "dest": "tools",
                        }
                    ]
                },
                "sha256",
            ),
            (
                "bad_unpack",
                {
                    "downloads": [
                        {
                            "url": "https://example.com/a.rar",
                            "size": 100,
                            "sha256": "a" * 64,
                            "dest": "tools",
                            "unpack": "rar",
                        }
                    ]
                },
                "unpack",
            ),
            (
                "duplicate_dest",
                {
                    "downloads": [
                        {
                            "url": "https://example.com/a.bin",
                            "size": 10,
                            "sha256": "a" * 64,
                            "dest": "bin/a",
                        },
                        {
                            "url": "https://example.com/b.bin",
                            "size": 10,
                            "sha256": "b" * 64,
                            "dest": "bin/a",
                        },
                    ]
                },
                "used twice",
            ),
        ]
        for label, override, expected in cases:
            with self.subTest(label=label), tempfile.TemporaryDirectory() as tmp:
                base = {
                    "name": "sample",
                    "version": "1.0.0",
                    "description": "Valid description.",
                    "program": {"command": "python3", "args": ["server.py"]},
                    "needs": {"folders": [], "hosts": [], "commands": ["python3"]},
                }
                base.update(override)
                wp = _write_minimal_workplace(pathlib.Path(tmp) / "wp", manifest=base)
                res = conformance.check_workplace(wp, live=False)
                self.assertFalse(res.passed, f"{label} unexpectedly passed")
                self.assertTrue(
                    any(expected in err for err in res.errors),
                    f"{label}: expected {expected!r} in {res.errors}",
                )

    def test_symlink_inside_workplace_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            wp = _write_minimal_workplace(pathlib.Path(tmp) / "wp")
            (wp / "real.txt").write_text("hello", encoding="utf-8")
            os.symlink("real.txt", wp / "link.txt")
            res = conformance.check_workplace(wp, live=False)
            self.assertFalse(res.passed)
            self.assertTrue(any("symlink" in e for e in res.errors), res.errors)

    def test_invalid_skill_md_is_rejected(self) -> None:
        cases = [
            ("missing_front_matter", "my-skill", "# Just markdown\n", "must start"),
            ("missing_description", "my-skill", "---\nname: my-skill\n---\nBody\n", "`description`"),
            ("folder_mismatch", "my-skill", "---\nname: other-skill\ndescription: ok\n---\nBody\n", "must match folder"),
            ("oversized", "my-skill", "---\nname: my-skill\ndescription: ok\n---\n" + ("x" * 70_000), "exceeds"),
        ]
        for label, folder_name, content, expected in cases:
            with self.subTest(label=label), tempfile.TemporaryDirectory() as tmp:
                wp = _write_minimal_workplace(pathlib.Path(tmp) / "wp")
                skill_dir = wp / "skills" / folder_name
                skill_dir.mkdir(parents=True)
                (skill_dir / "SKILL.md").write_text(content, encoding="utf-8")
                res = conformance.check_workplace(wp, live=False)
                self.assertFalse(res.passed, f"{label} unexpectedly passed")
                self.assertTrue(
                    any(expected in e for e in res.errors),
                    f"{label}: expected {expected!r} in {res.errors}",
                )

    def test_invalid_role_md_is_rejected(self) -> None:
        cases = [
            ("no_closing", "---\nname: Helper\nBody\n", "no closing"),
            ("unknown_key", "---\nname: Helper\nbogus: always\n---\nBody\n", "unknown role"),
            ("apple_change_always", "---\nname: Helper\napple_change: always\n---\nBody\n", "apple_change"),
            ("oversized", "---\nname: Helper\n---\n" + ("x" * 70_000), "exceeds"),
        ]
        for label, content, expected in cases:
            with self.subTest(label=label), tempfile.TemporaryDirectory() as tmp:
                wp = _write_minimal_workplace(pathlib.Path(tmp) / "wp")
                roles_dir = wp / "roles"
                roles_dir.mkdir()
                (roles_dir / "helper.md").write_text(content, encoding="utf-8")
                res = conformance.check_workplace(wp, live=False)
                self.assertFalse(res.passed, f"{label} unexpectedly passed")
                self.assertTrue(
                    any(expected in e for e in res.errors),
                    f"{label}: expected {expected!r} in {res.errors}",
                )

    def test_live_bad_surface_response_is_rejected(self) -> None:
        bad_server = """
        import json, os, socketserver, sys, threading
        from http.server import BaseHTTPRequestHandler

        sock = os.environ["BATE_MCP_SOCKET"]

        def answer(body):
            method = body.get("method")
            if method == "initialize":
                return {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {"tools": {}, "resources": {}},
                    "serverInfo": {"name": "bad-surface", "version": "1.0.0"},
                }
            if method == "tools/list":
                return {"tools": []}
            if method == "resources/list":
                return {
                    "resources": [
                        {"uri": "bad://t", "name": "Bad Table", "mimeType": "application/vnd.bate.table+json"}
                    ]
                }
            if method == "resources/read":
                return {
                    "contents": [
                        {
                            "uri": "bad://t",
                            "mimeType": "application/vnd.bate.table+json",
                            "text": json.dumps({"columns": ["A"]}),
                        }
                    ]
                }
            return {}

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def log_message(self, *args):
                pass
            def address_string(self):
                return "unix"
            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["content-length"])))
                if "id" not in body:
                    self.send_response(202)
                    self.send_header("content-length", "0")
                    self.end_headers()
                    return
                out = json.dumps({"jsonrpc": "2.0", "id": body["id"], "result": answer(body)}).encode()
                self.send_response(200)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(out)))
                self.end_headers()
                self.wfile.write(out)

        class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
            daemon_threads = True

        threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
        Server(sock, Handler).serve_forever()
        """
        with tempfile.TemporaryDirectory() as tmp:
            wp = _write_minimal_workplace(pathlib.Path(tmp) / "wp", server_code=bad_server)
            res = conformance.check_workplace(wp, live=True, require_live=True)
            self.assertFalse(res.passed)
            self.assertTrue(any("missing list `rows`" in e for e in res.errors), res.errors)

    def test_live_checks_only_supported_surfaces(self) -> None:
        good_server = """
        import json, os, socketserver, sys, threading
        from http.server import BaseHTTPRequestHandler

        sock = os.environ["BATE_MCP_SOCKET"]

        def answer(body):
            method = body.get("method")
            params = body.get("params") or {}
            if method == "initialize":
                return {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {"tools": {}, "resources": {}},
                    "serverInfo": {"name": "multi-surface", "version": "1.0.0"},
                }
            if method == "tools/list":
                return {"tools": [{"name": "ping", "inputSchema": {"type": "object"}}]}
            if method == "resources/list":
                return {
                    "resources": [
                        {"uri": "s://tree", "name": "Tree", "mimeType": "application/vnd.bate.tree+json"},
                        {"uri": "s://notice", "name": "Notice", "mimeType": "application/vnd.bate.notice+json"},
                        {"uri": "s://frame", "name": "Frame", "mimeType": "application/vnd.bate.frame+json"},
                    ]
                }
            if method == "resources/read" and params["uri"] == "s://tree":
                return {"contents": [{
                    "uri": "s://tree",
                    "mimeType": "application/vnd.bate.tree+json",
                    "text": json.dumps({"nodes": [{"id": "n1", "label": "Root", "depth": 0}]}),
                }]}
            return {}

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def log_message(self, *args):
                pass
            def address_string(self):
                return "unix"
            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["content-length"])))
                if "id" not in body:
                    self.send_response(202)
                    self.send_header("content-length", "0")
                    self.end_headers()
                    return
                out = json.dumps({"jsonrpc": "2.0", "id": body["id"], "result": answer(body)}).encode()
                self.send_response(200)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(out)))
                self.end_headers()
                self.wfile.write(out)

        class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
            daemon_threads = True

        threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
        Server(sock, Handler).serve_forever()
        """
        with tempfile.TemporaryDirectory() as tmp:
            wp = _write_minimal_workplace(pathlib.Path(tmp) / "wp", server_code=good_server)
            res = conformance.check_workplace(wp, live=True, require_live=True)
            self.assertTrue(res.passed, res.errors)
            self.assertEqual(res.surfaces_checked, ["s://tree (tree)"])

    def test_live_reports_crash_when_program_requires_project_alias(self) -> None:
        for name in ("BATE_PROJECT_SOCKET", "BATE_PROJECT_FOLDER", "BATE_PROJECT_STATE"):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as tmp, mock.patch.dict(os.environ):
                os.environ.pop(name, None)
                wp = _write_minimal_workplace(
                    pathlib.Path(tmp) / "wp", server_code=f"import os\nos.environ[{name!r}]\n"
                )
                res = conformance.check_workplace(wp, live=True, require_live=True)
                self.assertFalse(res.passed)
                self.assertTrue(any(f"KeyError: {name!r}" in err for err in res.errors), res.errors)


if __name__ == "__main__":
    unittest.main()
