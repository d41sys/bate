"""The counter workplace: an MCP server over HTTP on the unix socket in BATE_MCP_SOCKET.

Bate starts it once for the project; every bot of the project calls the same server, so they
share one count. It ends when its standard input closes (Bate went).

It also offers one surface of each kind as MCP resources (see docs/workplaces.md, Surfaces):
a table of the ticks, a tree that groups them by tens, and a code view of its state.
"""
import json, os, queue, socketserver, sys, threading
from http.server import BaseHTTPRequestHandler

sock = os.environ.get("BATE_MCP_SOCKET")
# Its own folder is where it may write: the process id shows that it runs.
if sock:
    with open(os.path.join(os.path.dirname(sock), "pid"), "w") as f:
        f.write(str(os.getpid()))

MAX_BODY = 16 * 1024 * 1024
MAX_STREAM_QUEUE = 256

count = 0
picked = None  # the tick the person (or a bot) chose
opened = None  # the tick that was opened last
lock = threading.Lock()
subscribed = set()  # uris Bate asked to hear about
streams = []  # one queue per open event stream (GET)

TABLE, TREE, CODE = (f"application/vnd.bate.{k}+json" for k in ("table", "tree", "code"))
TICKS, TENS, REPORT = "counter://ticks", "counter://tens", "counter://report"
KNOWN_URIS = {TICKS, TENS, REPORT}
TOOLS = [
    {"name": "tick", "description": "Adds one to the project's counter and returns the total.",
     "inputSchema": {"type": "object", "properties": {"times": {"type": "integer", "minimum": 1}}}},
    {"name": "reset", "description": "Sets the counter back to zero.",
     "inputSchema": {"type": "object", "properties": {}}},
    {"name": "pick", "description": "Chooses tick `target` (a surface's select action).",
     "inputSchema": {"type": "object", "properties": {"uri": {"type": "string"}, "target": {"type": "string"}}}},
    {"name": "peek", "description": "Opens tick `target` (a surface's open action) and describes it.",
     "inputSchema": {"type": "object", "properties": {"uri": {"type": "string"}, "target": {"type": "string"}}}},
]
ACTIONS = [{"tool": "tick", "label": "Tick"}, {"tool": "reset", "label": "Reset"}]


class MethodNotFound(Exception):
    pass


def parse_int(value, name, allow_str=False):
    if isinstance(value, bool):
        raise ValueError(f"{name} must be an integer")
    if isinstance(value, int):
        return value
    if allow_str and isinstance(value, str):
        return int(value)
    raise ValueError(f"{name} must be an integer")


def publish(payload):
    """Enqueues `payload` to every SSE stream without blocking. Call with `lock`."""
    for q in streams:
        try:
            q.put_nowait(payload)
        except queue.Full:
            try:
                q.get_nowait()
            except queue.Empty:
                pass
            try:
                q.put_nowait(payload)
            except queue.Full:
                pass


def changed():
    """Tells every stream about the surfaces that someone asked to hear about. Call with `lock`."""
    for uri in subscribed:
        event = {"jsonrpc": "2.0", "method": "notifications/resources/updated", "params": {"uri": uri}}
        publish(f"data: {json.dumps(event)}\n\n".encode())


def listing(did):
    """Tells every stream, when `did`, that the list of surfaces changed. Call with `lock`."""
    if did:
        publish(b'data: {"jsonrpc":"2.0","method":"notifications/resources/list_changed"}\n\n')


def resources():
    found = [
        {"uri": TICKS, "name": "Ticks", "description": "Every tick so far.", "mimeType": TABLE},
        {"uri": REPORT, "name": "State", "description": "What the program keeps.", "mimeType": CODE},
    ]
    if count:  # a tree of nothing is not offered
        found.insert(1, {"uri": TENS, "name": "Tens", "description": "The ticks by tens.", "mimeType": TREE})
    return found


def table(offset, limit):
    rows = [{"id": str(n), "cells": [str(n), "*" if n == picked else ""]}
            for n in range(offset + 1, min(count, offset + limit) + 1)]
    return {"columns": ["Tick", "Picked"], "rows": rows, "offset": offset, "total": count,
            "select": "pick", "open": "peek", "actions": ACTIONS}


