#!/usr/bin/env python3
"""The channel-slack workplace: an out-of-process MCP server over HTTP on BATE_MCP_SOCKET.

Bate starts this workplace once per project. It exposes Slack channel tools and a
declarative `slack://status` surface over MCP JSON-RPC 2.0 on the Unix domain socket
named by `BATE_MCP_SOCKET`, and exits cleanly when standard input closes.

Inbound Slack Socket Mode envelopes are normalized into bounded
`notifications/bate/event` notifications with bot-loop suppression and group mention
gating. Outbound API calls resolve secrets strictly through scoped
`bate/resolve_secret` requests without storing or logging secret values.
"""

from __future__ import annotations

import json
import os
import queue
import re
import socketserver
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler
from typing import Any, Callable

PROTOCOL_VERSION = "2025-11-25"
SERVER_NAME = "channel-slack"
SERVER_VERSION = "0.1.0"

TABLE_MIME = "application/vnd.bate.table+json"
STATUS_URI = "slack://status"
EVENT_METHOD = "notifications/bate/event"
EVENT_TOPIC = "channel.slack.message"
EVENT_SOURCE = SERVER_NAME

SLACK_POST_MESSAGE_URL = "https://slack.com/api/chat.postMessage"
ALLOWED_SECRET_HOSTS = ("slack.com", "wss-primary.slack.com")
SECRET_NAMES = ("slack_bot_token", "slack_app_token")
FORBIDDEN_SECRET_PARAM_KEYS = frozenset({"bot", "botId"})

MAX_EVENT_PAYLOAD_BYTES = 64 * 1024
MAX_BODY_BYTES = 1_048_576
MAX_TEXT_CHARS = 4000
MAX_LIST_CHANNELS_LIMIT = 100
MAX_RESOURCE_LIMIT = 500
MAX_TRACKED_CHANNELS = 200
MAX_OUTBOUND_QUEUE = 200
MAX_META_FIELD_CHARS = 128

CONTENT_LENGTH_RE = re.compile(r"^-?[0-9]+$")

CHANNEL_ID_RE = re.compile(r"^[A-Z0-9_-]{1,64}$")
THREAD_TS_RE = re.compile(r"^[0-9]{1,20}(\.[0-9]{1,10})?$")
SECRET_NAME_RE = re.compile(r"^[A-Za-z0-9._-]{1,128}$")

TOOLS: list[dict[str, Any]] = [
    {
        "name": "slack_channel_status",
        "description": (
            "Returns connection state, bot user ID, group mention gating setting, "
            "event counters, and a secret-free configuration summary."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {},
            "additionalProperties": False,
        },
        "annotations": {
            "readOnlyHint": True,
            "openWorldHint": False,
        },
    },
    {
        "name": "slack_list_channels",
        "description": "Lists tracked or configured Slack channels as bounded JSON.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_LIST_CHANNELS_LIMIT,
                }
            },
            "additionalProperties": False,
        },
        "annotations": {
            "readOnlyHint": True,
            "openWorldHint": False,
        },
    },
    {
        "name": "slack_post_message",
        "description": (
            "Posts a bounded message to a Slack channel via the configured transport."
        ),
        "inputSchema": {
            "type": "object",
            "required": ["channel", "text"],
            "properties": {
                "channel": {"type": "string", "minLength": 1, "maxLength": 64},
                "text": {"type": "string", "minLength": 1, "maxLength": MAX_TEXT_CHARS},
            },
            "additionalProperties": False,
        },
        "annotations": {
            "readOnlyHint": False,
            "openWorldHint": True,
        },
    },
    {
        "name": "slack_reply_thread",
        "description": (
            "Replies inside a Slack thread using a validated channel ID, thread_ts, "
            "and bounded message text."
        ),
        "inputSchema": {
            "type": "object",
            "required": ["channel", "thread_ts", "text"],
            "properties": {
                "channel": {"type": "string", "minLength": 1, "maxLength": 64},
                "thread_ts": {"type": "string", "minLength": 1, "maxLength": 31},
                "text": {"type": "string", "minLength": 1, "maxLength": MAX_TEXT_CHARS},
            },
            "additionalProperties": False,
        },
        "annotations": {
            "readOnlyHint": False,
            "openWorldHint": True,
        },
    },
]


