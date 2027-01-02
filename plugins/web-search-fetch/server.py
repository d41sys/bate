#!/usr/bin/env python3
"""Official Bate Web Search & Fetch MCP Plugin.

Provides SSRF-safe readable Markdown extraction (`fetch_markdown`) and clean web search
(`web_search`), strictly bounded to 64 KiB and fenced as untrusted web data.
"""

import html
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

MAX_FETCH_BYTES = 256 * 1024
MAX_OUTPUT_CHARS = 32 * 1024
MAX_REDIRECTS = 5
CGNAT_NET = ipaddress.ip_network("100.64.0.0/10")


class MarkdownExtractor(html.parser.HTMLParser):
    def __init__(self):
        super().__init__()
        self._skip = 0
        self._out = []
        self._href = None

    def handle_starttag(self, tag, attrs):
        if tag in ("script", "style", "noscript", "svg"):
            self._skip += 1
        elif self._skip == 0:
            if tag in ("h1", "h2", "h3"):
                self._out.append("\n" + "#" * int(tag[1]) + " ")
            elif tag in ("p", "div", "br", "li", "tr"):
                self._out.append("\n" + ("- " if tag == "li" else ""))
            elif tag == "a":
                attr_map = dict(attrs)
                self._href = attr_map.get("href")

    def handle_endtag(self, tag):
        if tag in ("script", "style", "noscript", "svg") and self._skip > 0:
            self._skip -= 1
        elif tag == "a":
            if self._href and self._href.startswith(("http://", "https://")):
                self._out.append(f" ({self._href})")
            self._href = None

    def handle_data(self, data):
        if self._skip == 0:
            text = re.sub(r"\s+", " ", data)
            if text.strip():
                self._out.append(text)

    def markdown(self) -> str:
        raw = "".join(self._out)
        cleaned = re.sub(r"\n{3,}", "\n\n", raw).strip()
        return cleaned[:MAX_OUTPUT_CHARS]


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
        raise ValueError("url must be http or https")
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
            raise ValueError(f"SSRF blocked non-public address for {parsed.hostname}")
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


def fenced(text: str) -> str:
    """`text`, which a page wrote, between marks it cannot write itself."""
    safe = re.sub("UNTRUSTED_WEB_DATA", "UNTRUSTED WEB DATA", text, flags=re.IGNORECASE)
    return f"<<<UNTRUSTED_WEB_DATA>>>\n{safe}\n<<<END_UNTRUSTED_WEB_DATA>>>"


def fetch_markdown(url: str) -> str:
    clean = check_url(url)
    with safe_urlopen(clean, headers={"User-Agent": "Bate-WebFetch/1.0"}, timeout=15) as resp:
        data = resp.read(MAX_FETCH_BYTES)
    parser = MarkdownExtractor()
    parser.feed(data.decode("utf-8", errors="replace"))
    md = parser.markdown()
    return fenced(f"URL: {clean}\n\n{md}")


def result_url(href: str) -> str:
    """The address a result leads to: the search page links to it through one of its own."""
    link = urllib.parse.urljoin("https://duckduckgo.com/", html.unescape(href))
    parsed = urllib.parse.urlparse(link)
    if parsed.path == "/l/":
        return urllib.parse.parse_qs(parsed.query).get("uddg", [link])[0]
    return link


def web_search(query: str, limit: int = 5) -> str:
    q = query.strip()
    if not q:
        raise ValueError("query must not be empty")
    endpoint = os.environ.get("BATE_SEARCH_URL", "https://html.duckduckgo.com/html/")
    url = f"{endpoint}?q={urllib.parse.quote_plus(q)}"
    with safe_urlopen(url, headers={"User-Agent": "Bate-WebSearch/1.0"}, timeout=15) as resp:
        html_text = resp.read(MAX_FETCH_BYTES).decode("utf-8", errors="replace")
    matches = re.findall(r'class="result__a"[^>]*href="([^"]+)"[^>]*>(.*?)</a>', html_text, re.S)
    results = []
    for href, title_html in matches[: max(1, min(limit, 10))]:
        title = html.unescape(re.sub(r"<[^>]+>", "", title_html)).strip()
        results.append({"title": title, "url": result_url(href)})
    body = json.dumps({"query": q, "results": results}, indent=2)
    return fenced(body)


TOOLS = [
    {
        "name": "web_search",
        "description": "Search the web and return clean, bounded, data-fenced search results.",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {"type": "string"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 10},
            },
            "required": ["query"],
        },
    },
    {
        "name": "fetch_markdown",
        "description": "Fetch an HTTP/HTTPS page with SSRF guard and extract clean Markdown with untrusted data fencing.",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {"url": {"type": "string"}},
            "required": ["url"],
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
                "serverInfo": {"name": "bate-plugin-web-search-fetch", "version": "1.0.1"},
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
            if name == "web_search":
                text = web_search(args.get("query", ""), int(args.get("limit", 5)))
            elif name == "fetch_markdown":
                text = fetch_markdown(args.get("url", ""))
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
