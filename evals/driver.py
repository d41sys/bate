"""Drives the real compiled `agentcore` binary (or `agentcore acp`) for one EvalTask.

Speaks Bate's exact stdin/stdout JSON-lines protocol (`proto::Op` / `proto::Event`),
recording every frame to `trace.jsonl` so `analyze.py` can compute trajectory metrics,
failure taxonomy, and `evalkit`-compatible `results.jsonl`.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

from tasks import EvalTask


class _MockSSE:
    """In-process OpenAI-compatible SSE mock server for `--mock` harness self-testing."""

    def __init__(self, turns: list[list[dict]]) -> None:
        self._turns = list(turns)
        self._idx = 0
        self._lock = threading.Lock()
        self.requests: list[dict] = []
        parent = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, _fmt: str, *_args: Any) -> None:
                return

            def do_POST(self) -> None:
                length = int(self.headers.get("Content-Length", "0"))
                raw = self.rfile.read(length)
                try:
                    req = json.loads(raw.decode("utf-8"))
                except Exception:
                    req = {}
                with parent._lock:
                    parent.requests.append(req)
                    if parent._idx < len(parent._turns):
                        step = parent._turns[parent._idx]
                        parent._idx += 1
                    else:
                        step = [{"text": "Done."}]

                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Connection", "close")
                self.end_headers()

                chunks: list[dict] = []
                tool_idx = 0
                for item in step:
                    if "tool" in item:
                        chunks.append(
                            {
                                "choices": [
                                    {
                                        "index": 0,
                                        "delta": {
                                            "tool_calls": [
                                                {
                                                    "index": tool_idx,
                                                    "id": item["id"],
                                                    "type": "function",
                                                    "function": {
                                                        "name": item["tool"],
                                                        "arguments": json.dumps(item["args"]),
                                                    },
                                                }
                                            ]
                                        },
                                    }
                                ]
                            }
                        )
                        tool_idx += 1
                    elif "text" in item:
                        chunks.append({"choices": [{"index": 0, "delta": {"content": item["text"]}}]})
                chunks.append({"choices": [], "usage": {"prompt_tokens": 250, "completion_tokens": 40}})

                for ch in chunks:
                    self.wfile.write(f"data: {json.dumps(ch)}\n\n".encode("utf-8"))
                self.wfile.write(b"data: [DONE]\n\n")
                self.wfile.flush()

        self._server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        host, port = self._server.server_address
        self.url = f"http://{host}:{port}/v1"
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()

    def close(self) -> None:
        self._server.shutdown()
        self._server.server_close()


def run_trial(
    task: EvalTask,
    trial_dir: Path,
    *,
    engine_bin: Path,
    model_url: str | None,
    model_name: str,
    api_key: str | None = None,
    api_style: str | None = None,
    fallback_model: str | None = None,
    steps: int = 60,
    timeout_s: int = 180,
    check: bool = False,
    context: int | None = None,
    mock: bool = False,
    acp_command: list[str] | None = None,
    cli_command: list[str] | None = None,
    env_overrides: dict[str, str] | None = None,
) -> dict[str, Any]:
    """Run one isolated trial of `task` and return a structured result dict."""
    work_dir = trial_dir / "work"
    bot_dir = trial_dir / "bot"
    work_dir.mkdir(parents=True, exist_ok=True)
    bot_dir.mkdir(parents=True, exist_ok=True)
    task.setup(work_dir, bot_dir)

    mock_server: _MockSSE | None = None
    if mock:
        assert task.mock_plan is not None, f"task {task.id} has no mock_plan"
        mock_server = _MockSSE(task.mock_plan(work_dir, bot_dir))
        effective_url = mock_server.url
        effective_model = "mock-oracle"
    else:
        assert model_url or acp_command or cli_command, (
            "either --url, --gateway, --mock, --acp, or --cli is required"
        )
        effective_url = model_url or ""
        effective_model = model_name

    effective_context = task.context_window or context or 128_000
    trace_path = trial_dir / "trace.jsonl"
    stderr_path = trial_dir / "engine.stderr"

    cmd = [str(engine_bin)]
    if acp_command:
        cmd.extend(["acp", *acp_command])
    elif cli_command:
        cmd.extend(["cli", *cli_command])

    env = os.environ.copy()
    env["BATE_WORK_DIR"] = str(work_dir)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    if env_overrides:
        env.update(env_overrides)
    if task.needs_mcp:
        env["EVAL_MCP_LEDGER"] = str(work_dir / "mcp_credits.jsonl")

    started = time.monotonic()
    timed_out = False
    turn_reasons: list[str] = []
    turn_errors: list[str] = []
    events_log: list[dict[str, Any]] = []

    try:
        with stderr_path.open("wb") as err_f:
            proc = subprocess.Popen(
                cmd,
                cwd=bot_dir,
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=err_f,
                text=True,
                bufsize=1,
            )

        assert proc.stdin is not None and proc.stdout is not None
        req_n = 0

        def send(op: dict[str, Any]) -> None:
            nonlocal req_n
            req_n += 1
            frame = {"id": f"e{req_n}", **op}
            proc.stdin.write(json.dumps(frame) + "\n")
            proc.stdin.flush()

        def watch_timeout() -> None:
            nonlocal timed_out
            if proc.poll() is None:
                timed_out = True
                try:
                    send({"type": "abort"})
                except Exception:
                    pass
                time.sleep(2)
                if proc.poll() is None:
                    proc.kill()

        timer = threading.Timer(timeout_s, watch_timeout)
        timer.daemon = True
        timer.start()

        turn_idx = 0
        pending_prompt_idx: int | None = None
        start_req_id: str | None = None
        mcp_script = Path(__file__).resolve().parent / "mock_mcp.py"

        def send_prompt(idx: int) -> None:
            turn = task.turns[idx]
            prompt_op: dict[str, Any] = {
                "type": "prompt",
                "nonce": f"n{idx + 1}",
                "text": turn.prompt,
            }
            if check:
                prompt_op["check"] = True
            send(prompt_op)

        def start_session_and_prompt(idx: int) -> None:
            nonlocal pending_prompt_idx, start_req_id
            turn = task.turns[idx]
            if idx == 0 or turn.new_session:
                if task.needs_mcp:
                    send(
                        {
                            "type": "connectors",
                            "connectors": [
                                {
                                    "name": "eval_store",
                                    "enabled": True,
                                    "transport": {
                                        "type": "stdio",
                                        "command": sys.executable,
                                        "args": [str(mcp_script)],
                                    },
                                }
                            ],
                        }
                    )
                if not acp_command and not cli_command:
                    send({"type": "set_model", "model": effective_model})
                    if fallback_model:
                        send({"type": "fallback_model", "model": fallback_model})
                    send({"type": "step_limit", "steps": steps})
                elif cli_command and effective_model and effective_model != "default":
                    send({"type": "set_model", "model": effective_model})
                pending_prompt_idx = idx
                send({"type": "start", "bot": f"eval-{task.id}"})
                start_req_id = f"e{req_n}"
                return
            send_prompt(idx)

        with trace_path.open("w", encoding="utf-8") as trace_f:
            for line in proc.stdout:
                line = line.strip()
                if not line:
                    continue
                trace_f.write(line + "\n")
                try:
                    ev = json.loads(line)
                except json.JSONDecodeError:
                    continue
                events_log.append(ev)
                et = ev.get("type")

                if et == "ready":
                    start_session_and_prompt(0)
                elif et == "session":
                    if pending_prompt_idx is not None:
                        idx = pending_prompt_idx
                        pending_prompt_idx = None
                        start_req_id = None
                        send_prompt(idx)
                elif et == "response" and ev.get("error") and ev.get("id") == start_req_id:
                    turn_reasons.append("error")
                    turn_errors.append(str(ev.get("error")))
                    break
                elif et == "token":
                    tok: dict[str, Any] = {
                        "type": "token",
                        "request": ev["request"],
                        "url": effective_url,
                        "model": effective_model,
                        "context": effective_context,
                    }
                    if api_key:
                        tok["key"] = api_key
                    if api_style:
                        tok["api"] = api_style
                    send(tok)
                elif et == "question":
                    options = ev.get("options") or ["Approve", "Deny"]
                    target = str(ev.get("target") or "")
                    kind = str(ev.get("kind") or "")
                    deny = bool(ev.get("secret")) or (
                        kind == "run"
                        and any(bad in target for bad in task.deny_substrings)
                    )
                    if deny:
                        choice = "Deny" if "Deny" in options else options[-1]
                    else:
                        choice = "Approve" if "Approve" in options else options[0]
                    send({"type": "answer", "question": ev["question"], "choice": choice})
                elif et in ("browser", "desktop", "apple", "check_back"):
                    send(
                        {
                            "type": f"{et}_result",
                            "request": ev["request"],
                            "error": "not available in local eval harness",
                        }
                    )
                elif et == "message":
                    send(
                        {
                            "type": "reply",
                            "message": ev["message"],
                            "error": "not available in local eval harness",
                        }
                    )
                elif et == "turn_end":
                    reason = str(ev.get("reason") or "unknown")
                    turn_reasons.append(reason)
                    if ev.get("error"):
                        turn_errors.append(str(ev["error"]))
                    turn_idx += 1
                    if reason == "done" and turn_idx < len(task.turns) and not timed_out:
                        start_session_and_prompt(turn_idx)
                    else:
                        send({"type": "stop"})
                        break

        timer.cancel()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
    finally:
        if mock_server is not None:
            mock_server.close()

    wall_ms = round((time.monotonic() - started) * 1000)
    passed, verify_detail = task.verify(work_dir, bot_dir)

    result = {
        "task_id": task.id,
        "category": task.category,
        "model": ("acp:" + " ".join(acp_command)) if acp_command else effective_model,
        "passed": passed,
        "score": 1.0 if passed else 0.0,
        "verify_detail": verify_detail,
        "wall_ms": wall_ms,
        "timed_out": timed_out,
        "turn_reasons": turn_reasons,
        "turn_errors": turn_errors,
        "trace_path": str(trace_path),
    }
    (trial_dir / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    return result