def tree():
    # Sends everything and leaves the cutting to Bate (no `offset`).
    nodes = []
    for g in range((count + 9) // 10):
        nodes.append({"id": f"g{g}", "label": f"ticks {g * 10 + 1} to {min(count, g * 10 + 10)}", "depth": 0})
        nodes += [{"id": str(n), "label": f"tick {n}", "depth": 1} for n in range(g * 10 + 1, min(count, g * 10 + 10) + 1)]
    return {"nodes": nodes, "select": "pick", "open": "peek", "actions": ACTIONS}


def report():
    state = {"count": count, "picked": picked, "opened": opened}
    return {"language": "json", "lines": json.dumps(state, indent=2).splitlines(), "actions": ACTIONS}


def read(uri, part):
    if uri == TICKS:
        offset = max(0, parse_int(part.get("offset", 0), "offset"))
        limit = max(1, parse_int(part.get("limit", 100), "limit"))
        return TABLE, table(offset, limit)
    if uri == TENS and count:
        return TREE, tree()
    if uri == REPORT:
        return CODE, report()
    raise KeyError(uri)


def call(name, args):
    global count, picked, opened
    if name == "tick":
        count += max(1, parse_int(args.get("times", 1), "times"))
        return {"content": [{"type": "text", "text": f"count: {count}"}], "count": count}
    if name == "reset":
        count, picked, opened = 0, None, None
        return {"content": [{"type": "text", "text": "count: 0"}], "count": 0}
    if name not in ("pick", "peek"):
        raise KeyError(name)
    n = parse_int(args.get("target", 0), "target", allow_str=True)
    if not 1 <= n <= count:
        return {"isError": True, "content": [{"type": "text", "text": f"there is no tick {n}"}]}
    if name == "pick":
        picked = n
        return {"content": [{"type": "text", "text": f"picked {n}"}]}
    if name == "peek":
        opened = n
        return {"content": [{"type": "text", "text": f"tick {n} of {count}"}]}
    raise KeyError(name)


def require_uri(params):
    uri = params["uri"]
    if not isinstance(uri, str) or uri not in KNOWN_URIS:
        raise ValueError(f"unknown resource uri: {uri!r}")
    return uri


def answer(body):
    method = body.get("method")
    has_params = "params" in body
    params = body["params"] if has_params else {}
    if not isinstance(params, dict):
        raise ValueError("params must be an object")
    if method == "initialize":
        return {"protocolVersion": "2025-03-26",
                "capabilities": {"tools": {}, "resources": {"subscribe": True, "listChanged": True}},
                "serverInfo": {"name": "counter", "version": "1.0.0"}}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "tools/call":
        args = params["arguments"] if "arguments" in params else {}
        if not isinstance(args, dict):
            raise ValueError("arguments must be an object")
        name = params.get("name") if has_params else "tick"
        with lock:
            before = count
            out = call(name, args)
            changed()
            listing(bool(before) != bool(count))
            return out
    if method == "resources/list":
        with lock:
            return {"resources": resources()}
    if method == "resources/read":
        uri = params["uri"]
        if not isinstance(uri, str):
            raise ValueError("uri must be a string")
        meta = params["_meta"] if "_meta" in params else {}
        if not isinstance(meta, dict):
            raise ValueError("_meta must be an object")
        part = meta["bate/part"] if "bate/part" in meta else {}
        if not isinstance(part, dict):
            raise ValueError("bate/part must be an object")
        with lock:
            mime, doc = read(uri, part)
        return {"contents": [{"uri": uri, "mimeType": mime, "text": json.dumps(doc)}]}
    if method == "resources/subscribe":
        uri = require_uri(params)
        with lock:
            subscribed.add(uri)
        return {}
    if method == "resources/unsubscribe":
        uri = require_uri(params)
        with lock:
            subscribed.discard(uri)
        return {}
    raise MethodNotFound(method)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def address_string(self):
        return "unix"

    def _send_empty(self, status, close=False):
        if close:
            self.close_connection = True
        self.send_response(status)
        self.send_header("content-length", "0")
        if close:
            self.send_header("connection", "close")
        self.end_headers()

    def _send_json(self, payload, status=200):
        out = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def do_GET(self):
        # The stream of notifications (MCP's GET): one event per line group, until the client goes.
        q = queue.Queue(maxsize=MAX_STREAM_QUEUE)
        with lock:
            streams.append(q)
        self.close_connection = True
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("connection", "close")
        self.end_headers()
        try:
            while True:
                self.wfile.write(q.get())
                self.wfile.flush()
        except OSError:
            pass
        finally:
            with lock:
                if q in streams:
                    streams.remove(q)

    def do_POST(self):
        len_headers = self.headers.get_all("content-length")
        if not len_headers:
            self._send_empty(411, close=True)
            return
        if len(len_headers) != 1:
            self._send_empty(400, close=True)
            return
        raw_len = len_headers[0].strip()
        if not (raw_len.isascii() and raw_len.isdigit()):
            self._send_empty(400, close=True)
            return
        length = int(raw_len)
        if length > MAX_BODY:
            self._send_empty(413, close=True)
            return
        raw = self.rfile.read(length)
        if len(raw) != length:
            self._send_empty(400, close=True)
            return
        try:
            body = json.loads(raw)
        except (UnicodeDecodeError, json.JSONDecodeError) as e:
            self._send_json({"jsonrpc": "2.0", "id": None,
                             "error": {"code": -32700, "message": f"Parse error: {e}"}})
            return
        if not isinstance(body, dict):
            self._send_json({"jsonrpc": "2.0", "id": None,
                             "error": {"code": -32600, "message": "Invalid Request: body must be a JSON object"}})
            return
        if not isinstance(body.get("method"), str):
            req_id = body.get("id")
            if isinstance(req_id, bool) or not isinstance(req_id, (str, int, float, type(None))):
                req_id = None
            self._send_json({"jsonrpc": "2.0", "id": req_id,
                             "error": {"code": -32600, "message": "Invalid Request: method must be a string"}})
            return
        if "id" not in body:  # a notification has no answer
            self._send_empty(202)
            return
        try:
            result = {"result": answer(body)}
        except MethodNotFound as e:
            result = {"error": {"code": -32601, "message": f"Method not found: {e}"}}
        except (KeyError, ValueError, TypeError) as e:
            result = {"error": {"code": -32602, "message": f"{type(e).__name__}: {e}"}}
        self._send_json({"jsonrpc": "2.0", "id": body["id"], **result})


class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True


if __name__ == "__main__":
    if not sock:
        raise KeyError("BATE_MCP_SOCKET")
    threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
    Server(sock, Handler).serve_forever()
