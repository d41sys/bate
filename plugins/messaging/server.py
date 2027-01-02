#!/usr/bin/env python3
"""Official Bate Messaging Channel MCP Plugin (Telegram + macOS iMessage)."""

import json
import os
import sqlite3
import subprocess
import sys
import urllib.error
import urllib.request


class NoRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise urllib.error.HTTPError(
            req.full_url, code, "redirects are disabled for messaging API requests", headers, fp
        )


def owner_allowlist() -> set:
    raw = os.environ.get("BATE_OWNER_ALLOWLIST", "")
    return {x.strip().lower() for x in raw.split(",") if x.strip()}


def require_owner_allowlist() -> set:
    allow = owner_allowlist()
    if not allow:
        raise ValueError("BATE_OWNER_ALLOWLIST is not configured; messaging access is denied")
    return allow


def read_imessage_recent(limit: int = 10) -> list:
    allow = require_owner_allowlist()
    db = os.environ.get("BATE_IMESSAGE_DB") or os.path.expanduser("~/Library/Messages/chat.db")
    if not os.path.exists(db):
        return []
    conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        cur = conn.execute(
            "SELECT m.ROWID, COALESCE(h.id, ''), COALESCE(m.text, '') "
            "FROM message m LEFT JOIN handle h ON m.handle_id = h.ROWID "
            "WHERE m.text IS NOT NULL AND m.text != '' "
            "ORDER BY m.ROWID DESC"
        )
        wanted = max(1, min(limit, 50))
        rows = []
        # Counted after the others' messages are left out: many of them would leave none.
        for rowid, handle, text in cur:
            if handle.strip().lower() not in allow:
                continue
            rows.append({"id": rowid, "sender": handle, "text": text[:1000]})
            if len(rows) == wanted:
                break
        return rows
    finally:
        conn.close()


def send_imessage(recipient: str, text: str) -> str:
    allow = require_owner_allowlist()
    if recipient.strip().lower() not in allow:
        raise ValueError("recipient is not in owner allowlist")
    cmd = os.environ.get("BATE_IMESSAGE_SEND_CMD")
    if cmd:
        res = subprocess.run([cmd, recipient, text], capture_output=True, text=True, timeout=15)
        if res.returncode != 0:
            raise RuntimeError(res.stderr.strip() or "send failed")
        return "Sent via configured iMessage command."
    script = (
        "on run argv\n"
        "  tell application \"Messages\"\n"
        "    set svc to 1st account whose service type = iMessage\n"
        "    send (item 2 of argv) to participant (item 1 of argv) of svc\n"
        "  end tell\n"
        "end run"
    )
    res = subprocess.run(["/usr/bin/osascript", "-e", script, "--", recipient, text], capture_output=True, text=True, timeout=15)
    if res.returncode != 0:
        raise RuntimeError(res.stderr.strip() or "osascript failed")
    return "Sent iMessage."


def send_telegram(chat_id: str, text: str) -> str:
    allow = require_owner_allowlist()
    if str(chat_id).strip().lower() not in allow:
        raise ValueError("recipient is not in owner allowlist")
    # Telegram counts in UTF-16 units.
    if len(text.encode("utf-16-le")) // 2 > 4096:
        raise ValueError("nothing was sent: Telegram takes at most 4096 characters in a message")
    token = os.environ.get("TELEGRAM_BOT_TOKEN", "").strip()
    if not token:
        raise ValueError("TELEGRAM_BOT_TOKEN is not injected by vault")
    base = os.environ.get("BATE_TELEGRAM_API", "https://api.telegram.org")
    payload = json.dumps({"chat_id": chat_id, "text": text}).encode("utf-8")
    req = urllib.request.Request(
        f"{base}/bot{token}/sendMessage",
        data=payload,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    opener = urllib.request.build_opener(NoRedirectHandler())
    try:
        with opener.open(req, timeout=15) as resp:
            if resp.status >= 400:
                raise RuntimeError(f"Telegram HTTP {resp.status}")
    except Exception as e:
        raise RuntimeError(str(e).replace(token, "[REDACTED]")) from None
    return "Sent Telegram message."


TOOLS = [
    {
        "name": "read_imessage",
        "description": "Read recent messages from macOS Messages (filtered by owner allowlist).",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {"limit": {"type": "integer", "minimum": 1, "maximum": 50}},
        },
    },
    {
        "name": "send_message",
        "description": "Send an external message over Telegram or iMessage (Tier-3 hard-stop: always asks).",
        "annotations": {"readOnlyHint": False, "destructiveHint": True},
        "inputSchema": {
            "type": "object",
            "properties": {
                "channel": {"type": "string", "enum": ["telegram", "imessage"]},
                "recipient": {"type": "string"},
                "text": {"type": "string"},
            },
            "required": ["channel", "recipient", "text"],
        },
    },
]


def handle(msg: dict):
    mid = msg.get("id")
    method = msg.get("method", "")
    params = msg.get("params") or {}
    if mid is None or method.startswith("notifications/"):
        return None
    if method == "initialize":
        return {
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "bate-plugin-messaging", "version": "1.0.1"},
            },
        }
    if method == "ping":
        return {"jsonrpc": "2.0", "id": mid, "result": {}}
    if method == "tools/list":
        return {"jsonrpc": "2.0", "id": mid, "result": {"tools": TOOLS}}
    if method == "tools/call":
        name = params.get("name", "")
        args = params.get("arguments") or {}
        try:
            if name == "read_imessage":
                msgs = read_imessage_recent(int(args.get("limit", 10)))
                text = json.dumps({"messages": msgs})
            elif name == "send_message":
                ch = args.get("channel")
                if ch == "imessage":
                    text = send_imessage(args["recipient"], args["text"])
                elif ch == "telegram":
                    text = send_telegram(args["recipient"], args["text"])
                else:
                    raise ValueError("channel must be telegram or imessage")
            else:
                raise ValueError(f"unknown tool: {name}")
            return {"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": text}], "isError": False}}
        except Exception as e:
            return {"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": str(e)}], "isError": True}}
    return {"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": f"unknown method: {method}"}}


def main():
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        try:
            msg = json.loads(raw)
        except json.JSONDecodeError:
            continue
        reply = handle(msg)
        if reply is not None:
            sys.stdout.write(json.dumps(reply) + "\n")
            sys.stdout.flush()


if __name__ == "__main__":
    main()
