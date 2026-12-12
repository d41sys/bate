#!/usr/bin/env python3
"""The code-review workplace: an MCP server over HTTP on the unix socket in BATE_MCP_SOCKET.

Bate starts it once for the project; every bot of the project calls the same server so they share
one set of review notes and surface selection. It ends when its standard input closes (Bate went).

It offers three declarative surfaces as MCP resources (see docs/workplaces.md, Surfaces):
- code-review://changes (application/vnd.bate.table+json): changed files with diff stats and notes
- code-review://tree (application/vnd.bate.tree+json): changed files grouped by directory
- code-review://diff (application/vnd.bate.code+json): bounded diff of the selected changed file
"""
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler
import json
import os
import queue
import socketserver
import stat
import subprocess
import sys
import tempfile
import threading
import uuid

MAX_OUTPUT_BYTES = 64 * 1024
MAX_DIFF_BYTES = 56 * 1024
MAX_NOTES = 200
MAX_NOTE_CHARS = 2000
MAX_PATH_CHARS = 1024
MAX_LINE_CHARS = 2000
GIT_TIMEOUT = 10
SEVERITIES = ("info", "warning", "blocker")

TABLE = "application/vnd.bate.table+json"
TREE = "application/vnd.bate.tree+json"
CODE = "application/vnd.bate.code+json"

CHANGES_URI = "code-review://changes"
TREE_URI = "code-review://tree"
DIFF_URI = "code-review://diff"

SURFACES = [
    (CHANGES_URI, "Changes", "Changed files with status, diff counts, and review note totals.", TABLE),
    (TREE_URI, "Changed Files", "Changed files grouped by directory.", TREE),
    (DIFF_URI, "Diff", "Bounded diff view of the selected changed file.", CODE),
]

STATUS_NAMES = {
    "M": "modified",
    "A": "added",
    "D": "deleted",
    "R": "renamed",
    "C": "copied",
    "T": "type-changed",
    "U": "unmerged",
}


class Failed(Exception):
    """A user-facing error returned cleanly from a tool call."""


def truncate_utf8(text: str, max_bytes: int = MAX_OUTPUT_BYTES) -> tuple[str, bool]:
    """Truncates `text` to at most `max_bytes` UTF-8 bytes on a valid character boundary."""
    raw = text.encode("utf-8")
    if len(raw) <= max_bytes:
        return text, False
    notice = "\n... (truncated)"
    notice_bytes = notice.encode("utf-8")
    budget = max(0, max_bytes - len(notice_bytes))
    cut = raw[:budget].decode("utf-8", errors="ignore")
    return cut + notice, True


def bounded_json_text(payload: dict, max_bytes: int = MAX_OUTPUT_BYTES) -> str:
    """Serializes `payload` as JSON strictly bounded to `max_bytes` UTF-8 bytes."""
    text = json.dumps(payload, indent=2, ensure_ascii=False)
    if len(text.encode("utf-8")) <= max_bytes:
        return text
    compact = json.dumps(payload, separators=(",", ":"), ensure_ascii=False)
    if len(compact.encode("utf-8")) <= max_bytes:
        return compact
    trimmed, _ = truncate_utf8(compact, max_bytes)
    return trimmed


def validate_rel_path(raw: object, project_folder: str | None = None) -> str:
    """Validates a repository-relative file path against traversal and option injection."""
    if not isinstance(raw, str) or not raw:
        raise Failed("path must be a non-empty relative path string")
    if len(raw) > MAX_PATH_CHARS:
        raise Failed(f"path exceeds maximum length of {MAX_PATH_CHARS} characters")
    for ch in raw:
        code = ord(ch)
        if code < 32 or code == 127 or ch in ("\u2028", "\u2029"):
            raise Failed("path must not contain control or line-separator characters")
    if raw.startswith("/"):
        raise Failed("absolute paths are not allowed")
    if raw.startswith("-"):
        raise Failed("paths starting with '-' are not allowed")
    if "\\" in raw:
        raise Failed("backslashes are not allowed in paths")
    parts = raw.split("/")
    for part in parts:
        if part in ("", ".", ".."):
            raise Failed("path traversal and empty path segments are not allowed")
    normalized = "/".join(parts)
    if project_folder is not None:
        real_root = os.path.realpath(project_folder)
        candidate = os.path.join(project_folder, *parts)
        real_candidate = os.path.realpath(candidate)
        if real_candidate != real_root and not real_candidate.startswith(real_root + os.sep):
            raise Failed("path resolves outside the project folder")
    return normalized


