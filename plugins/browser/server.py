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
import re
import socket
import sys
import urllib.error
import urllib.parse
import urllib.request

MAX_BYTES = 256 * 1024
MAX_REDIRECTS = 5
WINDOW_PROTOCOL = 1
CGNAT_NET = ipaddress.ip_network("100.64.0.0/10")

READ_CDP_ACTIONS = ("look", "tabs", "screenshot", "wait_for")
ACT_CDP_ACTIONS = ("click", "type", "select", "hover")
DANGEROUS_LABELS = (
    "pay",
    "checkout",
    "buy",
    "purchase",
    "confirm order",
    "delete",
    "send",
    "submit",
)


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


def _allow_loopback() -> bool:
    return os.environ.get("BATE_ALLOW_LOOPBACK_TEST") == "1"


def _is_blocked_ip(ip_str: str) -> bool:
    ip = ipaddress.ip_address(ip_str.split("%", 1)[0])
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped is not None:
        ip = ip.ipv4_mapped
    if ip.is_loopback and _allow_loopback():
        return False
    if (
        ip.is_private
        or ip.is_loopback
        or ip.is_link_local
        or ip.is_multicast
        or ip.is_reserved
        or ip.is_unspecified
    ):
        return True
    if isinstance(ip, ipaddress.IPv4Address) and ip in CGNAT_NET:
        return True
    if not ip.is_global:
        return True
    return False


def check_url(url: str) -> str:
    clean = url.strip()
    parsed = urllib.parse.urlparse(clean)
    if parsed.scheme not in ("http", "https") or not parsed.hostname:
        raise ValueError("url must be an http or https address")
    try:
        infos = socket.getaddrinfo(parsed.hostname, None)
    except socket.gaierror as e:
        # Held to its hosts by Bate, a plugin looks up no names: the proxy does, and refuses
        # a private address.
        if os.environ.get("BATE_PLUGIN_DIR") and os.environ.get("HTTPS_PROXY"):
            return clean
        raise ValueError(f"cannot resolve host: {e}")
    if not infos:
        raise ValueError(f"cannot resolve host: {parsed.hostname}")
    for info in infos:
        if _is_blocked_ip(info[4][0]):
            raise ValueError(f"SSRF blocked non-public host: {parsed.hostname}")
    return clean


class SafeRedirectHandler(urllib.request.HTTPRedirectHandler):
    max_redirections = MAX_REDIRECTS

    def __init__(self, max_redirects: int = MAX_REDIRECTS):
        super().__init__()
        self.max_redirects = max_redirects

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        count = getattr(req, "_bate_redirect_count", 0) + 1
        if count > self.max_redirects:
            raise urllib.error.HTTPError(
                newurl,
                code,
                f"SSRF guard: too many redirects (max {self.max_redirects})",
                headers,
                fp,
            )
        resolved = urllib.parse.urljoin(req.full_url, newurl)
        clean = check_url(resolved)
        next_req = super().redirect_request(req, fp, code, msg, headers, clean)
        if next_req is not None:
            next_req._bate_redirect_count = count
        return next_req


def safe_urlopen(url: str, headers: dict, timeout: int = 15):
    clean = check_url(url)
    req = urllib.request.Request(clean, headers=headers)
    req._bate_redirect_count = 0
    opener = urllib.request.build_opener(SafeRedirectHandler())
    return opener.open(req, timeout=timeout)


def page_watch_hash(url: str, selector: str = "") -> dict:
    clean = check_url(url)
    with safe_urlopen(clean, headers={"User-Agent": "Bate-Browser-Plugin/1.0"}, timeout=15) as resp:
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


def match_dangerous_label(text: str):
    low = text.strip().lower()
    if not low:
        return None
    tokens = [t for t in re.split(r"[^a-z0-9]+", low) if t]
    joined = " ".join(tokens)
    for term in DANGEROUS_LABELS:
        if " " in term:
            if term in joined:
                return term
        elif term in tokens:
            return term
    return None


def resolve_appd_socket() -> str:
    sock = os.environ.get("BATE_APPD_SOCK", "").strip()
    if sock:
        return sock
    home = os.environ.get("APPD_HOME", "").strip()
    if home:
        return os.path.join(home, "run", "appd.sock")
    return ""


