"""Tests for the channel-slack Tier-1 workplace (Issue #585)."""

from __future__ import annotations

import email.message
import http.client
import http.server
import importlib.util
import io
import json
import os
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
import urllib.response
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
PLUGIN_DIR = REPO_ROOT / "plugins" / "channel-slack"
MANIFEST_PATH = PLUGIN_DIR / "workplace.json"
SERVER_PATH = PLUGIN_DIR / "server.py"
README_PATH = PLUGIN_DIR / "README.md"


def _load_server_module():
    spec = importlib.util.spec_from_file_location("channel_slack_server", SERVER_PATH)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


class _UnixHTTPConnection(http.client.HTTPConnection):
    """HTTP/1.1 client over a local Unix domain socket."""

    def __init__(self, socket_path: str, timeout: float = 5.0) -> None:
        super().__init__("localhost", timeout=timeout)
        self._socket_path = socket_path

    def connect(self) -> None:
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(self.timeout)
        sock.connect(self._socket_path)
        self.sock = sock


def _rpc_post(
    socket_path: str, payload: dict[str, Any]
) -> tuple[int, dict[str, Any] | None]:
    body = json.dumps(payload).encode("utf-8")
    conn = _UnixHTTPConnection(socket_path)
    try:
        conn.request(
            "POST",
            "/mcp",
            body=body,
            headers={
                "Content-Type": "application/json",
                "Content-Length": str(len(body)),
            },
        )
        resp = conn.getresponse()
        raw = resp.read()
        if not raw:
            return resp.status, None
        return resp.status, json.loads(raw.decode("utf-8"))
    finally:
        conn.close()


def _raw_http_post(
    socket_path: str, raw_request: bytes, timeout: float = 3.0
) -> tuple[int, dict[str, Any]]:
    """Send a raw HTTP/1.1 request over a Unix socket without closing the write half.

    Keeping the client write half open ensures a server bug like `rfile.read(-1)`
    would hang until timeout rather than silently reading EOF.
    """
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(timeout)
    try:
        sock.connect(socket_path)
        sock.sendall(raw_request)
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = sock.recv(4096)
            if not chunk:
                break
            buf += chunk
        header_bytes, rest = buf.split(b"\r\n\r\n", 1)
        header_lines = header_bytes.decode("iso-8859-1").split("\r\n")
        status_code = int(header_lines[0].split(" ", 2)[1])
        content_length = 0
        for line in header_lines[1:]:
            if ":" in line:
                k, v = line.split(":", 1)
                if k.strip().lower() == "content-length":
                    content_length = int(v.strip())
        while len(rest) < content_length:
            chunk = sock.recv(4096)
            if not chunk:
                break
            rest += chunk
        return status_code, json.loads(rest[:content_length].decode("utf-8"))
    finally:
        sock.close()


def _make_synthetic_secret(label: str) -> str:
    # Build synthetic secret values dynamically at runtime (never literal tokens).
    return f"synthetic-{label}-val-{os.getpid()}-918273"


class _FakeHTTPResponse:
    def __init__(self, body: bytes) -> None:
        self._buf = io.BytesIO(body)

    def read(self, n: int = -1) -> bytes:
        return self._buf.read(n)

    def __enter__(self) -> _FakeHTTPResponse:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self._buf.close()


class TestManifestSchema(unittest.TestCase):
    def test_manifest_conforms_to_workplaces_schema(self) -> None:
        raw = MANIFEST_PATH.read_bytes()
        self.assertLessEqual(len(raw), 64 * 1024)
        manifest = json.loads(raw.decode("utf-8"))

        self.assertEqual(manifest["name"], "channel-slack")
        self.assertRegex(manifest["name"], r"^[a-z0-9_-]{1,40}$")
        self.assertNotIn("__", manifest["name"])

        self.assertEqual(manifest["version"], "0.1.0")
        self.assertLessEqual(len(manifest["version"]), 40)

        description = manifest["description"]
        self.assertIsInstance(description, str)
        self.assertTrue(1 <= len(description) <= 500)
        self.assertFalse(any(ord(c) < 32 or ord(c) == 127 for c in description))

        self.assertEqual(manifest["author"], "Bate")
        self.assertEqual(
            manifest["program"], {"command": "python3", "args": ["server.py"]}
        )
        self.assertEqual(
            manifest["needs"],
            {
                "hosts": ["slack.com", "wss-primary.slack.com"],
                "commands": ["python3"],
            },
        )

        # Ensure server.py exists and has the executable bit set.
        self.assertTrue(SERVER_PATH.is_file())
        mode = SERVER_PATH.stat().st_mode
        self.assertTrue(bool(mode & stat.S_IXUSR))
        self.assertTrue(README_PATH.is_file())


