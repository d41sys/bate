"""Tern-style local model gateway daemon (`serve` + `ctl` Unix control socket).

Exposes an OpenAI-compatible HTTP endpoint (`/v1/chat/completions`, `/v1/responses`,
`/v1/models`, `/health`) on loopback so Bate's `agentcore` can call ANY backend through
one uniform wire protocol while recording exact latency, token, and error telemetry:

  - `openai`    : pass-through to any OpenAI-compatible server (OpenAI, OpenRouter,
                  Ollama, LM Studio, remote `kiri`, or `omp auth-gateway serve`)
  - `anthropic` : translates OpenAI Chat Completions <-> Anthropic `/v1/messages` SSE
                  (including tool_calls <-> tool_use/tool_result & cache usage)
  - `gemini`    : translates OpenAI Chat Completions <-> Google Gemini REST API
                  (including functionCall/functionResponse & usageMetadata)
  - `omp`       : bridges directly to `omp auth-gateway stdio` (JSON lines over stdio)
  - `cli`       : raw single-shot CLI completion bridge (`claude -p --tools ""`, etc.)
  - `mock`      : deterministic local responder for zero-cost testing

Control socket (`--control /tmp/bate-gw.sock`):
  - `status`, `stats`, `route`, `dump`, `stop`
"""

from __future__ import annotations

import json
import os
import shutil
import socket
import subprocess
import threading
import time
import urllib.error
import urllib.request
import uuid
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

ALLOWED_CLI_BINS = frozenset({"claude", "codex", "pi", "omp", "opencode"})


@dataclass
class RouteTarget:
    backend: str  # openai | anthropic | gemini | omp | cli | mock
    upstream: str = ""
    api_key: str = ""
    model_override: str = ""
    cli_kind: str = "claude"
    cli_bin: str = ""


def _default_target(backend: str, upstream: str = "", api_key: str = "") -> RouteTarget:
    b = backend.lower()
    if b == "anthropic":
        return RouteTarget(
            backend="anthropic",
            upstream=upstream or os.environ.get("ANTHROPIC_BASE_URL", "https://api.anthropic.com/v1"),
            api_key=api_key or os.environ.get("ANTHROPIC_API_KEY", ""),
        )
    if b == "gemini":
        return RouteTarget(
            backend="gemini",
            upstream=upstream
            or os.environ.get("GEMINI_BASE_URL", "https://generativelanguage.googleapis.com/v1beta"),
            api_key=api_key or os.environ.get("GEMINI_API_KEY", ""),
        )
    if b == "omp":
        return RouteTarget(backend="omp", upstream="stdio://omp-auth-gateway")
    if b.startswith("cli:"):
        kind = b.split(":", 1)[1] or "claude"
        return RouteTarget(backend="cli", cli_kind=kind, cli_bin=upstream or kind)
    if b == "cli":
        return RouteTarget(backend="cli", cli_kind="claude", cli_bin=upstream or "claude")
    if b == "mock":
        return RouteTarget(backend="mock", upstream="mock://local")
    return RouteTarget(
        backend="openai",
        upstream=upstream or os.environ.get("OPENAI_BASE_URL", "https://api.openai.com/v1"),
        api_key=api_key or os.environ.get("OPENAI_API_KEY", ""),
    )


def openai_to_anthropic(req: dict[str, Any]) -> dict[str, Any]:
    """Translate an OpenAI `/v1/chat/completions` body into Anthropic `/v1/messages`."""
    system_parts: list[str] = []
    messages: list[dict[str, Any]] = []

    def push_blocks(role: str, blocks: list[dict[str, Any]]) -> None:
        if not blocks:
            return
        if messages and messages[-1]["role"] == role:
            messages[-1]["content"].extend(blocks)
        else:
            messages.append({"role": role, "content": blocks})

    for m in req.get("messages") or []:
        role = m.get("role", "user")
        content = m.get("content")
        text = content if isinstance(content, str) else json.dumps(content) if content is not None else ""
        if role == "system":
            if text:
                system_parts.append(text)
        elif role == "tool":
            push_blocks(
                "user",
                [
                    {
                        "type": "tool_result",
                        "tool_use_id": m.get("tool_call_id", ""),
                        "content": text,
                    }
                ],
            )
        elif role == "assistant":
            blocks: list[dict[str, Any]] = []
            if text:
                blocks.append({"type": "text", "text": text})
            for tc in m.get("tool_calls") or []:
                fn = tc.get("function") or {}
                raw_args = fn.get("arguments", "{}")
                try:
                    parsed = json.loads(raw_args) if isinstance(raw_args, str) else raw_args
                except (json.JSONDecodeError, TypeError):
                    parsed = {}
                if not isinstance(parsed, dict):
                    parsed = {}
                blocks.append(
                    {
                        "type": "tool_use",
                        "id": tc.get("id") or "toolu_0",
                        "name": fn.get("name", ""),
                        "input": parsed,
                    }
                )
            push_blocks("assistant", blocks)
        else:
            if text:
                push_blocks("user", [{"type": "text", "text": text}])

    body: dict[str, Any] = {
        "model": req.get("model", "claude-sonnet-4-5"),
        "max_tokens": int(req.get("max_tokens") or 8192),
        "messages": messages or [{"role": "user", "content": [{"type": "text", "text": "Hello"}]}],
        "stream": bool(req.get("stream", False)),
    }
    if system_parts:
        body["system"] = [
            {"type": "text", "text": "\n\n".join(system_parts), "cache_control": {"type": "ephemeral"}}
        ]
    tools: list[dict[str, Any]] = []
    for t in req.get("tools") or []:
        fn = t.get("function") or {}
        tools.append(
            {
                "name": fn.get("name", ""),
                "description": fn.get("description", ""),
                "input_schema": fn.get("parameters") or {"type": "object", "properties": {}},
            }
        )
    if tools:
        tools[-1]["cache_control"] = {"type": "ephemeral"}
        body["tools"] = tools
    return body


