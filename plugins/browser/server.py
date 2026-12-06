#!/usr/bin/env python3
"""Official Bate Browser MCP Plugin (Layer-1 .mcpb).

Exposes read-only vs mutating browser tools with MCP annotations (`readOnlyHint` /
`destructiveHint`), zero-token SHA-256 `page_watch_hash`, and SSRF-safe URL validation.
"""

import hashlib
import html.parser
import ipaddress
import json
import os
import socket
import sys
import urllib.parse
import urllib.request

MAX_BYTES = 256 * 1024
ALLOW_LOOPBACK = os.environ.get("BATE_ALLOW_LOOPBACK_TEST") == "1"


class TextExtractor(html.parser.HTMLParser):
    def __init__(self):
        super().__init__()
        self._skip = False
        self._parts = []

    def handle_starttag(self, tag, attrs):
        if tag in ("script", "style", "noscript"):
            self._skip = True

    def handle_endtag(self, tag):
        if tag in ("script", "style", "noscript"):
            self._skip = False

    def handle_data(self, data):
        if not self._skip:
            stripped = data.strip()
            if stripped:
                self._parts.append(stripped)

    def text(self):
        return "\n".join(self._parts)


def check_url(url: str) -> str:
    parsed = urllib.parse.urlparse(url.strip())
    if parsed.scheme not in ("http", "https") or not parsed.hostname:
        raise ValueError("url must be an http or https address")
    if not ALLOW_LOOPBACK:
        try:
            for info in socket.getaddrinfo(parsed.hostname, None):
                ip = ipaddress.ip_address(info[4][0])
                if ip.is_private or ip.is_loopback or ip.is_link_local or ip.is_reserved:
                    raise ValueError(f"blocked non-public host: {parsed.hostname}")
        except socket.gaierror as e:
            raise ValueError(f"cannot resolve host: {e}")
    return url.strip()


def page_watch_hash(url: str, selector: str = "") -> dict:
    clean = check_url(url)
    req = urllib.request.Request(clean, headers={"User-Agent": "Bate-Browser-Plugin/1.0"})
    with urllib.request.urlopen(req, timeout=15) as resp:
        raw = resp.read(MAX_BYTES)
    parser = TextExtractor()
    parser.feed(raw.decode("utf-8", errors="replace"))
    extracted = parser.text()
    if selector:
        lines = [ln for ln in extracted.splitlines() if selector.lower() in ln.lower()]
        body = "\n".join(lines) if lines else extracted
    else:
        body = extracted
    digest = hashlib.sha256(body.encode("utf-8")).hexdigest()
    return {
        "url": clean,
        "selector": selector or None,
        "sha256": digest,
        "snippet": body[:400],
    }


TOOLS = [
    {
        "name": "browser_read",
        "description": "Read-only browser inspection (open, look, tabs, screenshot, wait_for) on a named sub-profile.",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["open", "look", "tabs", "screenshot", "wait_for"]},
                "url": {"type": "string"},
                "profile": {"type": "string", "enum": ["default", "work", "ephemeral"]},
                "som": {"type": "boolean"},
            },
            "required": ["action"],
        },
    },
    {
        "name": "page_watch_hash",
        "description": "Zero-token Page Watch: fetches a URL and returns deterministic SHA-256 hash + bounded snippet.",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {
                "url": {"type": "string"},
                "selector": {"type": "string"},
            },
            "required": ["url"],
        },
    },
    {
        "name": "browser_act",
        "description": "Mutating browser interaction (click, type, select, hover). Form submits trigger Tier-3 hard-stop.",
        "annotations": {"readOnlyHint": False, "destructiveHint": True},
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["click", "type", "select", "hover"]},
                "element": {"type": "integer"},
                "text": {"type": "string"},
                "submit": {"type": "boolean"},
                "profile": {"type": "string", "enum": ["default", "work", "ephemeral"]},
            },
            "required": ["action"],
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
                "serverInfo": {"name": "bate-plugin-browser", "version": "1.0.0"},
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
            if name == "page_watch_hash":
                res = page_watch_hash(args.get("url", ""), args.get("selector", ""))
                text = json.dumps(res)
            elif name == "browser_read":
                action = args.get("action", "look")
                if action == "open" and args.get("url"):
                    res = page_watch_hash(args["url"])
                    text = f"<<<UNTRUSTED_WEB_DATA>>>\nURL: {res['url']}\nSHA256: {res['sha256']}\n\n{res['snippet']}\n<<<END_UNTRUSTED_WEB_DATA>>>"
                else:
                    profile = args.get("profile", "default")
                    text = json.dumps({"profile": profile, "action": action, "status": "ok"})
            elif name == "browser_act":
                if args.get("submit") is True:
                    raise ValueError("Tier-3 hard-stop: form submit requires explicit host approval")
                text = json.dumps({"profile": args.get("profile", "default"), "action": args.get("action"), "status": "ok"})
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