def validate_int(value: object, name: str, minimum: int, maximum: int | None = None) -> int:
    """Validates an integer argument (rejecting booleans)."""
    if isinstance(value, bool) or not isinstance(value, int):
        raise Failed(f"{name} must be an integer")
    if value < minimum:
        raise Failed(f"{name} must be at least {minimum}")
    if maximum is not None and value > maximum:
        raise Failed(f"{name} must be at most {maximum}")
    return value


def run_git(project_folder: str, args: list[str]) -> tuple[int, str, str]:
    """Runs git with shell=False, bounded timeout, and UTF-8 decoding."""
    try:
        proc = subprocess.run(
            ["git", *args],
            cwd=project_folder,
            shell=False,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=GIT_TIMEOUT,
        )
    except FileNotFoundError as exc:
        raise Failed("git is not installed or not on PATH") from exc
    except subprocess.TimeoutExpired as exc:
        raise Failed(f"git command timed out after {GIT_TIMEOUT}s") from exc
    return proc.returncode, proc.stdout, proc.stderr


def ensure_git_repo(project_folder: str) -> None:
    """Checks that `project_folder` is inside a git working tree."""
    rc, out, err = run_git(project_folder, ["rev-parse", "--is-inside-work-tree"])
    if rc != 0 or out.strip() != "true":
        detail = err.strip() or "project folder is not a git repository"
        raise Failed(f"not a git repository: {detail}")


def current_branch(project_folder: str) -> str:
    """Returns the current branch name (including unborn branches) or detached HEAD."""
    rc, out, _ = run_git(project_folder, ["symbolic-ref", "--short", "HEAD"])
    if rc == 0 and out.strip():
        return out.strip()
    rc, out, _ = run_git(project_folder, ["rev-parse", "--short", "HEAD"])
    if rc == 0 and out.strip():
        return f"HEAD ({out.strip()})"
    return "HEAD"


def parse_status_z(stdout: str) -> dict:
    """Parses `git status --porcelain=v1 -z -uall` output."""
    staged: list[dict] = []
    unstaged: list[dict] = []
    untracked: list[str] = []
    tokens = stdout.split("\0")
    i = 0
    while i < len(tokens):
        entry = tokens[i]
        if not entry:
            i += 1
            continue
        if len(entry) < 4 or entry[2] != " ":
            i += 1
            continue
        x, y = entry[0], entry[1]
        path = entry[3:]
        orig_path = None
        if x in ("R", "C") or y in ("R", "C"):
            if i + 1 < len(tokens):
                orig_path = tokens[i + 1]
            i += 2
        else:
            i += 1

        if x == "?" and y == "?":
            untracked.append(path)
            continue
        if x == "!" and y == "!":
            continue
        if x != " ":
            item = {"path": path, "code": x, "status": STATUS_NAMES.get(x, x)}
            if orig_path:
                item["from"] = orig_path
            staged.append(item)
        if y != " ":
            item = {"path": path, "code": y, "status": STATUS_NAMES.get(y, y)}
            if orig_path and x == " ":
                item["from"] = orig_path
            unstaged.append(item)
    return {"staged": staged, "unstaged": unstaged, "untracked": sorted(untracked)}


def parse_numstat_z(stdout: str) -> dict[str, dict]:
    """Parses `git diff --numstat -z` output into per-path addition/deletion counts."""
    stats: dict[str, dict] = {}
    parts = stdout.split("\0")
    i = 0
    while i < len(parts):
        entry = parts[i]
        if not entry:
            i += 1
            continue
        cols = entry.split("\t", 2)
        if len(cols) != 3:
            i += 1
            continue
        add_s, del_s, rest = cols
        if rest == "" and i + 2 < len(parts):
            path = parts[i + 2]
            i += 3
        else:
            path = rest
            i += 1
        binary = add_s == "-" or del_s == "-"
        added = 0 if binary else int(add_s)
        removed = 0 if binary else int(del_s)
        prev = stats.get(path)
        if prev is not None:
            prev["added"] += added
            prev["removed"] += removed
            prev["binary"] = prev["binary"] or binary
        else:
            stats[path] = {"added": added, "removed": removed, "binary": binary}
    return stats


