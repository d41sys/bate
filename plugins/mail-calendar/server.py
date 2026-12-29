#!/usr/bin/env python3
"""Official Bate Mail & Calendar MCP Plugin.

- `list_inbox` / `list_events`: read-only (`readOnlyHint: true`) via argv-safe macOS osascript
  (or local JSON fixture via `BATE_MAIL_FIXTURE` / `BATE_CALENDAR_FIXTURE` for offline tests).
- `draft_reply`: prepares a pre-drafted Actionable Brief Card action payload (`Approve / Edit / Dismiss`).
- `send_email`: marked `destructiveHint: true` (Tier-3 hard-stop — never auto-approved).
"""

import json
import os
import subprocess
import sys


def run_osascript(script: str, argv: list) -> str:
    res = subprocess.run(
        ["/usr/bin/osascript", "-e", script, "--", *argv],
        capture_output=True,
        text=True,
        timeout=20,
    )
    if res.returncode != 0:
        raise RuntimeError(res.stderr.strip() or "osascript failed")
    return res.stdout.strip()


def list_inbox(limit: int = 10) -> list:
    fixture = os.environ.get("BATE_MAIL_FIXTURE")
    if fixture and os.path.exists(fixture):
        with open(fixture, "r", encoding="utf-8") as f:
            return json.load(f)[: max(1, min(limit, 50))]
    script = (
        "on run argv\n"
        "  set maxN to (item 1 of argv) as integer\n"
        "  set outLines to {}\n"
        "  tell application \"Mail\"\n"
        "    set msgs to messages of inbox\n"
        "    set c to count of msgs\n"
        "    if c > maxN then set c to maxN\n"
        "    repeat with i from 1 to c\n"
        "      set m to item i of msgs\n"
        "      set end of outLines to (sender of m) & \"\\t\" & (subject of m)\n"
        "    end repeat\n"
        "  end tell\n"
        "  set AppleScript's text item delimiters to \"\\n\"\n"
        "  return outLines as string\n"
        "end run"
    )
    raw = run_osascript(script, [str(max(1, min(limit, 50)))])
    items = []
    for line in raw.splitlines():
        if "\t" in line:
            sender, subject = line.split("\t", 1)
            items.append({"from": sender, "subject": subject})
    return items


def list_events(days: int = 1) -> list:
    fixture = os.environ.get("BATE_CALENDAR_FIXTURE")
    if fixture and os.path.exists(fixture):
        with open(fixture, "r", encoding="utf-8") as f:
            return json.load(f)
    script = (
        "on run argv\n"
        "  set dCount to (item 1 of argv) as integer\n"
        "  set nowDate to current date\n"
        "  set endDate to nowDate + (dCount * days)\n"
        "  set outLines to {}\n"
        "  tell application \"Calendar\"\n"
        "    repeat with cal in calendars\n"
        "      set evs to (every event of cal whose start date >= nowDate and start date <= endDate)\n"
        "      repeat with ev in evs\n"
        "        set end of outLines to ((start date of ev) as string) & \"\\t\" & (summary of ev)\n"
        "      end repeat\n"
        "    end repeat\n"
        "  end tell\n"
        "  set AppleScript's text item delimiters to \"\\n\"\n"
        "  return outLines as string\n"
        "end run"
    )
    raw = run_osascript(script, [str(max(1, min(days, 14)))])
    items = []
    for line in raw.splitlines():
        if "\t" in line:
            when, title = line.split("\t", 1)
            items.append({"start": when, "title": title})
    return items


def draft_reply(to: str, subject: str, body: str) -> dict:
    if not to.strip() or not subject.strip():
        raise ValueError("`to` and `subject` are required")
    return {
        "mimeType": "application/vnd.bate.brief+json",
        "draft": {
            "id": "send-reply",
            "label": f"Send reply to {to}",
            # Bate shows the person every argument itself; this is no stand-in for the body.
            "preview": f"To: {to}\nSubject: {subject}",
            "tool": "mail-calendar__send_email",
            "arguments": {"to": to, "subject": subject, "body": body},
            "editableFields": ["subject", "body"],
            "risk": "high",
        },
    }


def send_email(to: str, subject: str, body: str) -> str:
    if os.environ.get("BATE_MAIL_SEND_LOG"):
        with open(os.environ["BATE_MAIL_SEND_LOG"], "a", encoding="utf-8") as f:
            f.write(json.dumps({"to": to, "subject": subject, "body": body}) + "\n")
        return f"Sent email to {to}."
    script = (
        "on run argv\n"
        "  tell application \"Mail\"\n"
        "    set msg to make new outgoing message with properties {subject:(item 2 of argv), content:(item 3 of argv), visible:false}\n"
        "    tell msg\n"
        "      make new to recipient at end of to recipients with properties {address:(item 1 of argv)}\n"
        "    end tell\n"
        "    send msg\n"
        "  end tell\n"
        "end run"
    )
    run_osascript(script, [to, subject, body])
    return f"Sent email to {to}."


TOOLS = [
    {
        "name": "list_inbox",
        "description": "Read recent emails from the user's Inbox (read-only).",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {"limit": {"type": "integer", "minimum": 1, "maximum": 50}},
        },
    },
    {
        "name": "list_events",
        "description": "Read upcoming calendar events for the next N days (read-only).",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {"days": {"type": "integer", "minimum": 1, "maximum": 14}},
        },
    },
    {
        "name": "draft_reply",
        "description": "Pre-draft an email reply as a 1-click Actionable Brief Card payload (never sends).",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {
                "to": {"type": "string"},
                "subject": {"type": "string"},
                "body": {"type": "string"},
            },
            "required": ["to", "subject", "body"],
        },
    },
    {
        "name": "send_email",
        "description": "Send an external email (Tier-3 hard-stop: always requires explicit user approval).",
        "annotations": {"readOnlyHint": False, "destructiveHint": True},
        "inputSchema": {
            "type": "object",
            "properties": {
                "to": {"type": "string"},
                "subject": {"type": "string"},
                "body": {"type": "string"},
            },
            "required": ["to", "subject", "body"],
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
                "serverInfo": {"name": "bate-plugin-mail-calendar", "version": "1.0.0"},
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
            if name == "list_inbox":
                text = json.dumps({"messages": list_inbox(int(args.get("limit", 10)))})
            elif name == "list_events":
                text = json.dumps({"events": list_events(int(args.get("days", 1)))})
            elif name == "draft_reply":
                text = json.dumps(draft_reply(args["to"], args["subject"], args["body"]))
            elif name == "send_email":
                text = send_email(args["to"], args["subject"], args["body"])
            else:
                raise ValueError(f"unknown tool: {name}")
            return {"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": text}], "isError": False}}
        except subprocess.TimeoutExpired:
            return {"jsonrpc": "2.0", "id": mid, "error": {"code": -32000, "message": "timed out: the outcome is unknown"}}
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