def call_appd_browser(action: str, args: dict) -> str:
    sock_path = resolve_appd_socket()
    bot_id = os.environ.get("BATE_BOT_ID", "").strip()
    if not sock_path or not bot_id:
        raise ValueError(
            f"browser action '{action}' requires a running Bate daemon socket "
            "(BATE_APPD_SOCK / APPD_HOME and BATE_BOT_ID)"
        )
    if not os.path.exists(sock_path):
        raise ValueError(
            f"browser action '{action}' requires a running Bate daemon socket "
            f"(socket not found at {sock_path})"
        )
    payload_args = dict(args)
    payload_args["action"] = action
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(185.0)
    try:
        sock.connect(sock_path)
        reader = sock.makefile("r", encoding="utf-8", newline="\n")

        def send_frame(obj: dict):
            raw = (json.dumps(obj, separators=(",", ":")) + "\n").encode("utf-8")
            sock.sendall(raw)

        def read_response(req_id: str) -> dict:
            while True:
                line = reader.readline()
                if not line:
                    raise RuntimeError("Bate daemon closed the socket connection")
                frame = json.loads(line)
                if frame.get("type") == "response" and frame.get("id") == req_id:
                    return frame

        greeting_line = reader.readline()
        if not greeting_line:
            raise RuntimeError("Bate daemon did not send hello greeting")
        greeting = json.loads(greeting_line)
        if greeting.get("type") != "hello":
            raise RuntimeError("unexpected greeting from Bate daemon")

        send_frame({"id": "browser-hello", "type": "hello", "protocol": WINDOW_PROTOCOL, "tool": True})
        hello_resp = read_response("browser-hello")
        if not hello_resp.get("success"):
            raise RuntimeError(hello_resp.get("error") or "Bate daemon rejected hello")

        send_frame(
            {
                "id": "browser-call",
                "type": "mcp_call",
                "bot": bot_id,
                "tool": "browser",
                "arguments": payload_args,
            }
        )
        call_resp = read_response("browser-call")
        if not call_resp.get("success"):
            raise RuntimeError(
                call_resp.get("error") or f"Bate daemon refused browser action '{action}'"
            )
        data = call_resp.get("data") or {}
        output = data.get("output")
        return output if isinstance(output, str) else json.dumps(data)
    finally:
        sock.close()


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
                "selector": {"type": "string"},
                "text": {"type": "string"},
                "seconds": {"type": "integer"},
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
        "description": "Mutating browser interaction (click, type, select, hover). Form submits and dangerous buttons trigger Tier-3 hard-stop.",
        "annotations": {"readOnlyHint": False, "destructiveHint": True},
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["click", "type", "select", "hover"]},
                "element": {"type": "integer"},
                "label": {"type": "string"},
                "text": {"type": "string"},
                "option": {"type": "string"},
                "submit": {"type": "boolean"},
                "profile": {"type": "string", "enum": ["default", "work", "ephemeral"]},
            },
            "required": ["action"],
        },
    },
]


def fenced(text: str) -> str:
    """`text`, which a page wrote, between marks it cannot write itself."""
    safe = re.sub("UNTRUSTED_WEB_DATA", "UNTRUSTED WEB DATA", text, flags=re.IGNORECASE)
    return f"<<<UNTRUSTED_WEB_DATA>>>\n{safe}\n<<<END_UNTRUSTED_WEB_DATA>>>"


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
                "serverInfo": {"name": "bate-plugin-browser", "version": "1.0.1"},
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
                if action == "open":
                    url = args.get("url", "")
                    if not url:
                        raise ValueError("browser_read action 'open' requires 'url'")
                    res = page_watch_hash(url)
                    text = fenced(f"URL: {res['url']}\nSHA256: {res['sha256']}\n\n{res['snippet']}")
                elif action in READ_CDP_ACTIONS:
                    text = call_appd_browser(action, args)
                else:
                    raise ValueError(f"unsupported browser_read action: {action}")
            elif name == "browser_act":
                action = args.get("action", "")
                if action not in ACT_CDP_ACTIONS:
                    raise ValueError(f"unsupported browser_act action: {action}")
                if args.get("submit") is True:
                    raise ValueError("Tier-3 hard-stop: form submit requires explicit host approval")
                label_fields = [args.get("label"), args.get("target"), args.get("button")]
                if action != "type":
                    label_fields.append(args.get("text"))
                for field in label_fields:
                    if isinstance(field, str):
                        matched = match_dangerous_label(field)
                        if matched is not None:
                            raise ValueError(
                                f"Tier-3 hard-stop: dangerous control '{matched}' requires explicit host approval"
                            )
                text = call_appd_browser(action, args)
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