def openai_to_gemini(req: dict[str, Any]) -> dict[str, Any]:
    """Translate an OpenAI `/v1/chat/completions` body into Google Gemini `generateContent`."""
    system_parts: list[str] = []
    contents: list[dict[str, Any]] = []
    id_to_name: dict[str, str] = {}

    for m in req.get("messages") or []:
        role = m.get("role", "user")
        content = m.get("content")
        text = content if isinstance(content, str) else json.dumps(content) if content is not None else ""
        if role == "system":
            if text:
                system_parts.append(text)
        elif role == "assistant":
            parts: list[dict[str, Any]] = []
            if text:
                parts.append({"text": text})
            for tc in m.get("tool_calls") or []:
                fn = tc.get("function") or {}
                cid = tc.get("id", "")
                name = fn.get("name", "")
                if cid:
                    id_to_name[cid] = name
                raw_args = fn.get("arguments", "{}")
                try:
                    parsed = json.loads(raw_args) if isinstance(raw_args, str) else raw_args
                except (json.JSONDecodeError, TypeError):
                    parsed = {}
                parts.append({"functionCall": {"name": name, "args": parsed if isinstance(parsed, dict) else {}}})
            if parts:
                contents.append({"role": "model", "parts": parts})
        elif role == "tool":
            name = id_to_name.get(m.get("tool_call_id", ""), "tool")
            part = {"functionResponse": {"name": name, "response": {"output": text}}}
            if (
                contents
                and contents[-1]["role"] == "user"
                and contents[-1]["parts"]
                and all("functionResponse" in p for p in contents[-1]["parts"])
            ):
                contents[-1]["parts"].append(part)
            else:
                contents.append({"role": "user", "parts": [part]})
        else:
            if text:
                contents.append({"role": "user", "parts": [{"text": text}]})

    body: dict[str, Any] = {"contents": contents or [{"role": "user", "parts": [{"text": "Hello"}]}]}
    if system_parts:
        body["systemInstruction"] = {"parts": [{"text": "\n\n".join(system_parts)}]}
    decls = []
    for t in req.get("tools") or []:
        fn = t.get("function") or {}
        decls.append(
            {
                "name": fn.get("name", ""),
                "description": fn.get("description", ""),
                "parameters": fn.get("parameters") or {"type": "object", "properties": {}},
            }
        )
    if decls:
        body["tools"] = [{"functionDeclarations": decls}]
    return body


def _normalize_omp_model(model: str) -> str:
    if "/" in model or model.startswith("@"):
        return model
    if model.startswith("claude-"):
        return f"anthropic/{model}"
    return model


def _anthropic_sse_from_message(msg: dict[str, Any]) -> bytes:
    """Convert an Anthropic Messages JSON object into Anthropic Messages SSE frames."""
    usage = msg.get("usage") or {}
    in_tok = int(usage.get("input_tokens", 0))
    out_tok = int(usage.get("output_tokens", 0))
    cache_read = int(usage.get("cache_read_input_tokens", 0))
    cache_create = int(usage.get("cache_creation_input_tokens", 0))
    start_msg = {
        "id": msg.get("id", "msg_gw_1"),
        "type": "message",
        "role": "assistant",
        "content": [],
        "model": msg.get("model", "claude"),
        "stop_reason": None,
        "stop_sequence": None,
        "usage": {
            "input_tokens": in_tok,
            "cache_creation_input_tokens": cache_create,
            "cache_read_input_tokens": cache_read,
            "output_tokens": 1,
        },
    }
    frames: list[str] = [
        f"event: message_start\ndata: {json.dumps({'type': 'message_start', 'message': start_msg})}\n\n"
    ]
    for idx, blk in enumerate(msg.get("content") or []):
        btype = blk.get("type", "text")
        if btype == "text":
            frames.append(
                f"event: content_block_start\ndata: {json.dumps({'type': 'content_block_start', 'index': idx, 'content_block': {'type': 'text', 'text': ''}})}\n\n"
            )
            txt = blk.get("text", "")
            if txt:
                frames.append(
                    f"event: content_block_delta\ndata: {json.dumps({'type': 'content_block_delta', 'index': idx, 'delta': {'type': 'text_delta', 'text': txt}})}\n\n"
                )
            frames.append(
                f"event: content_block_stop\ndata: {json.dumps({'type': 'content_block_stop', 'index': idx})}\n\n"
            )
        elif btype == "thinking":
            frames.append(
                f"event: content_block_start\ndata: {json.dumps({'type': 'content_block_start', 'index': idx, 'content_block': {'type': 'thinking', 'thinking': ''}})}\n\n"
            )
            th = blk.get("thinking", "")
            if th:
                frames.append(
                    f"event: content_block_delta\ndata: {json.dumps({'type': 'content_block_delta', 'index': idx, 'delta': {'type': 'thinking_delta', 'thinking': th}})}\n\n"
                )
            frames.append(
                f"event: content_block_stop\ndata: {json.dumps({'type': 'content_block_stop', 'index': idx})}\n\n"
            )
        elif btype == "tool_use":
            cb = {"type": "tool_use", "id": blk.get("id", f"toolu_{idx}"), "name": blk.get("name", ""), "input": {}}
            frames.append(
                f"event: content_block_start\ndata: {json.dumps({'type': 'content_block_start', 'index': idx, 'content_block': cb})}\n\n"
            )
            partial = json.dumps(blk.get("input") or {})
            frames.append(
                f"event: content_block_delta\ndata: {json.dumps({'type': 'content_block_delta', 'index': idx, 'delta': {'type': 'input_json_delta', 'partial_json': partial}})}\n\n"
            )
            frames.append(
                f"event: content_block_stop\ndata: {json.dumps({'type': 'content_block_stop', 'index': idx})}\n\n"
            )
    frames.append(
        f"event: message_delta\ndata: {json.dumps({'type': 'message_delta', 'delta': {'stop_reason': msg.get('stop_reason', 'end_turn'), 'stop_sequence': None}, 'usage': {'output_tokens': out_tok}})}\n\n"
    )
    frames.append(f"event: message_stop\ndata: {json.dumps({'type': 'message_stop'})}\n\n")
    return "".join(frames).encode("utf-8")