def _has_forbidden_control_chars(text: str, *, allow_multiline: bool = False) -> bool:
    for ch in text:
        code = ord(ch)
        if allow_multiline and ch in ("\n", "\t"):
            continue
        if code < 0x20 or 0x7F <= code <= 0x9F:
            return True
    return False


def _validate_channel(channel: Any) -> str:
    if not isinstance(channel, str) or not CHANNEL_ID_RE.fullmatch(channel):
        raise ValueError(
            "channel must be 1 to 64 characters matching [A-Z0-9_-]"
        )
    return channel


def _validate_thread_ts(thread_ts: Any) -> str:
    if not isinstance(thread_ts, str) or not THREAD_TS_RE.fullmatch(thread_ts):
        raise ValueError("thread_ts must be a valid Slack timestamp")
    return thread_ts


def _validate_message_text(text: Any) -> str:
    if not isinstance(text, str):
        raise ValueError("text must be a string")
    if not text or not text.strip():
        raise ValueError("text must not be empty")
    if len(text) > MAX_TEXT_CHARS:
        raise ValueError(f"text must be at most {MAX_TEXT_CHARS} characters")
    if _has_forbidden_control_chars(text, allow_multiline=True):
        raise ValueError("text must not contain control characters")
    return text


def _sanitize_meta_str(value: Any, max_len: int = MAX_META_FIELD_CHARS) -> str:
    if not isinstance(value, str):
        return ""
    cleaned = "".join(
        ch for ch in value if not (ord(ch) < 0x20 or 0x7F <= ord(ch) <= 0x9F)
    )
    return cleaned[:max_len]


def build_resolve_secret_request(
    req_id: int | str,
    secret_name: str,
    host: str = "slack.com",
    **extra: Any,
) -> dict[str, Any]:
    """Build a scoped `bate/resolve_secret` JSON-RPC 2.0 request.

    Only hosts in `ALLOWED_SECRET_HOSTS` are accepted, and `bot`/`botId` (or any
    unrecognized parameter keys) are rejected.
    """
    if isinstance(req_id, bool) or not isinstance(req_id, (int, str)):
        raise ValueError("req_id must be an integer or non-empty string")
    if isinstance(req_id, str) and (
        not req_id or _has_forbidden_control_chars(req_id)
    ):
        raise ValueError("req_id must be a non-empty string without control chars")
    if not isinstance(secret_name, str) or not SECRET_NAME_RE.fullmatch(secret_name):
        raise ValueError(
            "secret_name must be 1 to 128 characters matching [A-Za-z0-9._-]"
        )
    if not isinstance(host, str) or host not in ALLOWED_SECRET_HOSTS:
        raise ValueError(
            f"host must be one of {', '.join(ALLOWED_SECRET_HOSTS)}"
        )
    if extra:
        bad_keys = sorted(extra.keys())
        if any(k in FORBIDDEN_SECRET_PARAM_KEYS for k in bad_keys):
            raise ValueError(
                "bate/resolve_secret request must not include bot or botId keys"
            )
        raise ValueError(
            f"unexpected bate/resolve_secret parameters: {', '.join(bad_keys)}"
        )
    params = {"name": secret_name, "host": host}
    assert FORBIDDEN_SECRET_PARAM_KEYS.isdisjoint(params.keys())
    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "bate/resolve_secret",
        "params": params,
    }


def _encoded_payload_size(payload: dict[str, Any]) -> int:
    # Check both UTF-8 and ASCII-escaped JSON forms so the payload fits within
    # MAX_EVENT_PAYLOAD_BYTES regardless of the caller's json.dumps settings.
    utf8_len = len(json.dumps(payload, ensure_ascii=False).encode("utf-8"))
    ascii_len = len(json.dumps(payload, ensure_ascii=True).encode("utf-8"))
    return max(utf8_len, ascii_len)


def _bound_event_payload(payload: dict[str, Any]) -> dict[str, Any]:
    if _encoded_payload_size(payload) <= MAX_EVENT_PAYLOAD_BYTES:
        return payload
    bounded = dict(payload)
    bounded["truncated"] = True
    text = bounded.get("text", "")
    if not isinstance(text, str):
        text = ""
    low = 0
    high = len(text)
    best = ""
    while low <= high:
        mid = (low + high) // 2
        candidate = text[:mid]
        bounded["text"] = candidate
        if _encoded_payload_size(bounded) <= MAX_EVENT_PAYLOAD_BYTES:
            best = candidate
            low = mid + 1
        else:
            high = mid - 1
    bounded["text"] = best
    return bounded