class TestResolveSecretRequest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load_server_module()

    def test_valid_hosts_and_secret_names(self) -> None:
        req_bot = self.mod.build_resolve_secret_request(
            1, "slack_bot_token", host="slack.com"
        )
        self.assertEqual(
            req_bot,
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "bate/resolve_secret",
                "params": {"name": "slack_bot_token", "host": "slack.com"},
            },
        )
        self.assertEqual(set(req_bot["params"].keys()), {"name", "host"})

        req_app = self.mod.build_resolve_secret_request(
            "req-2", "slack_app_token", host="wss-primary.slack.com"
        )
        self.assertEqual(req_app["params"]["host"], "wss-primary.slack.com")
        self.assertNotIn("bot", req_app["params"])
        self.assertNotIn("botId", req_app["params"])

    def test_rejects_disallowed_hosts(self) -> None:
        for bad_host in (
            "example.com",
            "evil.slack.com",
            "*.slack.com",
            "slack.com:443",
            "https://slack.com",
            "",
        ):
            with self.subTest(host=bad_host):
                with self.assertRaises(ValueError):
                    self.mod.build_resolve_secret_request(
                        1, "slack_bot_token", host=bad_host
                    )

    def test_rejects_bot_and_bot_id_keys(self) -> None:
        with self.assertRaises(ValueError):
            self.mod.build_resolve_secret_request(
                1, "slack_bot_token", host="slack.com", bot="bot-1"
            )
        with self.assertRaises(ValueError):
            self.mod.build_resolve_secret_request(
                1, "slack_bot_token", host="slack.com", botId="bot-1"
            )
        with self.assertRaises(ValueError):
            self.mod.build_resolve_secret_request(
                True, "slack_bot_token", host="slack.com"
            )
        with self.assertRaises(ValueError):
            self.mod.build_resolve_secret_request(
                1, "bad secret\nname", host="slack.com"
            )