def _openai_sse_from_result(
    model: str,
    text: str,
    tool_calls: list[dict[str, Any]],
    tokens_in: int,
    tokens_out: int,
) -> bytes:
    """Pack a completed text/tool_calls response into OpenAI SSE chunks."""
    chunks: list[bytes] = []
    if text:
        chunk = {
            "id": "gw-1",
            "object": "chat.completion.chunk",
            "model": model,
            "choices": [{"index": 0, "delta": {"role": "assistant", "content": text}, "finish_reason": None}],
        }
        chunks.append(f"data: {json.dumps(chunk)}\n\n".encode("utf-8"))
    if tool_calls:
        delta_calls = []
        for idx, tc in enumerate(tool_calls):
            delta_calls.append(
                {
                    "index": idx,
                    "id": tc.get("id", f"call_{idx}"),
                    "type": "function",
                    "function": {
                        "name": tc["name"],
                        "arguments": json.dumps(tc.get("args", {})),
                    },
                }
            )
        chunk = {
            "id": "gw-1",
            "object": "chat.completion.chunk",
            "model": model,
            "choices": [{"index": 0, "delta": {"tool_calls": delta_calls}, "finish_reason": None}],
        }
        chunks.append(f"data: {json.dumps(chunk)}\n\n".encode("utf-8"))
    finish = "tool_calls" if tool_calls else "stop"
    end_chunk = {
        "id": "gw-1",
        "object": "chat.completion.chunk",
        "model": model,
        "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
        "usage": {"prompt_tokens": tokens_in, "completion_tokens": tokens_out},
    }
    chunks.append(f"data: {json.dumps(end_chunk)}\n\n".encode("utf-8"))
    chunks.append(b"data: [DONE]\n\n")
    return b"".join(chunks)


def _openai_json_from_result(
    model: str,
    text: str,
    tool_calls: list[dict[str, Any]],
    tokens_in: int,
    tokens_out: int,
) -> dict[str, Any]:
    msg: dict[str, Any] = {"role": "assistant", "content": text or None}
    if tool_calls:
        msg["tool_calls"] = [
            {
                "id": tc.get("id", f"call_{idx}"),
                "type": "function",
                "function": {"name": tc["name"], "arguments": json.dumps(tc.get("args", {}))},
            }
            for idx, tc in enumerate(tool_calls)
        ]
    return {
        "id": "gw-1",
        "object": "chat.completion",
        "model": model,
        "choices": [{"index": 0, "message": msg, "finish_reason": "tool_calls" if tool_calls else "stop"}],
        "usage": {"prompt_tokens": tokens_in, "completion_tokens": tokens_out},
    }


def _percentile(values: list[int], pct: float) -> int:
    if not values:
        return 0
    s = sorted(values)
    idx = min(len(s) - 1, max(0, int(round((len(s) - 1) * pct))))
    return s[idx]


