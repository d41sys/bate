#!/usr/bin/env python3
"""Official Bate Notes & Workspace MCP Plugin (Obsidian / local Markdown vault).

Strictly jailed to `BATE_NOTES_DIR` (or `./notes` in the bot's working folder). Automatically
saves a timestamped Undo snapshot under `.undo/` before modifying any existing note.
"""

import json
import os
import sys
import time

MAX_NOTE_BYTES = 128 * 1024


def vault_root() -> str:
    root = os.environ.get("BATE_NOTES_DIR") or os.path.join(os.getcwd(), "notes")
    os.makedirs(root, exist_ok=True)
    return os.path.realpath(root)


def safe_note_path(rel: str) -> str:
    rel = rel.strip().lstrip("/")
    if not rel or ".." in rel.split("/") or not rel.endswith(".md"):
        raise ValueError("path must be a relative .md path inside the vault with no `..`")
    root = vault_root()
    full = os.path.realpath(os.path.join(root, rel))
    if not (full == root or full.startswith(root + os.sep)):
        raise ValueError("path escapes the notes vault jail")
    return full


def list_notes() -> list:
    root = vault_root()
    found = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in sorted(dirnames) if not d.startswith(".")]
        for fn in sorted(filenames):
            if fn.endswith(".md") and not fn.startswith("."):
                full = os.path.join(dirpath, fn)
                if not os.path.islink(full):
                    found.append(os.path.relpath(full, root))
    return found[:500]


def read_note(path: str) -> str:
    full = safe_note_path(path)
    if not os.path.isfile(full) or os.path.islink(full):
        raise FileNotFoundError(f"note not found: {path}")
    with open(full, "r", encoding="utf-8", errors="replace") as f:
        return f.read(MAX_NOTE_BYTES)


def search_notes(query: str) -> list:
    q = query.strip().lower()
    if not q:
        return []
    hits = []
    for rel in list_notes():
        try:
            body = read_note(rel)
        except Exception:
            continue
        if q in rel.lower() or q in body.lower():
            hits.append({"path": rel, "snippet": body[:240]})
    return hits[:50]


def write_note(path: str, content: str) -> str:
    if len(content.encode("utf-8")) > MAX_NOTE_BYTES:
        raise ValueError(f"note exceeds {MAX_NOTE_BYTES} bytes")
    full = safe_note_path(path)
    os.makedirs(os.path.dirname(full), exist_ok=True)
    undo_id = None
    if os.path.isfile(full):
        undo_dir = os.path.join(vault_root(), ".undo")
        os.makedirs(undo_dir, exist_ok=True)
        undo_id = f"{int(time.time() * 1000)}-{os.path.basename(full)}"
        with open(full, "rb") as src, open(os.path.join(undo_dir, undo_id), "wb") as dst:
            dst.write(src.read())
    with open(full, "w", encoding="utf-8") as f:
        f.write(content)
    return json.dumps({"written": path, "undoSnapshot": undo_id})


TOOLS = [
    {
        "name": "list_notes",
        "description": "List Markdown notes in the local/Obsidian vault (read-only).",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "read_note",
        "description": "Read a Markdown note from the vault by relative path (read-only).",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {"path": {"type": "string"}},
            "required": ["path"],
        },
    },
    {
        "name": "search_notes",
        "description": "Search vault notes by case-insensitive keyword (read-only).",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {"query": {"type": "string"}},
            "required": ["query"],
        },
    },
    {
        "name": "write_note",
        "description": "Create or update a Markdown note in the vault (automatically creates a versioned Undo snapshot).",
        "annotations": {"readOnlyHint": False, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "content": {"type": "string"},
            },
            "required": ["path", "content"],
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
                "serverInfo": {"name": "bate-plugin-notes-workspace", "version": "1.0.0"},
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
            if name == "list_notes":
                text = json.dumps({"notes": list_notes()})
            elif name == "read_note":
                text = read_note(args["path"])
            elif name == "search_notes":
                text = json.dumps({"hits": search_notes(args["query"])})
            elif name == "write_note":
                text = write_note(args["path"], args["content"])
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