class _MethodNotFoundError(Exception):
    """Raised when an unknown JSON-RPC method is requested."""


class _NoRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Reject all HTTP 3xx redirects so Authorization headers never leave slack.com."""

    def http_error_302(
        self,
        req: urllib.request.Request,
        fp: Any,
        code: int,
        msg: str,
        headers: Any,
    ) -> Any:
        raise urllib.error.HTTPError(
            req.full_url,
            code,
            f"HTTP redirects are not allowed (status {code})",
            headers,
            fp,
        )

    http_error_301 = http_error_303 = http_error_307 = http_error_308 = http_error_302

    def redirect_request(
        self,
        req: urllib.request.Request,
        fp: Any,
        code: int,
        msg: str,
        headers: Any,
        newurl: str,
    ) -> urllib.request.Request | None:
        raise urllib.error.HTTPError(
            req.full_url,
            code,
            f"HTTP redirects are not allowed (status {code})",
            headers,
            fp,
        )


def _build_no_redirect_opener() -> urllib.request.OpenerDirector:
    return urllib.request.build_opener(_NoRedirectHandler())


class SlackHttpTransport:
    """HTTPS transport for Slack Web API calls using on-demand secret resolution.

    Secrets are resolved per call via `bate/resolve_secret` and never stored on disk,
    retained in instance attributes, or written to logs.
    """

    def __init__(
        self,
        secret_resolver: Callable[[dict[str, Any]], str],
        *,
        opener: Callable[..., Any] | None = None,
        timeout: float = 15.0,
    ) -> None:
        self._secret_resolver = secret_resolver
        self._opener = opener or _build_no_redirect_opener().open
        self._timeout = timeout
        self._req_counter = 0
        self._lock = threading.Lock()

    def _next_req_id(self) -> int:
        with self._lock:
            self._req_counter += 1
            return self._req_counter

    def post_message(self, payload: dict[str, Any]) -> dict[str, Any]:
        parsed = urllib.parse.urlparse(SLACK_POST_MESSAGE_URL)
        if parsed.scheme != "https" or parsed.hostname != "slack.com":
            raise ValueError("Slack API endpoint must use https://slack.com")

        req_envelope = build_resolve_secret_request(
            self._next_req_id(), "slack_bot_token", host="slack.com"
        )
        secret_value = self._secret_resolver(req_envelope)
        try:
            if not isinstance(secret_value, str) or not secret_value.strip():
                raise RuntimeError("slack_bot_token could not be resolved")
            if _has_forbidden_control_chars(secret_value):
                raise RuntimeError("slack_bot_token contains invalid header characters")

            body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            request = urllib.request.Request(
                SLACK_POST_MESSAGE_URL,
                data=body,
                headers={
                    "Content-Type": "application/json; charset=utf-8",
                    "Authorization": f"Bearer {secret_value}",
                },
                method="POST",
            )
            with self._opener(request, timeout=self._timeout) as resp:
                resp_status = getattr(resp, "status", None)
                if isinstance(resp_status, int) and 300 <= resp_status < 400:
                    raise RuntimeError(
                        f"Slack API redirect blocked (HTTP {resp_status})"
                    )
                raw = resp.read(MAX_EVENT_PAYLOAD_BYTES)
            parsed_resp = json.loads(raw.decode("utf-8"))
        except urllib.error.HTTPError as exc:
            code = exc.code
            exc.close()
            if 300 <= code < 400:
                raise RuntimeError(f"Slack API redirect blocked (HTTP {code})") from None
            raise RuntimeError(f"Slack API returned HTTP {code}") from None
        except urllib.error.URLError:
            raise RuntimeError("Slack API request failed") from None
        except (json.JSONDecodeError, UnicodeDecodeError):
            raise RuntimeError("Slack API returned an invalid response") from None
        except (TimeoutError, OSError):
            raise RuntimeError("Slack API request failed") from None
        finally:
            secret_value = ""

        if not isinstance(parsed_resp, dict) or not parsed_resp.get("ok"):
            err_code = _sanitize_meta_str(
                parsed_resp.get("error") if isinstance(parsed_resp, dict) else "unknown"
            )
            raise RuntimeError(f"Slack API error: {err_code or 'unknown'}")

        result: dict[str, Any] = {
            "ok": True,
            "mode": "live",
            "channel": _sanitize_meta_str(parsed_resp.get("channel") or payload["channel"], 64),
            "ts": _sanitize_meta_str(parsed_resp.get("ts") or "", 32),
        }
        if "thread_ts" in payload:
            result["thread_ts"] = payload["thread_ts"]
        return result


class SlackChannelState:
    """Thread-safe state, MCP handler logic, and Socket Mode envelope processor."""

    def __init__(
        self,
        *,
        bot_user_id: str = "",
        allow_groups: bool = False,
        initial_channels: list[dict[str, Any]] | None = None,
        transport: Callable[[dict[str, Any]], dict[str, Any]] | None = None,
        secret_resolver: Callable[[dict[str, Any]], str] | None = None,
    ) -> None:
        self.lock = threading.RLock()
        self.bot_user_id = _sanitize_meta_str(bot_user_id, 64)
        self.allow_groups = bool(allow_groups)
        self.connected = False
        self.disconnect_reason: str | None = None

        self.received_count = 0
        self.emitted_count = 0
        self.dropped_count = 0
        self.outbound_count = 0

        self.channels: dict[str, dict[str, Any]] = {}
        self.outbound_queue: list[dict[str, Any]] = []
        self.subscribed: set[str] = set()
        self.streams: list[queue.Queue[bytes | None]] = []

        if transport is not None:
            self._transport = transport
            self.transport_mode = "custom"
        elif secret_resolver is not None:
            http_transport = SlackHttpTransport(secret_resolver)
            self._transport = http_transport.post_message
            self.transport_mode = "live"
        else:
            self._transport = None
            self.transport_mode = "queued"

        for entry in initial_channels or []:
            if isinstance(entry, dict) and isinstance(entry.get("id"), str):
                cid = entry["id"]
                if CHANNEL_ID_RE.fullmatch(cid):
                    self._record_channel(
                        cid,
                        name=_sanitize_meta_str(entry.get("name") or cid, 80),
                        channel_type=_sanitize_meta_str(
                            entry.get("channel_type") or "channel", 32
                        ),
                    )

    def _record_channel(
        self,
        channel_id: str,
        *,
        name: str | None = None,
        channel_type: str | None = None,
        last_event_ts: str | None = None,
    ) -> None:
        if channel_id not in self.channels and len(self.channels) >= MAX_TRACKED_CHANNELS:
            return
        existing = self.channels.get(
            channel_id,
            {
                "id": channel_id,
                "name": channel_id,
                "channel_type": "channel",
                "last_event_ts": "",
            },
        )
        if name:
            existing["name"] = _sanitize_meta_str(name, 80)
        if channel_type:
            existing["channel_type"] = _sanitize_meta_str(channel_type, 32)
        if last_event_ts:
            existing["last_event_ts"] = _sanitize_meta_str(last_event_ts, 32)
        self.channels[channel_id] = existing

    def _broadcast_sse(self, message: dict[str, Any]) -> None:
        encoded = f"data: {json.dumps(message, ensure_ascii=False)}\n\n".encode("utf-8")
        for stream_q in list(self.streams):
            stream_q.put(encoded)

    def _notify_status_updated(self) -> None:
        if STATUS_URI in self.subscribed:
            self._broadcast_sse(
                {
                    "jsonrpc": "2.0",
                    "method": "notifications/resources/updated",
                    "params": {"uri": STATUS_URI},
                }
            )

    def close_streams(self) -> None:
        with self.lock:
            for stream_q in list(self.streams):
                stream_q.put(None)

    def _has_bot_mention(self, event_type: str, text: str) -> bool:
        if event_type == "app_mention":
            return True
        if not self.bot_user_id:
            return False
        return (
            f"<@{self.bot_user_id}>" in text
            or f"<@{self.bot_user_id}|" in text
        )

    def handle_socket_mode_envelope(
        self, envelope: dict[str, Any]
    ) -> tuple[dict[str, Any] | None, dict[str, Any] | None]:
        """Process one Slack Socket Mode envelope.

        Returns `(ack_payload, bate_event_notification)`.
        """
        with self.lock:
            if not isinstance(envelope, dict):
                self.dropped_count += 1
                self._notify_status_updated()
                return None, None

            raw_envelope_id = envelope.get("envelope_id")
            ack: dict[str, Any] | None = None
            if (
                isinstance(raw_envelope_id, str)
                and raw_envelope_id.strip()
                and not _has_forbidden_control_chars(raw_envelope_id)
            ):
                ack = {"envelope_id": raw_envelope_id}

            envelope_type = envelope.get("type")
            if envelope_type == "hello":
                self.connected = True
                self.disconnect_reason = None
                self._notify_status_updated()
                return ack, None

            if envelope_type == "disconnect":
                self.connected = False
                reason = _sanitize_meta_str(envelope.get("reason") or "unknown", 128)
                self.disconnect_reason = reason or "unknown"
                self._notify_status_updated()
                return ack, None

            if envelope_type != "events_api":
                self.dropped_count += 1
                self._notify_status_updated()
                return ack, None

            self.received_count += 1
            payload = envelope.get("payload")
            event = payload.get("event") if isinstance(payload, dict) else None
            if not isinstance(payload, dict) or not isinstance(event, dict):
                self.dropped_count += 1
                self._notify_status_updated()
                return ack, None

            event_type = event.get("type")
            if event_type not in ("message", "app_mention"):
                self.dropped_count += 1
                self._notify_status_updated()
                return ack, None

            # Suppress bot self-messages and bot-to-bot loops.
            event_user = event.get("user")
            if (
                event.get("bot_id")
                or event.get("bot_profile")
                or event.get("subtype") == "bot_message"
                or (self.bot_user_id and event_user == self.bot_user_id)
            ):
                self.dropped_count += 1
                self._notify_status_updated()
                return ack, None

            channel = _sanitize_meta_str(event.get("channel"), 64)
            if not channel or not CHANNEL_ID_RE.fullmatch(channel):
                self.dropped_count += 1
                self._notify_status_updated()
                return ack, None

            raw_text = event.get("text")
            text = raw_text if isinstance(raw_text, str) else ""

            raw_channel_type = _sanitize_meta_str(event.get("channel_type"), 32)
            channel_type = raw_channel_type or (
                "im" if channel.startswith("D") else "channel"
            )
            is_dm = channel_type == "im"

            if not is_dm:
                if not self.allow_groups:
                    self.dropped_count += 1
                    self._notify_status_updated()
                    return ack, None
                if not self._has_bot_mention(event_type, text):
                    self.dropped_count += 1
                    self._notify_status_updated()
                    return ack, None

            ts = _sanitize_meta_str(event.get("ts"), 32)
            self._record_channel(channel, channel_type=channel_type, last_event_ts=ts)

            # Construct normalized payload strictly from allowlisted non-secret fields.
            normalized_payload: dict[str, Any] = {
                "event_type": event_type,
                "channel": channel,
                "channel_type": channel_type,
                "user": _sanitize_meta_str(event_user, 64),
                "text": text,
                "ts": ts,
            }
            thread_ts = _sanitize_meta_str(event.get("thread_ts"), 32)
            if thread_ts:
                normalized_payload["thread_ts"] = thread_ts
            team_id = _sanitize_meta_str(payload.get("team_id"), 64)
            if team_id:
                normalized_payload["team_id"] = team_id
            event_id = _sanitize_meta_str(payload.get("event_id"), 64)
            if event_id:
                normalized_payload["event_id"] = event_id

            bounded_payload = _bound_event_payload(normalized_payload)
            notification = {
                "jsonrpc": "2.0",
                "method": EVENT_METHOD,
                "params": {
                    "topic": EVENT_TOPIC,
                    "source": EVENT_SOURCE,
                    "payload": bounded_payload,
                },
            }

            self.emitted_count += 1
            self._broadcast_sse(notification)
            self._notify_status_updated()
            return ack, notification

    def status_summary(self) -> dict[str, Any]:
        with self.lock:
            return {
                "connected": self.connected,
                "state": "connected" if self.connected else "disconnected",
                "disconnect_reason": self.disconnect_reason,
                "bot_user_id": self.bot_user_id or None,
                "allow_groups": self.allow_groups,
                "events": {
                    "received": self.received_count,
                    "emitted": self.emitted_count,
                    "dropped": self.dropped_count,
                },
                "outbound_sent": self.outbound_count,
                "tracked_channels": len(self.channels),
                "config": {
                    "transport_mode": self.transport_mode,
                    "allowed_hosts": list(ALLOWED_SECRET_HOSTS),
                    "secret_names": list(SECRET_NAMES),
                    "event_topic": EVENT_TOPIC,
                    "max_payload_bytes": MAX_EVENT_PAYLOAD_BYTES,
                },
            }

    def status_table(self, offset: int = 0, limit: int = 100) -> dict[str, Any]:
        with self.lock:
            rows = [
                {"id": "state", "cells": ["State", "connected" if self.connected else "disconnected"]},
                {"id": "bot_user_id", "cells": ["Bot User ID", self.bot_user_id or "(unset)"]},
                {"id": "allow_groups", "cells": ["Allow Groups", "true" if self.allow_groups else "false"]},
                {"id": "transport_mode", "cells": ["Transport", self.transport_mode]},
                {"id": "events_received", "cells": ["Events Received", str(self.received_count)]},
                {"id": "events_emitted", "cells": ["Events Emitted", str(self.emitted_count)]},
                {"id": "events_dropped", "cells": ["Events Dropped", str(self.dropped_count)]},
                {"id": "outbound_sent", "cells": ["Outbound Sent", str(self.outbound_count)]},
                {"id": "tracked_channels", "cells": ["Tracked Channels", str(len(self.channels))]},
            ]
            if self.disconnect_reason:
                rows.append(
                    {
                        "id": "disconnect_reason",
                        "cells": ["Disconnect Reason", self.disconnect_reason],
                    }
                )
            total = len(rows)
            sliced = rows[offset : offset + limit]
            return {
                "columns": ["Field", "Value"],
                "rows": sliced,
                "offset": offset,
                "total": total,
            }

    def _dispatch_outbound(self, payload: dict[str, Any]) -> dict[str, Any]:
        if self._transport is not None:
            result = self._transport(dict(payload))
        else:
            queued_ts = f"{int(time.time())}.{self.outbound_count + 1:06d}"
            entry = {
                "channel": payload["channel"],
                "text": payload["text"],
                "ts": queued_ts,
            }
            if "thread_ts" in payload:
                entry["thread_ts"] = payload["thread_ts"]
            if len(self.outbound_queue) >= MAX_OUTBOUND_QUEUE:
                self.outbound_queue.pop(0)
            self.outbound_queue.append(entry)
            result = {
                "ok": True,
                "mode": "queued",
                "channel": payload["channel"],
                "ts": queued_ts,
            }
            if "thread_ts" in payload:
                result["thread_ts"] = payload["thread_ts"]
        self.outbound_count += 1
        self._record_channel(
            payload["channel"],
            channel_type="im" if payload["channel"].startswith("D") else "channel",
        )
        self._notify_status_updated()
        return result

    def call_tool(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        if not isinstance(arguments, dict):
            return {
                "isError": True,
                "content": [{"type": "text", "text": "arguments must be an object"}],
            }

        with self.lock:
            if name == "slack_channel_status":
                summary = self.status_summary()
                return {
                    "content": [
                        {"type": "text", "text": json.dumps(summary, ensure_ascii=False)}
                    ]
                }

            if name == "slack_list_channels":
                raw_limit = arguments.get("limit", 50)
                if isinstance(raw_limit, bool) or not isinstance(raw_limit, int):
                    return {
                        "isError": True,
                        "content": [{"type": "text", "text": "limit must be an integer"}],
                    }
                limit = max(1, min(raw_limit, MAX_LIST_CHANNELS_LIMIT))
                ordered = [self.channels[k] for k in sorted(self.channels.keys())][:limit]
                body = {
                    "channels": ordered,
                    "total": len(self.channels),
                    "truncated": len(self.channels) > len(ordered),
                }
                return {
                    "content": [
                        {"type": "text", "text": json.dumps(body, ensure_ascii=False)}
                    ]
                }

            if name == "slack_post_message":
                try:
                    channel = _validate_channel(arguments.get("channel"))
                    text = _validate_message_text(arguments.get("text"))
                except ValueError as exc:
                    return {
                        "isError": True,
                        "content": [{"type": "text", "text": str(exc)}],
                    }
                try:
                    res = self._dispatch_outbound({"channel": channel, "text": text})
                except RuntimeError as exc:
                    return {
                        "isError": True,
                        "content": [{"type": "text", "text": str(exc)}],
                    }
                return {
                    "content": [
                        {"type": "text", "text": json.dumps(res, ensure_ascii=False)}
                    ]
                }

            if name == "slack_reply_thread":
                try:
                    channel = _validate_channel(arguments.get("channel"))
                    thread_ts = _validate_thread_ts(arguments.get("thread_ts"))
                    text = _validate_message_text(arguments.get("text"))
                except ValueError as exc:
                    return {
                        "isError": True,
                        "content": [{"type": "text", "text": str(exc)}],
                    }
                try:
                    res = self._dispatch_outbound(
                        {"channel": channel, "thread_ts": thread_ts, "text": text}
                    )
                except RuntimeError as exc:
                    return {
                        "isError": True,
                        "content": [{"type": "text", "text": str(exc)}],
                    }
                return {
                    "content": [
                        {"type": "text", "text": json.dumps(res, ensure_ascii=False)}
                    ]
                }

            return {
                "isError": True,
                "content": [{"type": "text", "text": f"unknown tool: {name}"}],
            }

    def answer_rpc(self, body: dict[str, Any]) -> dict[str, Any]:
        method = body.get("method")
        params = body.get("params")
        if params is None:
            params = {}
        if not isinstance(params, dict):
            raise ValueError("params must be an object")

        if method == "initialize":
            return {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {},
                    "resources": {"subscribe": True},
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION,
                },
            }

        if method == "ping":
            return {}

        if method == "tools/list":
            return {"tools": TOOLS}

        if method == "tools/call":
            tool_name = params.get("name")
            if not isinstance(tool_name, str) or not tool_name:
                raise ValueError("tools/call requires a tool name")
            arguments = params.get("arguments")
            if arguments is None:
                arguments = {}
            return self.call_tool(tool_name, arguments)

        if method == "resources/list":
            return {
                "resources": [
                    {
                        "uri": STATUS_URI,
                        "name": "Slack Channel Status",
                        "description": (
                            "Connection state, group gating setting, and event counters."
                        ),
                        "mimeType": TABLE_MIME,
                    }
                ]
            }

        if method == "resources/read":
            uri = params.get("uri")
            if uri != STATUS_URI:
                raise KeyError(str(uri))
            meta = params.get("_meta")
            if meta is not None and not isinstance(meta, dict):
                raise ValueError("_meta must be an object")
            part = meta.get("bate/part") if isinstance(meta, dict) else None
            if part is None:
                part = {}
            elif not isinstance(part, dict):
                raise ValueError("bate/part must be an object")
            raw_offset = part.get("offset", 0)
            if isinstance(raw_offset, bool) or not isinstance(raw_offset, int):
                raise ValueError("offset must be an integer")
            if raw_offset < 0:
                raise ValueError("offset must be >= 0")
            raw_limit = part.get("limit", 100)
            if isinstance(raw_limit, bool) or not isinstance(raw_limit, int):
                raise ValueError("limit must be an integer")
            if raw_limit < 1 or raw_limit > MAX_RESOURCE_LIMIT:
                raise ValueError(
                    f"limit must be between 1 and {MAX_RESOURCE_LIMIT}"
                )
            doc = self.status_table(offset=raw_offset, limit=raw_limit)
            return {
                "contents": [
                    {
                        "uri": STATUS_URI,
                        "mimeType": TABLE_MIME,
                        "text": json.dumps(doc, ensure_ascii=False),
                    }
                ]
            }

        if method == "resources/subscribe":
            uri = params.get("uri")
            if uri != STATUS_URI:
                raise KeyError(str(uri))
            with self.lock:
                self.subscribed.add(uri)
            return {}

        raise _MethodNotFoundError(f"method not found: {method}")


class _MCPRequestHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args: Any) -> None:
        return

    def address_string(self) -> str:
        return "unix"

    @property
    def state(self) -> SlackChannelState:
        return self.server.state  # type: ignore[attr-defined]

    def do_GET(self) -> None:
        stream_q: queue.Queue[bytes | None] = queue.Queue()
        with self.state.lock:
            self.state.streams.append(stream_q)
        self.close_connection = True
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("connection", "close")
        self.end_headers()
        try:
            while True:
                item = stream_q.get()
                if item is None:
                    break
                self.wfile.write(item)
                self.wfile.flush()
        except OSError:
            pass
        finally:
            with self.state.lock:
                if stream_q in self.state.streams:
                    self.state.streams.remove(stream_q)

    def _send_json(
        self, status: int, payload: dict[str, Any], *, close: bool = False
    ) -> None:
        out = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        if close:
            self.close_connection = True
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(out)))
        if close:
            self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(out)

    def do_POST(self) -> None:
        cl_headers = self.headers.get_all("content-length")
        if not cl_headers or len(cl_headers) != 1:
            self._send_json(
                400,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {
                        "code": -32600,
                        "message": "Invalid Request: missing or duplicate Content-Length",
                    },
                },
                close=True,
            )
            return

        raw_length = cl_headers[0].strip()
        if not raw_length or not CONTENT_LENGTH_RE.fullmatch(raw_length):
            self._send_json(
                400,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {
                        "code": -32700,
                        "message": "Parse error: invalid Content-Length",
                    },
                },
                close=True,
            )
            return

        if raw_length.startswith("-"):
            self._send_json(
                400,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {
                        "code": -32600,
                        "message": "Invalid Request: Content-Length must be positive",
                    },
                },
                close=True,
            )
            return

        if len(raw_length) > 18:
            self._send_json(
                413,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {
                        "code": -32600,
                        "message": (
                            f"Invalid Request: Content-Length exceeds {MAX_BODY_BYTES} bytes"
                        ),
                    },
                },
                close=True,
            )
            return

        length = int(raw_length)
        if length <= 0:
            self._send_json(
                400,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {
                        "code": -32600,
                        "message": "Invalid Request: Content-Length must be positive",
                    },
                },
                close=True,
            )
            return

        if length > MAX_BODY_BYTES:
            self._send_json(
                413,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {
                        "code": -32600,
                        "message": (
                            f"Invalid Request: Content-Length exceeds {MAX_BODY_BYTES} bytes"
                        ),
                    },
                },
                close=True,
            )
            return

        try:
            raw = self.rfile.read(length)
            body = json.loads(raw.decode("utf-8"))
        except (ValueError, UnicodeDecodeError) as exc:
            self._send_json(
                400,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {"code": -32700, "message": f"Parse error: {exc}"},
                },
            )
            return

        if not isinstance(body, dict):
            self._send_json(
                400,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {"code": -32600, "message": "Invalid Request"},
                },
            )
            return

        if "id" not in body:
            self.send_response(202)
            self.send_header("content-length", "0")
            self.end_headers()
            return

        try:
            result_payload: dict[str, Any] = {"result": self.state.answer_rpc(body)}
        except _MethodNotFoundError as exc:
            result_payload = {"error": {"code": -32601, "message": str(exc)}}
        except (KeyError, ValueError) as exc:
            result_payload = {
                "error": {"code": -32602, "message": f"{type(exc).__name__}: {exc}"}
            }
        except Exception:
            result_payload = {
                "error": {"code": -32603, "message": "Internal error"}
            }

        self._send_json(
            200,
            {"jsonrpc": "2.0", "id": body["id"], **result_payload},
        )


class SlackMCPServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    """HTTP-on-Unix-socket MCP server for the channel-slack workplace."""

    daemon_threads = True
    allow_reuse_address = True

    def __init__(
        self,
        socket_path: str,
        state: SlackChannelState | None = None,
    ) -> None:
        self.state = state or SlackChannelState()
        self.socket_path = socket_path
        super().__init__(socket_path, _MCPRequestHandler)

    def server_close(self) -> None:
        self.state.close_streams()
        super().server_close()


def _parse_bool_env(name: str, default: bool = False) -> bool:
    raw = os.environ.get(name)
    if raw is None:
        return default
    return raw.strip().lower() in ("1", "true", "yes", "on")


def main() -> int:
    sock = os.environ.get("BATE_MCP_SOCKET")
    if not sock:
        sys.stderr.write("BATE_MCP_SOCKET is required\n")
        return 1

    pid_path = os.path.join(os.path.dirname(sock), "pid")
    try:
        with open(pid_path, "w", encoding="utf-8") as fh:
            fh.write(str(os.getpid()))
    except OSError:
        pass

    state = SlackChannelState(
        bot_user_id=os.environ.get("BATE_SLACK_BOT_USER_ID", ""),
        allow_groups=_parse_bool_env("BATE_SLACK_ALLOW_GROUPS", default=False),
    )
    server = SlackMCPServer(sock, state=state)

    def _watch_stdin() -> None:
        try:
            sys.stdin.read()
        except OSError:
            pass
        server.shutdown()

    watcher = threading.Thread(target=_watch_stdin, daemon=True)
    watcher.start()
    try:
        server.serve_forever(poll_interval=0.05)
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