class GatewayServer:
    """Loopback OpenAI-compatible model gateway with Tern-style Unix control socket."""

    def __init__(
        self,
        host: str = "127.0.0.1",
        port: int = 0,
        default_target: RouteTarget | None = None,
        routes: dict[str, RouteTarget] | None = None,
        control_path: Path | None = None,
        trace_path: Path | None = None,
    ) -> None:
        self.host = host
        self.port = port
        self.default_target = default_target or _default_target("openai")
        self.routes: dict[str, RouteTarget] = dict(routes or {})
        self.control_path = control_path
        self.trace_path = trace_path
        self._lock = threading.Lock()
        self._started = time.monotonic()
        self._traces: list[dict[str, Any]] = []
        self._stop_event = threading.Event()
        self._httpd: ThreadingHTTPServer | None = None
        self._ctl_sock: socket.socket | None = None
        self._threads: list[threading.Thread] = []
        self._omp_proc: subprocess.Popen[str] | None = None
        self._omp_lock = threading.Lock()
        self._omp_req_id = 0
        self._gem_call_seq = 0

    def _next_gemini_call_id(self) -> str:
        with self._lock:
            self._gem_call_seq += 1
            seq = self._gem_call_seq
        return f"gem_{seq}_{uuid.uuid4().hex[:8]}"

    def resolve_route(self, model: str) -> RouteTarget:
        with self._lock:
            # Longest prefix match wins.
            for prefix in sorted(self.routes, key=len, reverse=True):
                if model.startswith(prefix):
                    return self.routes[prefix]
            return self.default_target

    def record(self, entry: dict[str, Any]) -> None:
        with self._lock:
            self._traces.append(entry)
            if len(self._traces) > 500:
                self._traces = self._traces[-500:]
            if self.trace_path:
                self.trace_path.parent.mkdir(parents=True, exist_ok=True)
                with self.trace_path.open("a", encoding="utf-8") as f:
                    f.write(json.dumps(entry) + "\n")

    def status_snapshot(self) -> dict[str, Any]:
        with self._lock:
            latencies = [int(t.get("latency_ms", 0)) for t in self._traces]
            return {
                "ok": True,
                "url": self.base_url,
                "uptime_s": round(time.monotonic() - self._started, 2),
                "default_backend": self.default_target.backend,
                "default_upstream": self.default_target.upstream,
                "routes": {
                    k: {"backend": v.backend, "upstream": v.upstream, "model_override": v.model_override}
                    for k, v in self.routes.items()
                },
                "requests": len(self._traces),
                "errors": sum(1 for t in self._traces if int(t.get("status", 200)) >= 400),
                "tokens_in": sum(int(t.get("tokens_in", 0)) for t in self._traces),
                "tokens_out": sum(int(t.get("tokens_out", 0)) for t in self._traces),
                "p50_ms": _percentile(latencies, 0.50),
                "p95_ms": _percentile(latencies, 0.95),
            }

    def stats_by_model(self) -> dict[str, Any]:
        with self._lock:
            grouped: dict[str, dict[str, Any]] = {}
            for t in self._traces:
                m = str(t.get("model", "unknown"))
                g = grouped.setdefault(
                    m,
                    {"requests": 0, "errors": 0, "tokens_in": 0, "tokens_out": 0, "latencies": []},
                )
                g["requests"] += 1
                if int(t.get("status", 200)) >= 400:
                    g["errors"] += 1
                g["tokens_in"] += int(t.get("tokens_in", 0))
                g["tokens_out"] += int(t.get("tokens_out", 0))
                g["latencies"].append(int(t.get("latency_ms", 0)))
            out = {}
            for m, g in grouped.items():
                lats = g.pop("latencies")
                g["avg_ms"] = round(sum(lats) / len(lats), 1) if lats else 0.0
                g["p95_ms"] = _percentile(lats, 0.95)
                out[m] = g
            return {"ok": True, "models": out}

    def handle_ctl(self, cmd: dict[str, Any]) -> dict[str, Any]:
        op = cmd.get("cmd", "")
        if op == "status":
            return self.status_snapshot()
        if op == "stats":
            return self.stats_by_model()
        if op == "dump":
            n = int(cmd.get("limit") or 20)
            with self._lock:
                return {"ok": True, "traces": self._traces[-n:]}
        if op == "route":
            prefix = str(cmd.get("prefix", ""))
            backend = str(cmd.get("backend", "openai"))
            upstream = str(cmd.get("upstream", ""))
            cli_bin_override = str(cmd.get("cli_bin", ""))
            target = _default_target(
                backend,
                upstream=upstream,
                api_key=str(cmd.get("api_key", "")),
            )
            if target.backend == "cli":
                if (
                    cli_bin_override
                    or target.cli_kind not in ALLOWED_CLI_BINS
                    or target.cli_bin not in ALLOWED_CLI_BINS
                ):
                    return {
                        "ok": False,
                        "error": (
                            "cli route binary/kind must be one of "
                            f"{sorted(ALLOWED_CLI_BINS)} without path overrides"
                        ),
                    }
            target.model_override = str(cmd.get("model", ""))
            with self._lock:
                if prefix:
                    self.routes[prefix] = target
                else:
                    self.default_target = target
            return {"ok": True, "prefix": prefix or "*", "backend": target.backend}
        if op == "stop":
            threading.Thread(target=self.stop, daemon=True).start()
            return {"ok": True, "stopping": True}
        return {"ok": False, "error": f"unknown ctl command `{op}`"}

    @property
    def base_url(self) -> str:
        return f"http://{self.host}:{self.port}/v1"

    def _call_omp_stdio(
        self, path: str, body: dict[str, Any] | None = None, method: str = "POST"
    ) -> tuple[int, dict[str, Any]]:
        with self._omp_lock:
            if self._omp_proc is None or self._omp_proc.poll() is not None:
                omp_bin = shutil.which("omp") or "omp"
                try:
                    self._omp_proc = subprocess.Popen(
                        [omp_bin, "auth-gateway", "stdio"],
                        stdin=subprocess.PIPE,
                        stdout=subprocess.PIPE,
                        stderr=subprocess.DEVNULL,
                        text=True,
                        bufsize=1,
                    )
                except OSError as e:
                    return 502, {"error": {"message": f"failed to launch omp auth-gateway: {e}"}}
            assert self._omp_proc.stdin is not None and self._omp_proc.stdout is not None
            self._omp_req_id += 1
            req_id = self._omp_req_id
            req_frame: dict[str, Any] = {"id": req_id, "method": method, "path": path}
            if body is not None:
                req_frame["body"] = {**body, "stream": False}
            try:
                self._omp_proc.stdin.write(json.dumps(req_frame) + "\n")
                self._omp_proc.stdin.flush()
            except OSError as e:
                return 502, {"error": {"message": f"omp auth-gateway stdio write failed: {e}"}}
            # Skip startup banners (e.g. `{"ready":true,"version":...}`) until matching `id`.
            while True:
                line = self._omp_proc.stdout.readline()
                if not line:
                    return 502, {"error": {"message": "omp auth-gateway stdio closed unexpectedly"}}
                line = line.strip()
                if not line:
                    continue
                try:
                    resp = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if resp.get("id") != req_id:
                    continue
                status = int(resp.get("status", 200))
                payload = resp.get("body", resp)
                if isinstance(payload, str):
                    try:
                        payload = json.loads(payload)
                    except json.JSONDecodeError:
                        payload = {"error": {"message": payload}}
                return status, payload if isinstance(payload, dict) else {"data": payload}

    def _dispatch_chat(
        self, req_body: dict[str, Any], target: RouteTarget
    ) -> tuple[int, str, bytes, int, int]:
        """Return (status_code, content_type, body_bytes, tokens_in, tokens_out)."""
        model = target.model_override or str(req_body.get("model", "default"))
        stream = bool(req_body.get("stream", False))
        forwarded = {**req_body, "model": model}

        if target.backend == "mock":
            msgs = req_body.get("messages") or []
            last_user = next((m.get("content", "") for m in reversed(msgs) if m.get("role") == "user"), "")
            reply_text = f"mock-gateway({model}): {str(last_user)[:80]}"
            if stream:
                return 200, "text/event-stream", _openai_sse_from_result(model, reply_text, [], 64, 16), 64, 16
            payload = _openai_json_from_result(model, reply_text, [], 64, 16)
            return 200, "application/json", json.dumps(payload).encode("utf-8"), 64, 16

        if target.backend == "openai":
            url = f"{target.upstream.rstrip('/')}/chat/completions"
            headers = {"Content-Type": "application/json"}
            if target.api_key:
                headers["Authorization"] = f"Bearer {target.api_key}"
            http_req = urllib.request.Request(
                url, data=json.dumps(forwarded).encode("utf-8"), headers=headers, method="POST"
            )
            try:
                with urllib.request.urlopen(http_req, timeout=180) as resp:
                    raw = resp.read()
                    ct = resp.headers.get("Content-Type", "application/json")
                    tin, tout = _extract_usage_from_openai_bytes(raw)
                    return resp.status, ct, raw, tin, tout
            except urllib.error.HTTPError as e:
                raw = e.read()
                return e.code, "application/json", raw, 0, 0
            except (urllib.error.URLError, TimeoutError, OSError) as e:
                return 502, "application/json", json.dumps({"error": {"message": str(e)}}).encode("utf-8"), 0, 0

        if target.backend == "anthropic":
            ant_body = openai_to_anthropic({**forwarded, "stream": False})
            base = target.upstream.rstrip("/")
            url = base if base.endswith("/messages") else (f"{base}/messages" if base.endswith("/v1") else f"{base}/v1/messages")
            headers = {
                "Content-Type": "application/json",
                "anthropic-version": "2023-06-01",
            }
            if target.api_key:
                headers["x-api-key"] = target.api_key
            http_req = urllib.request.Request(
                url, data=json.dumps(ant_body).encode("utf-8"), headers=headers, method="POST"
            )
            try:
                with urllib.request.urlopen(http_req, timeout=180) as resp:
                    data = json.loads(resp.read().decode("utf-8"))
            except urllib.error.HTTPError as e:
                return e.code, "application/json", e.read(), 0, 0
            except (urllib.error.URLError, TimeoutError, OSError, json.JSONDecodeError, UnicodeDecodeError) as e:
                return 502, "application/json", json.dumps({"error": {"message": str(e)}}).encode("utf-8"), 0, 0
            text_parts: list[str] = []
            tool_calls: list[dict[str, Any]] = []
            for blk in data.get("content") or []:
                if blk.get("type") == "text":
                    text_parts.append(blk.get("text", ""))
                elif blk.get("type") == "tool_use":
                    tool_calls.append(
                        {"id": blk.get("id", ""), "name": blk.get("name", ""), "args": blk.get("input", {})}
                    )
            usage = data.get("usage") or {}
            tin = int(usage.get("input_tokens", 0)) + int(usage.get("cache_read_input_tokens", 0)) + int(usage.get("cache_creation_input_tokens", 0))
            tout = int(usage.get("output_tokens", 0))
            text = "".join(text_parts)
            if stream:
                return 200, "text/event-stream", _openai_sse_from_result(model, text, tool_calls, tin, tout), tin, tout
            payload = _openai_json_from_result(model, text, tool_calls, tin, tout)
            return 200, "application/json", json.dumps(payload).encode("utf-8"), tin, tout

        if target.backend == "gemini":
            gem_body = openai_to_gemini(forwarded)
            base = target.upstream.rstrip("/")
            url = f"{base}/models/{model}:generateContent"
            headers = {"Content-Type": "application/json"}
            if target.api_key:
                headers["x-goog-api-key"] = target.api_key
            http_req = urllib.request.Request(
                url,
                data=json.dumps(gem_body).encode("utf-8"),
                headers=headers,
                method="POST",
            )
            try:
                with urllib.request.urlopen(http_req, timeout=180) as resp:
                    data = json.loads(resp.read().decode("utf-8"))
            except urllib.error.HTTPError as e:
                return e.code, "application/json", e.read(), 0, 0
            except (urllib.error.URLError, TimeoutError, OSError, json.JSONDecodeError, UnicodeDecodeError) as e:
                return 502, "application/json", json.dumps({"error": {"message": str(e)}}).encode("utf-8"), 0, 0
            text_parts = []
            tool_calls = []
            cands = data.get("candidates") or []
            if cands:
                for part in (cands[0].get("content") or {}).get("parts") or []:
                    if "text" in part:
                        text_parts.append(part["text"])
                    elif "functionCall" in part:
                        fc = part["functionCall"]
                        tool_calls.append(
                            {
                                "id": self._next_gemini_call_id(),
                                "name": fc.get("name", ""),
                                "args": fc.get("args", {}),
                            }
                        )
            um = data.get("usageMetadata") or {}
            tin = int(um.get("promptTokenCount", 0))
            tout = int(um.get("candidatesTokenCount", 0))
            text = "".join(text_parts)
            if stream:
                return 200, "text/event-stream", _openai_sse_from_result(model, text, tool_calls, tin, tout), tin, tout
            payload = _openai_json_from_result(model, text, tool_calls, tin, tout)
            return 200, "application/json", json.dumps(payload).encode("utf-8"), tin, tout

        if target.backend == "omp":
            omp_model = _normalize_omp_model(model)
            status, payload = self._call_omp_stdio("/v1/chat/completions", {**forwarded, "model": omp_model})
            if status >= 400:
                return status, "application/json", json.dumps(payload).encode("utf-8"), 0, 0
            u = payload.get("usage") or {}
            tin = int(u.get("prompt_tokens", 0))
            tout = int(u.get("completion_tokens", 0))
            if stream:
                choice = (payload.get("choices") or [{}])[0]
                msg = choice.get("message") or {}
                tcs = []
                for tc in msg.get("tool_calls") or []:
                    fn = tc.get("function") or {}
                    raw_args = fn.get("arguments", "{}")
                    try:
                        parsed = json.loads(raw_args) if isinstance(raw_args, str) else raw_args
                    except (json.JSONDecodeError, TypeError):
                        parsed = {}
                    if not isinstance(parsed, dict):
                        parsed = {}
                    tcs.append({"id": tc.get("id", ""), "name": fn.get("name", ""), "args": parsed})
                raw = _openai_sse_from_result(model, msg.get("content") or "", tcs, tin, tout)
                return 200, "text/event-stream", raw, tin, tout
            return 200, "application/json", json.dumps(payload).encode("utf-8"), tin, tout

        if target.backend == "cli":
            # Raw single-shot text completion via installed CLI (tools disabled).
            transcript = "\n".join(
                f"[{m.get('role', 'user')}]: {m.get('content', '')}" for m in (req_body.get("messages") or [])
            )
            bin_path = target.cli_bin or target.cli_kind
            if target.cli_kind == "claude":
                cmd = [bin_path, "-p", transcript, "--tools", "", "--output-format", "json"]
                if model and model != "default":
                    cmd.extend(["--model", model])
            else:
                cmd = [bin_path, "-p", "--no-tools", "--mode", "json", transcript]
            try:
                proc = subprocess.run(cmd, capture_output=True, text=True, timeout=180)
            except (subprocess.TimeoutExpired, OSError) as e:
                return 502, "application/json", json.dumps({"error": {"message": str(e)}}).encode("utf-8"), 0, 0
            if proc.returncode != 0:
                err_payload = {"error": {"message": (proc.stderr or proc.stdout).strip()[:500]}}
                return 502, "application/json", json.dumps(err_payload).encode("utf-8"), 0, 0
            text = proc.stdout.strip()
            tin = tout = 0
            try:
                parsed = json.loads(text)
                if isinstance(parsed, dict) and "result" in parsed:
                    text = str(parsed["result"])
                    u = parsed.get("usage") or {}
                    tin = int(u.get("input_tokens", 0))
                    tout = int(u.get("output_tokens", 0))
            except json.JSONDecodeError:
                pass
            if stream:
                return 200, "text/event-stream", _openai_sse_from_result(model, text, [], tin, tout), tin, tout
            payload = _openai_json_from_result(model, text, [], tin, tout)
            return 200, "application/json", json.dumps(payload).encode("utf-8"), tin, tout

        return 400, "application/json", json.dumps({"error": {"message": f"unknown backend {target.backend}"}}).encode(), 0, 0

    def _dispatch_anthropic_messages(
        self, req_body: dict[str, Any], target: RouteTarget
    ) -> tuple[int, str, bytes, int, int]:
        """Handle Anthropic `/v1/messages` requests (for Claude CLI & native `agentcore --api anthropic`)."""
        model = target.model_override or str(req_body.get("model", "anthropic/claude-haiku-4-5"))
        stream = bool(req_body.get("stream", False))

        if target.backend == "mock":
            msg = {
                "id": "msg_mock_1",
                "type": "message",
                "role": "assistant",
                "model": model,
                "content": [{"type": "text", "text": f"mock-anthropic({model})"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 40, "output_tokens": 12},
            }
            if stream:
                return 200, "text/event-stream", _anthropic_sse_from_message(msg), 40, 12
            return 200, "application/json", json.dumps(msg).encode("utf-8"), 40, 12

        if target.backend == "omp":
            omp_model = _normalize_omp_model(model)
            # Strip client-only fields that some Anthropic proxies reject when forwarding non-stream.
            forwarded = {**req_body, "model": omp_model, "stream": False}
            status, payload = self._call_omp_stdio("/v1/messages", forwarded)
            if status >= 400:
                return status, "application/json", json.dumps(payload).encode("utf-8"), 0, 0
            u = payload.get("usage") or {}
            tin = (
                int(u.get("input_tokens", 0))
                + int(u.get("cache_read_input_tokens", 0))
                + int(u.get("cache_creation_input_tokens", 0))
            )
            tout = int(u.get("output_tokens", 0))
            if stream:
                return 200, "text/event-stream", _anthropic_sse_from_message(payload), tin, tout
            return 200, "application/json", json.dumps(payload).encode("utf-8"), tin, tout

        if target.backend == "anthropic":
            base = target.upstream.rstrip("/")
            url = base if base.endswith("/messages") else (f"{base}/messages" if base.endswith("/v1") else f"{base}/v1/messages")
            headers = {"Content-Type": "application/json", "anthropic-version": "2023-06-01"}
            if target.api_key:
                headers["x-api-key"] = target.api_key
            http_req = urllib.request.Request(
                url, data=json.dumps({**req_body, "model": model}).encode("utf-8"), headers=headers, method="POST"
            )
            try:
                with urllib.request.urlopen(http_req, timeout=180) as resp:
                    raw = resp.read()
                    ct = resp.headers.get("Content-Type", "application/json")
                    tin, tout = _extract_usage_from_openai_bytes(raw)
                    return resp.status, ct, raw, tin, tout
            except urllib.error.HTTPError as e:
                return e.code, "application/json", e.read(), 0, 0
            except (urllib.error.URLError, TimeoutError, OSError) as e:
                return 502, "application/json", json.dumps({"error": {"message": str(e)}}).encode("utf-8"), 0, 0

        return 400, "application/json", json.dumps({"error": {"message": f"/v1/messages unsupported on backend {target.backend}"}}).encode(), 0, 0

    def start(self) -> None:
        gw = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, fmt: str, *args: Any) -> None:
                return

            def _send(self, code: int, content_type: str, body: bytes) -> None:
                self.send_response(code)
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close")
                self.end_headers()
                try:
                    self.wfile.write(body)
                except (BrokenPipeError, ConnectionResetError, OSError):
                    pass

            def do_GET(self) -> None:
                if self.path == "/health":
                    self._send(200, "application/json", json.dumps(gw.status_snapshot()).encode("utf-8"))
                    return
                if self.path.rstrip("/") in ("/v1/models", "/models"):
                    if gw.default_target.backend == "omp":
                        code, payload = gw._call_omp_stdio("/v1/models", body=None, method="GET")
                        self._send(code, "application/json", json.dumps(payload).encode("utf-8"))
                        return
                    models = [{"id": k, "object": "model"} for k in gw.routes] or [
                        {"id": gw.default_target.model_override or "default", "object": "model"}
                    ]
                    self._send(200, "application/json", json.dumps({"object": "list", "data": models}).encode("utf-8"))
                    return
                self._send(404, "application/json", b'{"error":"not found"}')

            def do_POST(self) -> None:
                t0 = time.monotonic()
                try:
                    n = int(self.headers.get("Content-Length", "0"))
                    if n < 0:
                        raise ValueError("negative Content-Length")
                except ValueError as e:
                    err = json.dumps({"error": {"message": f"invalid Content-Length: {e}"}}).encode("utf-8")
                    gw.record(
                        {
                            "ts": round(time.time(), 3),
                            "path": self.path,
                            "model": "unknown",
                            "backend": gw.default_target.backend,
                            "status": 400,
                            "latency_ms": int((time.monotonic() - t0) * 1000),
                            "tokens_in": 0,
                            "tokens_out": 0,
                        }
                    )
                    self._send(400, "application/json", err)
                    return
                raw = self.rfile.read(n)
                try:
                    body = json.loads(raw.decode("utf-8"))
                    if not isinstance(body, dict):
                        raise ValueError("request body must be a JSON object")
                except (UnicodeDecodeError, json.JSONDecodeError, ValueError) as e:
                    err = json.dumps({"error": {"message": str(e)}}).encode("utf-8")
                    gw.record(
                        {
                            "ts": round(time.time(), 3),
                            "path": self.path,
                            "model": "unknown",
                            "backend": gw.default_target.backend,
                            "status": 400,
                            "latency_ms": int((time.monotonic() - t0) * 1000),
                            "tokens_in": 0,
                            "tokens_out": 0,
                        }
                    )
                    self._send(400, "application/json", err)
                    return
                clean_path = self.path.split("?", 1)[0].rstrip("/")
                if clean_path.endswith("/messages/count_tokens"):
                    est = max(1, len(raw) // 4)
                    self._send(200, "application/json", json.dumps({"input_tokens": est}).encode("utf-8"))
                    return
                model = str(body.get("model", "default"))
                target = gw.resolve_route(model)

                try:
                    if clean_path.endswith("/messages"):
                        code, ct, out_raw, tin, tout = gw._dispatch_anthropic_messages(body, target)
                    elif clean_path.endswith("/responses") and target.backend == "openai":
                        url = f"{target.upstream.rstrip('/')}/responses"
                        headers = {"Content-Type": "application/json"}
                        if target.api_key:
                            headers["Authorization"] = f"Bearer {target.api_key}"
                        req = urllib.request.Request(url, data=raw, headers=headers, method="POST")
                        try:
                            with urllib.request.urlopen(req, timeout=180) as resp:
                                out_raw = resp.read()
                                code = resp.status
                                ct = resp.headers.get("Content-Type", "application/json")
                        except urllib.error.HTTPError as e:
                            out_raw = e.read()
                            code = e.code
                            ct = "application/json"
                        tin, tout = _extract_usage_from_openai_bytes(out_raw)
                    else:
                        code, ct, out_raw, tin, tout = gw._dispatch_chat(body, target)
                except (
                    urllib.error.URLError,
                    TimeoutError,
                    OSError,
                    subprocess.TimeoutExpired,
                    json.JSONDecodeError,
                ) as e:
                    code = 502
                    ct = "application/json"
                    out_raw = json.dumps({"error": {"message": str(e)}}).encode("utf-8")
                    tin = tout = 0

                lat_ms = int((time.monotonic() - t0) * 1000)
                gw.record(
                    {
                        "ts": round(time.time(), 3),
                        "path": self.path,
                        "model": model,
                        "backend": target.backend,
                        "status": code,
                        "latency_ms": lat_ms,
                        "tokens_in": tin,
                        "tokens_out": tout,
                    }
                )
                self._send(code, ct, out_raw)

        self._httpd = ThreadingHTTPServer((self.host, self.port), Handler)
        self.port = int(self._httpd.server_address[1])
        t_http = threading.Thread(target=self._httpd.serve_forever, daemon=True)
        t_http.start()
        self._threads.append(t_http)

        if self.control_path:
            if self.control_path.exists():
                self.control_path.unlink()
            self.control_path.parent.mkdir(parents=True, exist_ok=True)
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            old_umask = os.umask(0o177)
            try:
                sock.bind(str(self.control_path))
            finally:
                os.umask(old_umask)
            os.chmod(self.control_path, 0o600)
            sock.listen(16)
            sock.settimeout(0.25)
            self._ctl_sock = sock
            t_ctl = threading.Thread(target=self._serve_ctl, daemon=True)
            t_ctl.start()
            self._threads.append(t_ctl)

    def _serve_ctl(self) -> None:
        assert self._ctl_sock is not None
        while not self._stop_event.is_set():
            try:
                conn, _ = self._ctl_sock.accept()
            except TimeoutError:
                continue
            except OSError:
                break
            with conn:
                try:
                    conn.settimeout(5.0)
                    data = conn.recv(65536).decode("utf-8").strip()
                    req = json.loads(data) if data else {}
                    resp = self.handle_ctl(req)
                except Exception as e:
                    resp = {"ok": False, "error": str(e)}
                try:
                    conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                except (BrokenPipeError, OSError):
                    pass

    def wait_forever(self) -> None:
        try:
            while not self._stop_event.is_set():
                time.sleep(0.2)
        except KeyboardInterrupt:
            self.stop()

    def stop(self) -> None:
        self._stop_event.set()
        if self._httpd:
            self._httpd.shutdown()
            self._httpd.server_close()
            self._httpd = None
        if self._ctl_sock:
            try:
                self._ctl_sock.close()
            except OSError:
                pass
            self._ctl_sock = None
        if self.control_path and self.control_path.exists():
            try:
                self.control_path.unlink()
            except OSError:
                pass
        if self._omp_proc and self._omp_proc.poll() is None:
            self._omp_proc.terminate()
            self._omp_proc = None


def send_ctl(control_path: Path, payload: dict[str, Any], timeout: float = 5.0) -> dict[str, Any]:
    """Send one JSON command to a running GatewayServer over its Unix control socket."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(timeout)
        s.connect(str(control_path))
        s.sendall((json.dumps(payload) + "\n").encode("utf-8"))
        chunks: list[bytes] = []
        while True:
            part = s.recv(65536)
            if not part:
                break
            chunks.append(part)
            if b"\n" in part:
                break
        return json.loads(b"".join(chunks).decode("utf-8").strip())


def _usage_from_obj(obj: Any, tin: int, tout: int) -> tuple[int, int]:
    if not isinstance(obj, dict):
        return tin, tout
    u = obj.get("usage")
    if not isinstance(u, dict):
        resp_obj = obj.get("response")
        if isinstance(resp_obj, dict):
            u = resp_obj.get("usage")
    if not isinstance(u, dict):
        msg_obj = obj.get("message")
        if isinstance(msg_obj, dict):
            u = msg_obj.get("usage")
    if isinstance(u, dict):
        if u.get("prompt_tokens") is not None:
            tin = int(u["prompt_tokens"])
        elif any(k in u for k in ("input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens")):
            in_total = (
                int(u.get("input_tokens") or 0)
                + int(u.get("cache_read_input_tokens") or 0)
                + int(u.get("cache_creation_input_tokens") or 0)
            )
            if in_total or tin == 0:
                tin = in_total
        out_val = u.get("completion_tokens")
        if out_val is None:
            out_val = u.get("output_tokens")
        if out_val is not None:
            tout = int(out_val)
    return tin, tout


def _extract_usage_from_openai_bytes(raw: bytes) -> tuple[int, int]:
    tin = tout = 0
    text = raw.decode("utf-8", errors="ignore")
    stripped = text.strip()
    if stripped.startswith("{"):
        try:
            obj = json.loads(stripped)
            return _usage_from_obj(obj, tin, tout)
        except json.JSONDecodeError:
            pass
    for line in text.splitlines():
        s = line.strip()
        if s.startswith("data:"):
            s = s[5:].strip()
        if not s or s == "[DONE]" or not s.startswith("{"):
            continue
        try:
            obj = json.loads(s)
        except json.JSONDecodeError:
            continue
        tin, tout = _usage_from_obj(obj, tin, tout)
    return tin, tout