def read_untracked_preview(project_folder: str, rel_path: str) -> tuple[str, bool]:
    """Returns a diff-style bounded preview for an untracked regular file inside project_folder."""
    try:
        rel_path = validate_rel_path(rel_path, project_folder)
    except Failed:
        return "", False
    full_path = os.path.join(project_folder, *rel_path.split("/"))
    if os.path.islink(full_path):
        return "", False
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
    try:
        fd = os.open(full_path, flags)
    except OSError:
        return "", False
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            os.close(fd)
            return "", False
        with os.fdopen(fd, "rb") as f:
            raw = f.read(MAX_DIFF_BYTES + 1)
    except OSError as exc:
        return f"--- /dev/null\n+++ b/{rel_path}\n(cannot read file: {exc})", False
    truncated = len(raw) > MAX_DIFF_BYTES
    sample = raw[:MAX_DIFF_BYTES]
    if b"\x00" in sample:
        return f"--- /dev/null\n+++ b/{rel_path}\nBinary untracked file.", False
    text = sample.decode("utf-8", errors="replace")
    lines = text.splitlines()
    body = "\n".join(f"+{line}" for line in lines)
    header = f"--- /dev/null\n+++ b/{rel_path}\n@@ -0,0 +1,{len(lines)} @@\n"
    combined = header + body
    combined, cut = truncate_utf8(combined, MAX_DIFF_BYTES)
    return combined, truncated or cut


def tool_def(name: str, description: str, properties: dict | None = None, required: tuple = (), read_only: bool = False) -> dict:
    """Builds an MCP tool definition."""
    spec = {
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties or {},
            "required": list(required),
        },
    }
    if read_only:
        spec["annotations"] = {"readOnlyHint": True}
    return spec


TOOLS = [
    tool_def(
        "git_status",
        "Returns the current branch along with staged, unstaged, and untracked files.",
        read_only=True,
    ),
    tool_def(
        "git_diff_summary",
        "Returns changed files with added/removed line counts, and optionally a bounded unified diff for one validated relative path.",
        {
            "path": {"type": "string", "description": "Optional repository-relative path for a bounded unified diff."},
            "staged": {"type": "boolean", "description": "When true, inspect only staged (--cached) changes."},
        },
        read_only=True,
    ),
    tool_def(
        "git_log",
        "Returns bounded recent git commits (limit clamped to 1..50, default 20).",
        {
            "limit": {"type": "integer", "minimum": 1, "maximum": 50, "description": "Number of commits to return (1 to 50)."},
        },
        read_only=True,
    ),
    tool_def(
        "review_note",
        "Adds, lists, or clears structured review notes persisted in the workplace state folder.",
        {
            "action": {"type": "string", "enum": ["add", "list", "clear"], "description": "Action to perform."},
            "file": {"type": "string", "description": "Repository-relative file path (required for add, optional filter for list/clear)."},
            "line": {"type": "integer", "minimum": 1, "description": "Optional 1-based line number for add."},
            "severity": {"type": "string", "enum": list(SEVERITIES), "description": "Finding severity for add (default info)."},
            "note": {"type": "string", "description": "Finding text for add (1 to 2000 characters)."},
        },
        required=("action",),
    ),
    tool_def(
        "view_diff",
        "Selects a changed file to display in the diff surface (surface select/open action).",
        {
            "uri": {"type": "string", "description": "Surface URI."},
            "target": {"type": "string", "description": "Repository-relative path of the changed file to show."},
        },
    ),
    tool_def(
        "refresh",
        "Refreshes all subscribed code-review surfaces from the current git working tree.",
        {
            "uri": {"type": "string", "description": "Surface URI."},
            "target": {"type": "string", "description": "Optional target id."},
        },
        read_only=True,
    ),
]