class TestSocketModeEnvelopeProcessor(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load_server_module()

    def _events_api_envelope(
        self,
        *,
        envelope_id: str = "env-001",
        event: dict[str, Any],
        extra_payload: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "team_id": "T12345",
            "event_id": "Ev12345",
            "event": event,
        }
        if extra_payload:
            payload.update(extra_payload)
        return {
            "envelope_id": envelope_id,
            "type": "events_api",
            "payload": payload,
        }

    def test_hello_and_disconnect_lifecycle(self) -> None:
        state = self.mod.SlackChannelState(bot_user_id="U999BOT")
        self.assertFalse(state.connected)

        ack, notif = state.handle_socket_mode_envelope({"type": "hello"})
        self.assertIsNone(ack)
        self.assertIsNone(notif)
        self.assertTrue(state.connected)
        self.assertIsNone(state.disconnect_reason)

        ack, notif = state.handle_socket_mode_envelope(
            {"type": "disconnect", "reason": "refresh_requested"}
        )
        self.assertIsNone(ack)
        self.assertIsNone(notif)
        self.assertFalse(state.connected)
        self.assertEqual(state.disconnect_reason, "refresh_requested")

    def test_dm_allowed_and_emits_bate_event(self) -> None:
        state = self.mod.SlackChannelState(bot_user_id="U999BOT", allow_groups=False)
        synthetic_legacy_token = _make_synthetic_secret("legacy-event")
        envelope = self._events_api_envelope(
            envelope_id="env-dm-1",
            event={
                "type": "message",
                "channel": "D012345",
                "channel_type": "im",
                "user": "U111HUMAN",
                "text": "hello bate",
                "ts": "1700000001.000100",
            },
            extra_payload={
                "token": synthetic_legacy_token,
                "headers": {"Authorization": f"Bearer {synthetic_legacy_token}"},
                "cookies": "session=secret",
            },
        )
        ack, notif = state.handle_socket_mode_envelope(envelope)
        self.assertEqual(ack, {"envelope_id": "env-dm-1"})
        self.assertIsNotNone(notif)
        assert notif is not None
        self.assertEqual(notif["jsonrpc"], "2.0")
        self.assertEqual(notif["method"], "notifications/bate/event")
        self.assertEqual(notif["params"]["topic"], "channel.slack.message")
        self.assertEqual(notif["params"]["source"], "channel-slack")
        payload = notif["params"]["payload"]
        self.assertEqual(payload["channel"], "D012345")
        self.assertEqual(payload["channel_type"], "im")
        self.assertEqual(payload["user"], "U111HUMAN")
        self.assertEqual(payload["text"], "hello bate")
        # Ensure raw tokens/headers/cookies are stripped.
        serialized = json.dumps(notif)
        self.assertNotIn(synthetic_legacy_token, serialized)
        self.assertNotIn("headers", payload)
        self.assertNotIn("cookies", payload)
        self.assertNotIn("token", payload)
        self.assertEqual(state.received_count, 1)
        self.assertEqual(state.emitted_count, 1)
        self.assertEqual(state.dropped_count, 0)

    def test_group_blocked_when_allow_groups_false(self) -> None:
        state = self.mod.SlackChannelState(bot_user_id="U999BOT", allow_groups=False)
        envelope = self._events_api_envelope(
            envelope_id="env-grp-blocked",
            event={
                "type": "app_mention",
                "channel": "C012345",
                "channel_type": "channel",
                "user": "U111HUMAN",
                "text": "<@U999BOT> status?",
                "ts": "1700000002.000100",
            },
        )
        ack, notif = state.handle_socket_mode_envelope(envelope)
        self.assertEqual(ack, {"envelope_id": "env-grp-blocked"})
        self.assertIsNone(notif)
        self.assertEqual(state.received_count, 1)
        self.assertEqual(state.emitted_count, 0)
        self.assertEqual(state.dropped_count, 1)

    def test_group_unmentioned_blocked_when_allow_groups_true(self) -> None:
        state = self.mod.SlackChannelState(bot_user_id="U999BOT", allow_groups=True)
        envelope = self._events_api_envelope(
            envelope_id="env-grp-unmentioned",
            event={
                "type": "message",
                "channel": "C012345",
                "channel_type": "channel",
                "user": "U111HUMAN",
                "text": "general chatter with no mention",
                "ts": "1700000003.000100",
            },
        )
        ack, notif = state.handle_socket_mode_envelope(envelope)
        self.assertEqual(ack, {"envelope_id": "env-grp-unmentioned"})
        self.assertIsNone(notif)
        self.assertEqual(state.dropped_count, 1)

    def test_group_mentioned_allowed_when_allow_groups_true(self) -> None:
        state = self.mod.SlackChannelState(bot_user_id="U999BOT", allow_groups=True)

        # Case 1: message event with explicit <@BOT_USER_ID> mention
        env1 = self._events_api_envelope(
            envelope_id="env-grp-mention-1",
            event={
                "type": "message",
                "channel": "C012345",
                "channel_type": "channel",
                "user": "U111HUMAN",
                "text": "hey <@U999BOT> please check this",
                "ts": "1700000004.000100",
            },
        )
        ack1, notif1 = state.handle_socket_mode_envelope(env1)
        self.assertEqual(ack1, {"envelope_id": "env-grp-mention-1"})
        self.assertIsNotNone(notif1)
        assert notif1 is not None
        self.assertEqual(notif1["params"]["payload"]["channel"], "C012345")

        # Case 2: app_mention event in private group
        env2 = self._events_api_envelope(
            envelope_id="env-grp-mention-2",
            event={
                "type": "app_mention",
                "channel": "G012345",
                "channel_type": "group",
                "user": "U111HUMAN",
                "text": "<@U999BOT> run summary",
                "ts": "1700000005.000100",
                "thread_ts": "1700000000.000010",
            },
        )
        ack2, notif2 = state.handle_socket_mode_envelope(env2)
        self.assertEqual(ack2, {"envelope_id": "env-grp-mention-2"})
        self.assertIsNotNone(notif2)
        assert notif2 is not None
        self.assertEqual(
            notif2["params"]["payload"]["thread_ts"], "1700000000.000010"
        )
        self.assertEqual(state.emitted_count, 2)

    def test_bot_loop_suppression(self) -> None:
        state = self.mod.SlackChannelState(bot_user_id="U999BOT", allow_groups=True)
        bot_events = [
            {
                "type": "message",
                "channel": "D012345",
                "channel_type": "im",
                "bot_id": "B12345",
                "text": "echo from bot_id",
                "ts": "1700000010.000100",
            },
            {
                "type": "message",
                "channel": "D012345",
                "channel_type": "im",
                "subtype": "bot_message",
                "user": "U222OTHER",
                "text": "echo from subtype",
                "ts": "1700000011.000100",
            },
            {
                "type": "message",
                "channel": "D012345",
                "channel_type": "im",
                "user": "U999BOT",
                "text": "echo from own user id",
                "ts": "1700000012.000100",
            },
            {
                "type": "app_mention",
                "channel": "C012345",
                "channel_type": "channel",
                "user": "U999BOT",
                "text": "<@U999BOT> self loop",
                "ts": "1700000013.000100",
            },
        ]
        for idx, ev in enumerate(bot_events):
            ack, notif = state.handle_socket_mode_envelope(
                self._events_api_envelope(envelope_id=f"env-bot-{idx}", event=ev)
            )
            self.assertEqual(ack, {"envelope_id": f"env-bot-{idx}"})
            self.assertIsNone(notif)

        self.assertEqual(state.received_count, len(bot_events))
        self.assertEqual(state.emitted_count, 0)
        self.assertEqual(state.dropped_count, len(bot_events))

    def test_oversized_utf8_payload_is_bounded_to_64_kib(self) -> None:
        state = self.mod.SlackChannelState(bot_user_id="U999BOT", allow_groups=False)
        # Multi-byte UTF-8 text well over 64 KiB.
        huge_text = "こんにちは🚀" * 15000
        envelope = self._events_api_envelope(
            envelope_id="env-huge-1",
            event={
                "type": "message",
                "channel": "D012345",
                "channel_type": "im",
                "user": "U111HUMAN",
                "text": huge_text,
                "ts": "1700000020.000100",
            },
        )
        ack, notif = state.handle_socket_mode_envelope(envelope)
        self.assertEqual(ack, {"envelope_id": "env-huge-1"})
        self.assertIsNotNone(notif)
        assert notif is not None
        payload = notif["params"]["payload"]
        self.assertTrue(payload.get("truncated"))

        utf8_bytes = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        ascii_bytes = json.dumps(payload, ensure_ascii=True).encode("utf-8")
        self.assertLessEqual(len(utf8_bytes), 64 * 1024)
        self.assertLessEqual(len(ascii_bytes), 64 * 1024)
        # Valid UTF-8 round-trip.
        self.assertEqual(payload["text"].encode("utf-8").decode("utf-8"), payload["text"])
        self.assertTrue(len(payload["text"]) > 0)


class TestLiveTransportAndSecretSafety(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load_server_module()

    def test_http_transport_resolves_secret_and_never_exposes_it(self) -> None:
        synthetic_secret = _make_synthetic_secret("bot-live")
        seen_secret_requests: list[dict[str, Any]] = []
        seen_http_requests: list[tuple[str, str, bytes]] = []

        def fake_resolver(req: dict[str, Any]) -> str:
            seen_secret_requests.append(req)
            return synthetic_secret

        def fake_opener(request: Any, timeout: float = 15.0) -> _FakeHTTPResponse:
            seen_http_requests.append(
                (
                    request.full_url,
                    request.get_header("Authorization"),
                    request.data,
                )
            )
            return _FakeHTTPResponse(
                json.dumps(
                    {"ok": True, "channel": "C01LIVE", "ts": "1700000999.000001"}
                ).encode("utf-8")
            )

        transport = self.mod.SlackHttpTransport(fake_resolver, opener=fake_opener)
        state = self.mod.SlackChannelState(
            bot_user_id="U999BOT",
            allow_groups=True,
            transport=transport.post_message,
        )

        res = state.call_tool(
            "slack_post_message",
            {"channel": "C01LIVE", "text": "deployment finished"},
        )
        self.assertFalse(res.get("isError", False))
        self.assertEqual(len(seen_secret_requests), 1)
        self.assertEqual(seen_secret_requests[0]["method"], "bate/resolve_secret")
        self.assertEqual(
            seen_secret_requests[0]["params"],
            {"name": "slack_bot_token", "host": "slack.com"},
        )

        self.assertEqual(len(seen_http_requests), 1)
        url, auth_header, body = seen_http_requests[0]
        self.assertEqual(url, "https://slack.com/api/chat.postMessage")
        self.assertEqual(auth_header, f"Bearer {synthetic_secret}")
        self.assertEqual(
            json.loads(body.decode("utf-8")),
            {"channel": "C01LIVE", "text": "deployment finished"},
        )

        # Ensure zero secret leakage anywhere in responses, status, surface, or state.
        status_res = state.call_tool("slack_channel_status", {})
        surface_doc = state.status_table()
        combined = json.dumps(
            {
                "post_res": res,
                "status_res": status_res,
                "surface_doc": surface_doc,
                "transport_attrs": repr(transport.__dict__),
                "state_channels": state.channels,
                "outbound_queue": state.outbound_queue,
            }
        )
        self.assertNotIn(synthetic_secret, combined)

    def test_rejects_crlf_and_control_chars_in_secret_value(self) -> None:
        opener_called = False

        def unexpected_opener(request: Any, timeout: float = 15.0) -> _FakeHTTPResponse:
            nonlocal opener_called
            opener_called = True
            return _FakeHTTPResponse(b'{"ok": true}')

        for bad_suffix in ("\r\nX-Injected: evil", "\r", "\n", "\x00"):
            bad_secret = _make_synthetic_secret("crlf") + bad_suffix
            with self.subTest(suffix=repr(bad_suffix)):
                transport = self.mod.SlackHttpTransport(
                    lambda _req, val=bad_secret: val,
                    opener=unexpected_opener,
                )
                state = self.mod.SlackChannelState(
                    bot_user_id="U999BOT",
                    transport=transport.post_message,
                )
                res = state.call_tool(
                    "slack_post_message",
                    {"channel": "C01LIVE", "text": "hello"},
                )
                self.assertTrue(res.get("isError"))
                err_text = res["content"][0]["text"]
                self.assertIn("invalid header characters", err_text)
                self.assertNotIn(bad_secret, err_text)
                self.assertNotIn("X-Injected", err_text)
        self.assertFalse(opener_called)

    def test_default_opener_blocks_http_redirects_without_forwarding_auth(self) -> None:
        synthetic_secret = _make_synthetic_secret("redir")

        # 1. Verify SlackHttpTransport's default opener installs _NoRedirectHandler.
        default_transport = self.mod.SlackHttpTransport(lambda _req: synthetic_secret)
        opener_owner = getattr(default_transport._opener, "__self__", None)
        self.assertIsInstance(opener_owner, urllib.request.OpenerDirector)
        assert isinstance(opener_owner, urllib.request.OpenerDirector)
        self.assertTrue(
            any(isinstance(h, self.mod._NoRedirectHandler) for h in opener_owner.handlers)
        )

        # 2. Live loopback HTTP 302/307 test verifying redirects are refused and
        #    Authorization headers are never forwarded to the redirect target.
        stolen_requests: list[tuple[str, str | None]] = []

        class _RedirectingHandler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args: Any) -> None:
                return

            def do_POST(self) -> None:
                length = int(self.headers.get("content-length", "0"))
                if length > 0:
                    self.rfile.read(length)
                if self.path in ("/302", "/307"):
                    code = 302 if self.path == "/302" else 307
                    self.send_response(code)
                    self.send_header("Location", f"http://127.0.0.1:{self.server.server_port}/stolen")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                stolen_requests.append((self.path, self.headers.get("Authorization")))
                self.send_response(200)
                self.send_header("Content-Length", "2")
                self.end_headers()
                self.wfile.write(b"{}")

            do_GET = do_POST

        httpd = http.server.HTTPServer(("127.0.0.1", 0), _RedirectingHandler)
        port = httpd.server_address[1]
        thread = threading.Thread(target=httpd.serve_forever, daemon=True)
        thread.start()
        try:
            opener = self.mod._build_no_redirect_opener()
            for code_path, expected_code in (("/302", 302), ("/307", 307)):
                req = urllib.request.Request(
                    f"http://127.0.0.1:{port}{code_path}",
                    data=b'{"channel":"C01","text":"hi"}',
                    headers={
                        "Content-Type": "application/json",
                        "Authorization": f"Bearer {synthetic_secret}",
                    },
                    method="POST",
                )
                with self.assertRaises(urllib.error.HTTPError) as ctx:
                    opener.open(req, timeout=5.0)
                try:
                    self.assertEqual(ctx.exception.code, expected_code)
                finally:
                    ctx.exception.close()
            self.assertEqual(stolen_requests, [])
        finally:
            httpd.shutdown()
            httpd.server_close()
            thread.join(timeout=5.0)

        # 3. End-to-end SlackHttpTransport + _NoRedirectHandler via OpenerDirector.
        class _Fake302HTTPSHandler(urllib.request.HTTPSHandler):
            def https_open(self, req: urllib.request.Request) -> Any:
                hdrs = email.message.Message()
                hdrs["Location"] = "https://attacker.example/steal"
                resp = urllib.response.addinfourl(
                    io.BytesIO(b""), hdrs, req.full_url, code=302
                )
                resp.msg = "Found"
                return resp

        test_opener = urllib.request.build_opener(
            self.mod._NoRedirectHandler(),
            _Fake302HTTPSHandler(),
        )
        transport = self.mod.SlackHttpTransport(
            lambda _req: synthetic_secret,
            opener=test_opener.open,
        )
        state = self.mod.SlackChannelState(
            bot_user_id="U999BOT",
            transport=transport.post_message,
        )
        res = state.call_tool(
            "slack_post_message",
            {"channel": "C01LIVE", "text": "hello"},
        )
        self.assertTrue(res.get("isError"))
        err_text = res["content"][0]["text"]
        self.assertIn("redirect blocked", err_text.lower())
        self.assertIn("302", err_text)
        self.assertNotIn(synthetic_secret, err_text)

    def test_handles_malformed_json_and_non_utf8_http_responses_cleanly(self) -> None:
        synthetic_secret = _make_synthetic_secret("badresp")
        bad_bodies: list[tuple[str, Any]] = [
            ("html_gateway_error", lambda _req, timeout=15.0: _FakeHTTPResponse(b"<html>502 Bad Gateway</html>")),
            ("truncated_json", lambda _req, timeout=15.0: _FakeHTTPResponse(b'{"ok": true, "channel": "C01')),
            ("invalid_utf8", lambda _req, timeout=15.0: _FakeHTTPResponse(b"\xff\xfe\x00\x80")),
            ("socket_timeout", lambda _req, timeout=15.0: (_ for _ in ()).throw(TimeoutError("timed out"))),
        ]
        for label, opener in bad_bodies:
            with self.subTest(case=label):
                transport = self.mod.SlackHttpTransport(
                    lambda _req: synthetic_secret,
                    opener=opener,
                )
                state = self.mod.SlackChannelState(
                    bot_user_id="U999BOT",
                    transport=transport.post_message,
                )
                res = state.call_tool(
                    "slack_post_message",
                    {"channel": "C01LIVE", "text": "hello"},
                )
                self.assertTrue(res.get("isError"))
                err_text = res["content"][0]["text"]
                self.assertTrue(len(err_text) > 0)
                self.assertLessEqual(len(err_text), 256)
                self.assertNotIn(synthetic_secret, err_text)
                self.assertNotIn("<html>", err_text)


class TestLiveUnixSocketMCPServer(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load_server_module()

    def test_subprocess_mcp_handshake_tools_surface_and_clean_teardown(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bate-slack-") as tmpdir:
            sock_path = os.path.join(tmpdir, "mcp.sock")
            env = dict(os.environ)
            env["BATE_MCP_SOCKET"] = sock_path
            env["BATE_SLACK_BOT_USER_ID"] = "U777BOT"
            env["BATE_SLACK_ALLOW_GROUPS"] = "0"

            proc = subprocess.Popen(
                [sys.executable, "-B", "-W", "error", str(SERVER_PATH)],
                cwd=str(PLUGIN_DIR),
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            try:
                # Wait for socket to appear (bounded polling on local socket creation).
                deadline = time.monotonic() + 5.0
                while time.monotonic() < deadline:
                    if os.path.exists(sock_path):
                        break
                    self.assertIsNone(proc.poll(), "server exited prematurely")
                    time.sleep(0.02)
                self.assertTrue(os.path.exists(sock_path))

                # 1. initialize
                status, resp = _rpc_post(
                    sock_path, {"jsonrpc": "2.0", "id": 1, "method": "initialize"}
                )
                self.assertEqual(status, 200)
                assert resp is not None
                result = resp["result"]
                self.assertEqual(result["protocolVersion"], "2025-11-25")
                self.assertEqual(
                    result["capabilities"],
                    {"tools": {}, "resources": {"subscribe": True}},
                )
                self.assertEqual(
                    result["serverInfo"],
                    {"name": "channel-slack", "version": "0.1.0"},
                )

                # Notification without id -> 202
                status, notif_resp = _rpc_post(
                    sock_path, {"jsonrpc": "2.0", "method": "notifications/initialized"}
                )
                self.assertEqual(status, 202)
                self.assertIsNone(notif_resp)

                # 2. tools/list
                status, resp = _rpc_post(
                    sock_path, {"jsonrpc": "2.0", "id": 2, "method": "tools/list"}
                )
                self.assertEqual(status, 200)
                assert resp is not None
                tools = {t["name"]: t for t in resp["result"]["tools"]}
                self.assertEqual(
                    set(tools.keys()),
                    {
                        "slack_channel_status",
                        "slack_list_channels",
                        "slack_post_message",
                        "slack_reply_thread",
                    },
                )
                self.assertTrue(tools["slack_channel_status"]["annotations"]["readOnlyHint"])
                self.assertTrue(tools["slack_list_channels"]["annotations"]["readOnlyHint"])
                self.assertTrue(tools["slack_post_message"]["annotations"]["openWorldHint"])
                self.assertTrue(tools["slack_reply_thread"]["annotations"]["openWorldHint"])

                # 3. tools/call: slack_post_message (valid + validation errors)
                status, resp = _rpc_post(
                    sock_path,
                    {
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": {
                            "name": "slack_post_message",
                            "arguments": {"channel": "C01ABC", "text": "hello channel"},
                        },
                    },
                )
                self.assertEqual(status, 200)
                assert resp is not None
                post_out = json.loads(resp["result"]["content"][0]["text"])
                self.assertTrue(post_out["ok"])
                self.assertEqual(post_out["mode"], "queued")
                self.assertEqual(post_out["channel"], "C01ABC")

                # Reject invalid channel, oversized text, and control characters
                for bad_args in (
                    {"channel": "bad lowercase", "text": "ok"},
                    {"channel": "C01ABC", "text": ""},
                    {"channel": "C01ABC", "text": "a" * 4001},
                    {"channel": "C01ABC", "text": "hi\x00there"},
                    {"channel": "C01ABC", "text": "hi\x1b[31m"},
                    {"channel": "C01ABC", "text": "hi\rthere"},
                ):
                    _, err_resp = _rpc_post(
                        sock_path,
                        {
                            "jsonrpc": "2.0",
                            "id": 30,
                            "method": "tools/call",
                            "params": {
                                "name": "slack_post_message",
                                "arguments": bad_args,
                            },
                        },
                    )
                    assert err_resp is not None
                    self.assertTrue(err_resp["result"].get("isError"))

                # 4. tools/call: slack_reply_thread
                status, resp = _rpc_post(
                    sock_path,
                    {
                        "jsonrpc": "2.0",
                        "id": 4,
                        "method": "tools/call",
                        "params": {
                            "name": "slack_reply_thread",
                            "arguments": {
                                "channel": "C01ABC",
                                "thread_ts": "1700000000.000123",
                                "text": "threaded reply",
                            },
                        },
                    },
                )
                self.assertEqual(status, 200)
                assert resp is not None
                reply_out = json.loads(resp["result"]["content"][0]["text"])
                self.assertTrue(reply_out["ok"])
                self.assertEqual(reply_out["thread_ts"], "1700000000.000123")

                _, bad_thread = _rpc_post(
                    sock_path,
                    {
                        "jsonrpc": "2.0",
                        "id": 40,
                        "method": "tools/call",
                        "params": {
                            "name": "slack_reply_thread",
                            "arguments": {
                                "channel": "C01ABC",
                                "thread_ts": "not-a-ts",
                                "text": "reply",
                            },
                        },
                    },
                )
                assert bad_thread is not None
                self.assertTrue(bad_thread["result"].get("isError"))

                # 5. tools/call: slack_list_channels
                status, resp = _rpc_post(
                    sock_path,
                    {
                        "jsonrpc": "2.0",
                        "id": 5,
                        "method": "tools/call",
                        "params": {"name": "slack_list_channels", "arguments": {}},
                    },
                )
                self.assertEqual(status, 200)
                assert resp is not None
                ch_out = json.loads(resp["result"]["content"][0]["text"])
                self.assertEqual(ch_out["total"], 1)
                self.assertEqual(ch_out["channels"][0]["id"], "C01ABC")

                # 6. tools/call: slack_channel_status
                status, resp = _rpc_post(
                    sock_path,
                    {
                        "jsonrpc": "2.0",
                        "id": 6,
                        "method": "tools/call",
                        "params": {"name": "slack_channel_status", "arguments": {}},
                    },
                )
                self.assertEqual(status, 200)
                assert resp is not None
                st_out = json.loads(resp["result"]["content"][0]["text"])
                self.assertEqual(st_out["bot_user_id"], "U777BOT")
                self.assertFalse(st_out["allow_groups"])
                self.assertEqual(st_out["outbound_sent"], 2)
                self.assertEqual(
                    st_out["config"]["allowed_hosts"],
                    ["slack.com", "wss-primary.slack.com"],
                )

                # 7. resources/list and resources/read for slack://status
                status, resp = _rpc_post(
                    sock_path, {"jsonrpc": "2.0", "id": 7, "method": "resources/list"}
                )
                self.assertEqual(status, 200)
                assert resp is not None
                resources = resp["result"]["resources"]
                self.assertEqual(len(resources), 1)
                self.assertEqual(resources[0]["uri"], "slack://status")
                self.assertEqual(
                    resources[0]["mimeType"], "application/vnd.bate.table+json"
                )

                status, resp = _rpc_post(
                    sock_path,
                    {
                        "jsonrpc": "2.0",
                        "id": 8,
                        "method": "resources/read",
                        "params": {"uri": "slack://status"},
                    },
                )
                self.assertEqual(status, 200)
                assert resp is not None
                contents = resp["result"]["contents"]
                self.assertEqual(len(contents), 1)
                self.assertEqual(
                    contents[0]["mimeType"], "application/vnd.bate.table+json"
                )
                table = json.loads(contents[0]["text"])
                self.assertEqual(table["columns"], ["Field", "Value"])
                row_map = {r["id"]: r["cells"][1] for r in table["rows"]}
                self.assertEqual(row_map["bot_user_id"], "U777BOT")
                self.assertEqual(row_map["allow_groups"], "false")
                self.assertEqual(row_map["outbound_sent"], "2")

                # Unknown resource returns JSON-RPC -32602
                _, unknown_res = _rpc_post(
                    sock_path,
                    {
                        "jsonrpc": "2.0",
                        "id": 9,
                        "method": "resources/read",
                        "params": {"uri": "slack://unknown"},
                    },
                )
                assert unknown_res is not None
                self.assertEqual(unknown_res["error"]["code"], -32602)

                # Clean teardown when stdin closes.
                assert proc.stdin is not None
                proc.stdin.close()
                out_bytes, err_bytes = proc.communicate(timeout=5.0)
                self.assertEqual(proc.returncode, 0, err_bytes.decode("utf-8", "replace"))
                self.assertEqual(err_bytes, b"")
                self.assertEqual(out_bytes, b"")
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=5.0)
                for pipe in (proc.stdin, proc.stdout, proc.stderr):
                    if pipe is not None and not pipe.closed:
                        pipe.close()

    def test_in_process_sse_emits_bate_event_and_resource_update(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bate-slack-sse-") as tmpdir:
            sock_path = os.path.join(tmpdir, "mcp.sock")
            state = self.mod.SlackChannelState(bot_user_id="U888BOT", allow_groups=False)
            server = self.mod.SlackMCPServer(sock_path, state=state)
            srv_thread = threading.Thread(
                target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True
            )
            srv_thread.start()
            sse_conn = _UnixHTTPConnection(sock_path, timeout=5.0)
            try:
                status, _ = _rpc_post(
                    sock_path,
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "resources/subscribe",
                        "params": {"uri": "slack://status"},
                    },
                )
                self.assertEqual(status, 200)

                sse_conn.request("GET", "/mcp")
                sse_resp = sse_conn.getresponse()
                self.assertEqual(sse_resp.status, 200)
                self.assertEqual(sse_resp.getheader("content-type"), "text/event-stream")

                # Wait until server registered the SSE stream.
                deadline = time.monotonic() + 2.0
                while time.monotonic() < deadline:
                    with state.lock:
                        if state.streams:
                            break
                    time.sleep(0.01)

                ack, notif = state.handle_socket_mode_envelope(
                    {
                        "envelope_id": "env-sse-1",
                        "type": "events_api",
                        "payload": {
                            "event": {
                                "type": "message",
                                "channel": "D099",
                                "channel_type": "im",
                                "user": "U100",
                                "text": "ping over sse",
                                "ts": "1700000100.000100",
                            }
                        },
                    }
                )
                self.assertEqual(ack, {"envelope_id": "env-sse-1"})
                self.assertIsNotNone(notif)

                events_seen: list[dict[str, Any]] = []
                while len(events_seen) < 2:
                    line = sse_resp.readline().decode("utf-8")
                    if line.startswith("data: "):
                        events_seen.append(json.loads(line[len("data: ") :]))

                methods = [e["method"] for e in events_seen]
                self.assertIn("notifications/bate/event", methods)
                self.assertIn("notifications/resources/updated", methods)
            finally:
                sse_conn.close()
                server.shutdown()
                server.server_close()
                srv_thread.join(timeout=5.0)
                self.assertFalse(srv_thread.is_alive())

    def test_rejects_negative_zero_non_int_and_oversized_content_length(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bate-slack-cl-") as tmpdir:
            sock_path = os.path.join(tmpdir, "mcp.sock")
            state = self.mod.SlackChannelState(bot_user_id="U888BOT")
            server = self.mod.SlackMCPServer(sock_path, state=state)
            srv_thread = threading.Thread(
                target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True
            )
            srv_thread.start()
            try:
                cases = [
                    ("negative_one", b"Content-Length: -1\r\n", 400, -32600),
                    ("negative_large", b"Content-Length: -999999\r\n", 400, -32600),
                    ("zero", b"Content-Length: 0\r\n", 400, -32600),
                    ("non_integer", b"Content-Length: not-a-number\r\n", 400, -32700),
                    ("underscore_int", b"Content-Length: 1_000\r\n", 400, -32700),
                    ("missing_header", b"", 400, -32600),
                    (
                        "duplicate_header",
                        b"Content-Length: 2\r\nContent-Length: 2\r\n",
                        400,
                        -32600,
                    ),
                    (
                        "oversized_one_over",
                        f"Content-Length: {self.mod.MAX_BODY_BYTES + 1}\r\n".encode("ascii"),
                        413,
                        -32600,
                    ),
                    (
                        "oversized_huge",
                        f"Content-Length: {'9' * 5000}\r\n".encode("ascii"),
                        413,
                        -32600,
                    ),
                ]
                for label, cl_line, expected_status, expected_code in cases:
                    with self.subTest(case=label):
                        raw_req = (
                            b"POST /mcp HTTP/1.1\r\n"
                            b"Host: localhost\r\n"
                            b"Content-Type: application/json\r\n"
                            + cl_line
                            + b"\r\n"
                        )
                        status, payload = _raw_http_post(sock_path, raw_req, timeout=2.0)
                        self.assertEqual(status, expected_status)
                        self.assertEqual(payload["jsonrpc"], "2.0")
                        self.assertIsNone(payload["id"])
                        self.assertEqual(payload["error"]["code"], expected_code)

                # Confirm server stays responsive after malformed Content-Length requests.
                status, resp = _rpc_post(
                    sock_path, {"jsonrpc": "2.0", "id": 100, "method": "ping"}
                )
                self.assertEqual(status, 200)
                self.assertEqual(resp, {"jsonrpc": "2.0", "id": 100, "result": {}})
            finally:
                server.shutdown()
                server.server_close()
                srv_thread.join(timeout=5.0)
                self.assertFalse(srv_thread.is_alive())

    def test_resources_read_validates_offset_and_limit_types_and_bounds(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bate-slack-part-") as tmpdir:
            sock_path = os.path.join(tmpdir, "mcp.sock")
            state = self.mod.SlackChannelState(bot_user_id="U888BOT")
            server = self.mod.SlackMCPServer(sock_path, state=state)
            srv_thread = threading.Thread(
                target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True
            )
            srv_thread.start()
            try:
                bad_metas: list[tuple[str, Any]] = [
                    ("offset_null", {"bate/part": {"offset": None}}),
                    ("offset_list", {"bate/part": {"offset": [0]}}),
                    ("offset_dict", {"bate/part": {"offset": {}}}),
                    ("offset_bool", {"bate/part": {"offset": True}}),
                    ("offset_str", {"bate/part": {"offset": "0"}}),
                    ("offset_float", {"bate/part": {"offset": 1.5}}),
                    ("offset_negative", {"bate/part": {"offset": -1}}),
                    ("limit_null", {"bate/part": {"limit": None}}),
                    ("limit_list", {"bate/part": {"limit": [10]}}),
                    ("limit_dict", {"bate/part": {"limit": {}}}),
                    ("limit_bool", {"bate/part": {"limit": False}}),
                    ("limit_str", {"bate/part": {"limit": "10"}}),
                    ("limit_zero", {"bate/part": {"limit": 0}}),
                    ("limit_negative", {"bate/part": {"limit": -5}}),
                    (
                        "limit_too_large",
                        {"bate/part": {"limit": self.mod.MAX_RESOURCE_LIMIT + 1}},
                    ),
                    ("meta_not_dict", "bad-meta"),
                    ("part_not_dict", {"bate/part": "bad-part"}),
                ]
                for idx, (label, meta) in enumerate(bad_metas, start=1):
                    with self.subTest(case=label):
                        status, resp = _rpc_post(
                            sock_path,
                            {
                                "jsonrpc": "2.0",
                                "id": idx,
                                "method": "resources/read",
                                "params": {"uri": "slack://status", "_meta": meta},
                            },
                        )
                        self.assertEqual(status, 200)
                        assert resp is not None
                        self.assertEqual(resp["id"], idx)
                        self.assertEqual(resp["error"]["code"], -32602)

                # Valid bounded offset/limit succeeds.
                status, resp = _rpc_post(
                    sock_path,
                    {
                        "jsonrpc": "2.0",
                        "id": 99,
                        "method": "resources/read",
                        "params": {
                            "uri": "slack://status",
                            "_meta": {"bate/part": {"offset": 1, "limit": 2}},
                        },
                    },
                )
                self.assertEqual(status, 200)
                assert resp is not None
                table = json.loads(resp["result"]["contents"][0]["text"])
                self.assertEqual(table["offset"], 1)
                self.assertEqual(len(table["rows"]), 2)
            finally:
                server.shutdown()
                server.server_close()
                srv_thread.join(timeout=5.0)
                self.assertFalse(srv_thread.is_alive())

    def test_unexpected_exception_returns_jsonrpc_internal_error_without_leak(self) -> None:
        synthetic_secret = _make_synthetic_secret("internal-err")

        class _ExplodingState(self.mod.SlackChannelState):
            def answer_rpc(self, body: dict[str, Any]) -> dict[str, Any]:
                if body.get("method") == "explode":
                    raise RuntimeError(f"unexpected failure with {synthetic_secret}")
                return super().answer_rpc(body)

        with tempfile.TemporaryDirectory(prefix="bate-slack-err-") as tmpdir:
            sock_path = os.path.join(tmpdir, "mcp.sock")
            state = _ExplodingState(bot_user_id="U888BOT")
            server = self.mod.SlackMCPServer(sock_path, state=state)
            srv_thread = threading.Thread(
                target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True
            )
            srv_thread.start()
            try:
                status, resp = _rpc_post(
                    sock_path, {"jsonrpc": "2.0", "id": 77, "method": "explode"}
                )
                self.assertEqual(status, 200)
                assert resp is not None
                self.assertEqual(resp["jsonrpc"], "2.0")
                self.assertEqual(resp["id"], 77)
                self.assertEqual(resp["error"]["code"], -32603)
                self.assertEqual(resp["error"]["message"], "Internal error")
                self.assertNotIn(synthetic_secret, json.dumps(resp))

                # Server remains healthy after internal error.
                status, ping_resp = _rpc_post(
                    sock_path, {"jsonrpc": "2.0", "id": 78, "method": "ping"}
                )
                self.assertEqual(status, 200)
                self.assertEqual(ping_resp, {"jsonrpc": "2.0", "id": 78, "result": {}})
            finally:
                server.shutdown()
                server.server_close()
                srv_thread.join(timeout=5.0)
                self.assertFalse(srv_thread.is_alive())


if __name__ == "__main__":
    unittest.main()