class CodeReviewServer:
    """Holds shared workplace state, git queries, review notes, and surface rendering."""

    def __init__(self, project_folder: str, state_dir: str):
        self.project_folder = project_folder
        self.state_dir = state_dir
        self.notes_path = os.path.join(state_dir, "notes.json")
        self.lock = threading.RLock()
        self.selected_file: str | None = None
        self.subscribed: set[str] = set()
        self.streams: list[queue.Queue] = []
        self.sessions: set[str] = set()
        self.notes: list[dict] = []
        self.next_note_id = 1
        os.makedirs(self.state_dir, exist_ok=True)
        self._load_notes()

    def _load_notes(self) -> None:
        if not os.path.isfile(self.notes_path):
            return
        try:
            with open(self.notes_path, "r", encoding="utf-8") as f:
                data = json.load(f)
            if isinstance(data, dict) and isinstance(data.get("notes"), list):
                loaded = [n for n in data["notes"] if isinstance(n, dict)][:MAX_NOTES]
                self.notes = loaded
                max_id = max((int(n.get("id", 0)) for n in loaded), default=0)
                self.next_note_id = max(max_id + 1, int(data.get("next_id", max_id + 1)))
        except (OSError, ValueError, TypeError):
            self.notes = []
            self.next_note_id = 1

    def _save_notes(self) -> None:
        os.makedirs(self.state_dir, exist_ok=True)
        payload = {"next_id": self.next_note_id, "notes": self.notes}
        raw = json.dumps(payload, indent=2, ensure_ascii=False).encode("utf-8")
        fd, tmp_path = tempfile.mkstemp(dir=self.state_dir, prefix=".notes.", suffix=".tmp")
        try:
            with os.fdopen(fd, "wb") as f:
                f.write(raw)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp_path, self.notes_path)
        except Exception:
            try:
                os.unlink(tmp_path)
            except OSError:
                pass
            raise

    def notify_changed(self, uris: list[str] | None = None) -> None:
        """Broadcasts `notifications/resources/updated` to open SSE streams."""
        with self.lock:
            targets = [u for u in (uris or [u for u, _, _, _ in SURFACES]) if u in self.subscribed]
            for uri in targets:
                event = {"jsonrpc": "2.0", "method": "notifications/resources/updated", "params": {"uri": uri}}
                frame = f"data: {json.dumps(event)}\n\n".encode("utf-8")
                for q in list(self.streams):
                    q.put(frame)

    def _git_status_data(self) -> dict:
        ensure_git_repo(self.project_folder)
        branch = current_branch(self.project_folder)
        rc, out, err = run_git(self.project_folder, ["status", "--porcelain=v1", "-z", "-uall", "--"])
        if rc != 0:
            raise Failed(f"git status failed: {err.strip() or rc}")
        parsed = parse_status_z(out)
        clean = not (parsed["staged"] or parsed["unstaged"] or parsed["untracked"])
        return {
            "branch": branch,
            "clean": clean,
            "staged": parsed["staged"],
            "unstaged": parsed["unstaged"],
            "untracked": parsed["untracked"],
        }

    def _collect_changes(self, staged_only: bool = False, rel_path: str | None = None) -> list[dict]:
        """Combines git status and numstat into a sorted per-file change list."""
        status_data = self._git_status_data()
        path_args = ["--", rel_path] if rel_path is not None else ["--"]

        rc_c, out_c, err_c = run_git(self.project_folder, ["diff", "--cached", "--numstat", "-z", *path_args])
        if rc_c != 0:
            raise Failed(f"git diff --cached failed: {err_c.strip() or rc_c}")
        cached_stats = parse_numstat_z(out_c)

        unstaged_stats: dict[str, dict] = {}
        if not staged_only:
            rc_u, out_u, err_u = run_git(self.project_folder, ["diff", "--numstat", "-z", *path_args])
            if rc_u != 0:
                raise Failed(f"git diff failed: {err_u.strip() or rc_u}")
            unstaged_stats = parse_numstat_z(out_u)

        staged_map = {item["path"]: item["status"] for item in status_data["staged"]}
        unstaged_map = {item["path"]: item["status"] for item in status_data["unstaged"]}
        untracked_set = set(status_data["untracked"])

        all_paths = set(cached_stats) | set(staged_map)
        if not staged_only:
            all_paths |= set(unstaged_stats) | set(unstaged_map) | untracked_set
        if rel_path is not None:
            all_paths = {p for p in all_paths if p == rel_path}

        rows: list[dict] = []
        for path in sorted(all_paths):
            st_c = cached_stats.get(path, {"added": 0, "removed": 0, "binary": False})
            st_u = unstaged_stats.get(path, {"added": 0, "removed": 0, "binary": False})
            in_staged = path in staged_map or path in cached_stats
            in_unstaged = (not staged_only) and (path in unstaged_map or path in unstaged_stats)
            is_untracked = (not staged_only) and (path in untracked_set)

            if is_untracked:
                state = "untracked"
            elif in_staged and in_unstaged:
                state = f"staged({staged_map.get(path, 'modified')})+{unstaged_map.get(path, 'modified')}"
            elif in_staged:
                state = f"staged({staged_map.get(path, 'modified')})"
            else:
                state = unstaged_map.get(path, "modified")

            rows.append({
                "path": path,
                "status": state,
                "added": st_c["added"] + st_u["added"],
                "removed": st_c["removed"] + st_u["removed"],
                "binary": st_c["binary"] or st_u["binary"],
                "staged": in_staged,
                "unstaged": in_unstaged,
                "untracked": is_untracked,
            })
        return rows

    def _file_diff(self, rel_path: str, staged_only: bool = False) -> tuple[str, bool]:
        """Returns a bounded unified diff (or untracked preview) for a validated relative path."""
        ensure_git_repo(self.project_folder)
        chunks: list[tuple[str, str]] = []
        rc_c, out_c, err_c = run_git(self.project_folder, ["diff", "--cached", "--", rel_path])
        if rc_c != 0:
            raise Failed(f"git diff --cached failed: {err_c.strip() or rc_c}")
        if out_c:
            chunks.append(("staged", out_c))

        if not staged_only:
            rc_u, out_u, err_u = run_git(self.project_folder, ["diff", "--", rel_path])
            if rc_u != 0:
                raise Failed(f"git diff failed: {err_u.strip() or rc_u}")
            if out_u:
                chunks.append(("unstaged", out_u))

        if len(chunks) == 2:
            combined = f"# Staged changes ({rel_path})\n{chunks[0][1]}\n# Unstaged changes ({rel_path})\n{chunks[1][1]}"
            return truncate_utf8(combined, MAX_DIFF_BYTES)
        if len(chunks) == 1:
            return truncate_utf8(chunks[0][1], MAX_DIFF_BYTES)

        if not staged_only:
            status_data = self._git_status_data()
            if rel_path in status_data["untracked"]:
                return read_untracked_preview(self.project_folder, rel_path)
        return "", False

    # --- Tool implementations ---

    def tool_git_status(self) -> dict:
        data = self._git_status_data()
        return {"content": [{"type": "text", "text": bounded_json_text(data)}]}

    def tool_git_diff_summary(self, args: dict) -> dict:
        staged_only = bool(args.get("staged", False))
        raw_path = args.get("path")
        rel_path = validate_rel_path(raw_path, self.project_folder) if raw_path is not None else None
        files = self._collect_changes(staged_only=staged_only, rel_path=rel_path)
        total_added = sum(f["added"] for f in files)
        total_removed = sum(f["removed"] for f in files)
        payload: dict = {
            "staged_only": staged_only,
            "files": files,
            "totals": {"files": len(files), "added": total_added, "removed": total_removed},
        }
        if rel_path is not None:
            diff_text, truncated = self._file_diff(rel_path, staged_only=staged_only)
            payload["path"] = rel_path
            payload["diff"] = diff_text
            payload["truncated"] = truncated
        return {"content": [{"type": "text", "text": bounded_json_text(payload)}]}

    def tool_git_log(self, args: dict) -> dict:
        ensure_git_repo(self.project_folder)
        raw_limit = args.get("limit", 20)
        if isinstance(raw_limit, bool) or not isinstance(raw_limit, int):
            raise Failed("limit must be an integer")
        limit = max(1, min(50, raw_limit))
        rc, out, err = run_git(
            self.project_folder,
            ["log", "-n", str(limit), "--date=iso-strict", "--format=%H%x1f%h%x1f%an%x1f%ad%x1f%s", "--"],
        )
        if rc != 0:
            lower = err.lower()
            if "does not have any commits" in lower or "bad default revision" in lower:
                return {"content": [{"type": "text", "text": bounded_json_text({"limit": limit, "commits": []})}]}
            raise Failed(f"git log failed: {err.strip() or rc}")
        commits = []
        for line in out.splitlines():
            parts = line.split("\x1f")
            if len(parts) == 5:
                commits.append({
                    "hash": parts[0],
                    "short_hash": parts[1],
                    "author": parts[2],
                    "date": parts[3],
                    "subject": parts[4],
                })
        return {"content": [{"type": "text", "text": bounded_json_text({"limit": limit, "commits": commits})}]}

    def tool_review_note(self, args: dict) -> dict:
        action = args.get("action")
        if action not in ("add", "list", "clear"):
            raise Failed("action must be one of: add, list, clear")

        with self.lock:
            if action == "list":
                filter_file = None
                if args.get("file") is not None:
                    filter_file = validate_rel_path(args["file"], self.project_folder)
                items = [n for n in self.notes if filter_file is None or n["file"] == filter_file]
                payload = {"action": "list", "count": len(items), "notes": items}
                return {"content": [{"type": "text", "text": bounded_json_text(payload)}]}

            if action == "clear":
                filter_file = None
                if args.get("file") is not None:
                    filter_file = validate_rel_path(args["file"], self.project_folder)
                before = len(self.notes)
                if filter_file is None:
                    self.notes = []
                else:
                    self.notes = [n for n in self.notes if n["file"] != filter_file]
                removed = before - len(self.notes)
                self._save_notes()
                self.notify_changed()
                payload = {"action": "clear", "removed": removed, "remaining": len(self.notes)}
                return {"content": [{"type": "text", "text": bounded_json_text(payload)}]}

            # action == "add"
            if len(self.notes) >= MAX_NOTES:
                raise Failed(f"maximum of {MAX_NOTES} review notes reached; clear older notes first")
            rel_file = validate_rel_path(args.get("file"), self.project_folder)
            line_val = args.get("line")
            line_num = None if line_val is None else validate_int(line_val, "line", 1)
            severity = args.get("severity", "info")
            if severity not in SEVERITIES:
                raise Failed(f"severity must be one of: {', '.join(SEVERITIES)}")
            raw_note = args.get("note")
            if not isinstance(raw_note, str) or not raw_note.strip():
                raise Failed("note must be a non-empty string")
            note_text = raw_note.strip()
            if len(note_text) > MAX_NOTE_CHARS:
                raise Failed(f"note exceeds maximum length of {MAX_NOTE_CHARS} characters")
            for ch in note_text:
                code = ord(ch)
                if (code < 32 and ch not in ("\n", "\t")) or code == 127:
                    raise Failed("note must not contain control characters")

            entry = {
                "id": self.next_note_id,
                "file": rel_file,
                "line": line_num,
                "severity": severity,
                "note": note_text,
                "created_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            }
            self.next_note_id += 1
            self.notes.append(entry)
            self._save_notes()
            self.notify_changed()
            payload = {"action": "add", "note": entry, "total": len(self.notes)}
            return {"content": [{"type": "text", "text": bounded_json_text(payload)}]}

    def tool_view_diff(self, args: dict) -> dict:
        target = args.get("target")
        with self.lock:
            if target is None or target == "":
                changes = self._collect_changes()
                if not changes:
                    return {"content": [{"type": "text", "text": "working tree is clean"}]}
                target = changes[0]["path"]
            elif isinstance(target, str) and (target.startswith("dir:") or target == "empty"):
                return {"content": [{"type": "text", "text": "select a changed file to view its diff"}]}
            rel_path = validate_rel_path(target, self.project_folder)
            self.selected_file = rel_path
            self.notify_changed([CHANGES_URI, DIFF_URI])
            return {"content": [{"type": "text", "text": f"showing diff for {rel_path}"}]}

    def tool_refresh(self) -> dict:
        self.notify_changed()
        return {"content": [{"type": "text", "text": "refreshed code-review surfaces"}]}

    def call_tool(self, name: str, args: dict) -> dict:
        if name == "git_status":
            return self.tool_git_status()
        if name == "git_diff_summary":
            return self.tool_git_diff_summary(args)
        if name == "git_log":
            return self.tool_git_log(args)
        if name == "review_note":
            return self.tool_review_note(args)
        if name == "view_diff":
            return self.tool_view_diff(args)
        if name == "refresh":
            return self.tool_refresh()
        raise KeyError(f"unknown tool: {name}")

    # --- Surface rendering ---

    def _note_counts_by_file(self) -> dict[str, int]:
        counts: dict[str, int] = {}
        for item in self.notes:
            f = item.get("file", "")
            counts[f] = counts.get(f, 0) + 1
        return counts

    def _render_changes_table(self, part: dict) -> dict:
        changes = self._collect_changes()
        note_counts = self._note_counts_by_file()
        offset = max(0, int(part.get("offset", 0)))
        limit = max(1, min(500, int(part.get("limit", 100))))
        sliced = changes[offset : offset + limit]
        rows = []
        for item in sliced:
            path = item["path"]
            added = "bin" if item["binary"] else f"+{item['added']}"
            removed = "bin" if item["binary"] else f"-{item['removed']}"
            notes = str(note_counts.get(path, 0))
            rows.append({"id": path, "cells": [path, item["status"], added, removed, notes]})
        return {
            "columns": ["Path", "Status", "Added", "Removed", "Notes"],
            "rows": rows,
            "offset": offset,
            "total": len(changes),
            "select": "view_diff",
            "open": "view_diff",
            "actions": [
                {"tool": "view_diff", "label": "View diff"},
                {"tool": "refresh", "label": "Refresh"},
            ],
        }

    def _render_tree(self) -> dict:
        changes = self._collect_changes()
        note_counts = self._note_counts_by_file()
        if not changes:
            return {
                "nodes": [{"id": "empty", "label": "Working tree clean", "depth": 0}],
                "actions": [{"tool": "refresh", "label": "Refresh"}],
            }

        root: dict = {"dirs": {}, "files": []}
        for item in changes:
            parts = item["path"].split("/")
            node = root
            for folder in parts[:-1]:
                node = node["dirs"].setdefault(folder, {"dirs": {}, "files": []})
            node["files"].append((parts[-1], item))

        nodes: list[dict] = []

        def emit(cur: dict, prefix: str, depth: int) -> None:
            for dirname in sorted(cur["dirs"]):
                dir_path = f"{prefix}/{dirname}" if prefix else dirname
                nodes.append({"id": f"dir:{dir_path}", "label": f"{dirname}/", "depth": depth})
                emit(cur["dirs"][dirname], dir_path, depth + 1)
            for filename, item in sorted(cur["files"], key=lambda pair: pair[0]):
                path = item["path"]
                stats = "bin" if item["binary"] else f"+{item['added']}/-{item['removed']}"
                n = note_counts.get(path, 0)
                note_tag = f", {n} note{'s' if n != 1 else ''}" if n else ""
                label = f"{filename} [{item['status']} {stats}{note_tag}]"
                nodes.append({"id": path, "label": label, "depth": depth})

        emit(root, "", 0)
        return {
            "nodes": nodes,
            "select": "view_diff",
            "open": "view_diff",
            "actions": [{"tool": "refresh", "label": "Refresh"}],
        }

    def _safe_diff_target(self, candidate: str | None) -> str | None:
        if not candidate:
            return None
        try:
            rel = validate_rel_path(candidate, self.project_folder)
        except Failed:
            return None
        full = os.path.join(self.project_folder, *rel.split("/"))
        if os.path.islink(full):
            return None
        return rel

    def _render_diff_code(self, part: dict) -> dict:
        changes = self._collect_changes()
        changed_paths = [c["path"] for c in changes]
        target = self._safe_diff_target(self.selected_file)
        if target is None or target not in changed_paths:
            target = next(
                (safe for p in changed_paths if (safe := self._safe_diff_target(p)) is not None),
                None,
            )

        if target is None:
            return {
                "language": "text",
                "lines": ["Working tree is clean."],
                "offset": 0,
                "total": 1,
                "actions": [{"tool": "refresh", "label": "Refresh"}],
            }

        diff_text, _ = self._file_diff(target, staged_only=False)
        file_notes = [n for n in self.notes if n["file"] == target]
        lines: list[str] = []
        if file_notes:
            for n in file_notes:
                loc = f"L{n['line']}" if n.get("line") is not None else "file"
                lines.append(f"# [{n['severity']}] {target}:{loc} - {n['note']}"[:MAX_LINE_CHARS])
            lines.append("")
        if diff_text:
            lines.extend(line[:MAX_LINE_CHARS] for line in diff_text.splitlines())
        else:
            lines.append(f"No textual diff available for {target}.")

        offset = max(0, int(part.get("offset", 0)))
        limit = max(1, min(500, int(part.get("limit", 200))))
        return {
            "language": "diff",
            "lines": lines[offset : offset + limit],
            "offset": offset,
            "total": len(lines),
            "actions": [{"tool": "refresh", "label": "Refresh"}],
        }

    def read_surface(self, uri: str, part: dict) -> tuple[str, dict]:
        with self.lock:
            try:
                if uri == CHANGES_URI:
                    return TABLE, self._render_changes_table(part)
                if uri == TREE_URI:
                    return TREE, self._render_tree()
                if uri == DIFF_URI:
                    return CODE, self._render_diff_code(part)
                raise KeyError(uri)
            except Failed as exc:
                msg = str(exc)
                if uri == CHANGES_URI:
                    return TABLE, {"columns": ["Message"], "rows": [{"id": "error", "cells": [msg]}], "offset": 0, "total": 1}
                if uri == TREE_URI:
                    return TREE, {"nodes": [{"id": "error", "label": msg, "depth": 0}]}
                if uri == DIFF_URI:
                    return CODE, {"language": "text", "lines": [msg], "offset": 0, "total": 1}
                raise

    # --- MCP JSON-RPC dispatcher ---

    def answer(self, body: dict) -> tuple[dict, str | None]:
        method = body.get("method")
        params = body.get("params") or {}
        if method == "initialize":
            session_id = uuid.uuid4().hex
            with self.lock:
                self.sessions.add(session_id)
            return (
                {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {"tools": {}, "resources": {"subscribe": True, "listChanged": False}},
                    "serverInfo": {"name": "code-review", "version": "1.0.0"},
                },
                session_id,
            )
        if method == "tools/list":
            return {"tools": TOOLS}, None
        if method == "tools/call":
            try:
                return self.call_tool(params.get("name", ""), params.get("arguments") or {}), None
            except Failed as exc:
                return {"isError": True, "content": [{"type": "text", "text": str(exc)}]}, None
        if method == "resources/list":
            return (
                {"resources": [{"uri": u, "name": n, "description": d, "mimeType": m} for u, n, d, m in SURFACES]},
                None,
            )
        if method == "resources/read":
            part = (params.get("_meta") or {}).get("bate/part") or {}
            uri = params["uri"]
            mime, doc = self.read_surface(uri, part)
            return {"contents": [{"uri": uri, "mimeType": mime, "text": json.dumps(doc)}]}, None
        if method == "resources/subscribe":
            with self.lock:
                self.subscribed.add(params["uri"])
            return {}, None
        if method == "resources/unsubscribe":
            with self.lock:
                self.subscribed.discard(params.get("uri"))
            return {}, None
        if method == "ping":
            return {}, None
        return {}, None


def make_handler(app: CodeReviewServer):
    """Creates an HTTP handler bound to `app`."""

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *args):
            pass

        def address_string(self):
            return "unix"

        def do_GET(self):
            q: queue.Queue = queue.Queue()
            with app.lock:
                app.streams.append(q)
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
                with app.lock:
                    if q in app.streams:
                        app.streams.remove(q)

        def do_DELETE(self):
            session_id = self.headers.get("mcp-session-id")
            if session_id:
                with app.lock:
                    app.sessions.discard(session_id)
            self.send_response(200)
            self.send_header("content-length", "0")
            self.end_headers()

        def do_POST(self):
            length = int(self.headers.get("content-length", "0"))
            raw = self.rfile.read(length) if length > 0 else b""
            try:
                body = json.loads(raw)
            except ValueError as exc:
                out = json.dumps({
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {"code": -32700, "message": f"Parse error: {exc}"},
                }).encode("utf-8")
                self.send_response(200)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(out)))
                self.end_headers()
                self.wfile.write(out)
                return

            if "id" not in body:
                self.send_response(202)
                self.send_header("content-length", "0")
                self.end_headers()
                return

            session_header = None
            try:
                res, session_header = app.answer(body)
                result = {"result": res}
            except (KeyError, ValueError, TypeError) as exc:
                result = {"error": {"code": -32602, "message": f"{type(exc).__name__}: {exc}"}}

            out = json.dumps({"jsonrpc": "2.0", "id": body["id"], **result}).encode("utf-8")
            self.send_response(200)
            self.send_header("content-type", "application/json")
            if session_header:
                self.send_header("mcp-session-id", session_header)
            self.send_header("content-length", str(len(out)))
            self.end_headers()
            self.wfile.write(out)

    return Handler


class UnixMCPServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True


def main() -> None:
    sock = os.environ.get("BATE_MCP_SOCKET") or os.environ["BATE_PROJECT_SOCKET"]
    state_dir = os.environ.get("BATE_PROJECT_STATE") or os.path.dirname(sock)
    project_folder = os.environ.get("BATE_WORK_DIR") or os.environ.get("BATE_PROJECT_FOLDER") or os.getcwd()

    app = CodeReviewServer(project_folder=project_folder, state_dir=state_dir)
    if os.path.exists(sock):
        try:
            os.unlink(sock)
        except OSError:
            pass

    threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
    UnixMCPServer(sock, make_handler(app)).serve_forever()


if __name__ == "__main__":
    main()
