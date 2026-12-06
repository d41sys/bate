#!/usr/bin/env python3
"""Zero-dependency conformance runner for Bate workplaces.

Usage:
    python3 workplaces/conformance.py [--no-live] [--require-live] [--json] <workplace_dir>...

Validates each workplace directory end-to-end:
  1. Directory hygiene: no symlinks or special files anywhere in the folder.
  2. `workplace.json` schema: name, semver version, description, author, program,
     needs (including egress host rules), and optional downloads.
  3. `roles/*.md` and `skills/*/SKILL.md`: bounded size (<= 64 KiB) and valid
     front-matter.
  4. Deterministic packing via `workplaces/pack.py`: packing twice produces
     byte-for-byte identical SHA-256, and unpacked entry count (<= 5,000) and
     unpacked bytes (<= 512 MiB) stay within Bate's pre-extraction caps.
  5. Live MCP conformance (enabled by default when runnable): starts the
     workplace program on a temporary Unix socket, verifies `initialize`,
     `notifications/initialized`, `tools/list`, `resources/list`, and
     `resources/read` on every advertised Bate Surface (`table`, `tree`, `code`,
     `notice`, `frame`), then terminates the server cleanly.
"""

from __future__ import annotations

import argparse
import hashlib
import http.client
import importlib.util
import io
import json
import os
import pathlib
import re
import shutil
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.parse
from dataclasses import dataclass, field
from typing import Any

MAX_MANIFEST_BYTES = 64 * 1024
MAX_DOC_BYTES = 64 * 1024
MAX_DESCRIPTION_CHARS = 500
MAX_AUTHOR_CHARS = 100
MAX_VERSION_CHARS = 40
MAX_ENTRY_CHARS = 200
MAX_URL_CHARS = 2000
MAX_LIST_ITEMS = 50
MAX_DOWNLOADS = 20
MAX_DOWNLOAD_SIZE = 16 << 30
MAX_ROLE_NAME_CHARS = 80
MAX_ROLE_BODY_CHARS = 8000
MAX_SKILL_DESCRIPTION_CHARS = 1024
MAX_UNPACKED_ENTRIES = 5_000
MAX_UNPACKED_BYTES = 512 << 20

NAME_RE = re.compile(r"^[a-z0-9_-]{1,40}$")
SKILL_NAME_RE = re.compile(r"^[a-z0-9-]{1,64}$")
SEMVER_RE = re.compile(
    r"^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)"
    r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
HOST_LABEL_RE = re.compile(r"^[a-z0-9-]+$")
SURFACE_MIME_RE = re.compile(r"^application/vnd\.bate\.([a-z0-9_-]+)\+json$")
SURFACE_KINDS = frozenset({"table", "tree", "code", "notice", "frame"})

ROLE_PERMISSION_KINDS = frozenset(
    {"read", "write", "run", "connector", "desktop", "apple_read", "apple_change"}
)
ROLE_PERMISSION_LEVELS = frozenset({"always", "ask", "never"})


@dataclass
class CheckResult:
    workplace: str
    passed: bool
    errors: list[str] = field(default_factory=list)
    pack_sha256: str | None = None
    pack_size: int | None = None
    unpacked_entries: int | None = None
    unpacked_bytes: int | None = None
    live_status: str = "skipped"
    tools_count: int | None = None
    surfaces_checked: list[str] = field(default_factory=list)


def _has_control_or_break(text: str) -> bool:
    for ch in text:
        code = ord(ch)
        if code < 0x20 or code == 0x7F or (0x80 <= code <= 0x9F) or ch in ("\u2028", "\u2029"):
            return True
    return False


def _check_line(what: str, value: Any, max_len: int, errors: list[str]) -> bool:
    if not isinstance(value, str):
        errors.append(f"`{what}` must be a string")
        return False
    if not value.strip() or len(value) > max_len or _has_control_or_break(value):
        errors.append(f"`{what}` must be one line of 1 to {max_len} characters")
        return False
    return True


def _check_string_list(what: str, value: Any, errors: list[str]) -> list[str]:
    if not isinstance(value, list):
        errors.append(f"`{what}` must be a list of strings")
        return []
    if len(value) > MAX_LIST_ITEMS:
        errors.append(f"`{what}` has at most {MAX_LIST_ITEMS} entries")
    out: list[str] = []
    for item in value:
        if _check_line(what, item, MAX_ENTRY_CHARS, errors):
            out.append(item)
    return out


def _is_safe_relative_path(raw: str) -> bool:
    if not raw or raw.startswith("/") or "\\" in raw or _has_control_or_break(raw):
        return False
    parts = raw.split("/")
    return all(p not in ("", ".", "..") for p in parts)


def _check_host_rule(rule: str) -> bool:
    lowered = rule.lower()
    if ":" in lowered:
        host_part, port_str = lowered.rsplit(":", 1)
        if not port_str.isdigit():
            return False
        port = int(port_str)
        if not (1 <= port <= 65535):
            return False
    else:
        host_part = lowered
    if host_part.startswith("*."):
        host_part = host_part[2:]
    if not host_part:
        return False
    return all(bool(HOST_LABEL_RE.match(label)) for label in host_part.split("."))


def _check_https_url(url: str) -> bool:
    parsed = urllib.parse.urlsplit(url)
    if parsed.scheme != "https":
        return False
    if not parsed.hostname or "@" in parsed.netloc:
        return False
    return True


def check_symlinks_and_file_types(folder: pathlib.Path, errors: list[str]) -> None:
    if os.path.islink(folder):
        errors.append(f"{folder}: workplace root must not be a symlink")
        return
    if not folder.is_dir():
        errors.append(f"{folder}: not a directory")
        return
    for root, dirs, files in os.walk(folder, followlinks=False):
        root_path = pathlib.Path(root)
        for name in dirs + files:
            entry = root_path / name
            rel = entry.relative_to(folder)
            st = os.lstat(entry)
            mode = st.st_mode
            if stat.S_ISLNK(mode):
                errors.append(f"{rel}: symlinks are not allowed inside a workplace")
            elif not (stat.S_ISREG(mode) or stat.S_ISDIR(mode)):
                errors.append(f"{rel}: only plain files and directories are allowed")


def validate_manifest(folder: pathlib.Path, errors: list[str]) -> dict[str, Any] | None:
    manifest_path = folder / "workplace.json"
    if os.path.islink(manifest_path):
        errors.append("workplace.json must not be a symlink")
        return None
    if not manifest_path.is_file():
        errors.append("missing workplace.json")
        return None
    size = manifest_path.stat().st_size
    if size > MAX_MANIFEST_BYTES:
        errors.append(f"workplace.json is larger than {MAX_MANIFEST_BYTES} bytes")
        return None
    try:
        raw = manifest_path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        errors.append(f"cannot read workplace.json as UTF-8: {exc}")
        return None
    try:
        data = json.loads(raw)
    except json.JSONDecodeError as exc:
        errors.append(f"workplace.json is not valid JSON: {exc}")
        return None
    if not isinstance(data, dict):
        errors.append("workplace.json must be a JSON object")
        return None

    name = data.get("name")
    if not isinstance(name, str) or not NAME_RE.match(name) or "__" in name:
        errors.append("`name` must be 1 to 40 characters of a-z, 0-9, _ and -, without `__`")

    version = data.get("version")
    if not isinstance(version, str) or len(version) > MAX_VERSION_CHARS or _has_control_or_break(version) or not SEMVER_RE.match(version):
        errors.append("`version` must be a valid semver string of at most 40 characters")

    if "description" in data and data["description"] is not None:
        _check_line("description", data["description"], MAX_DESCRIPTION_CHARS, errors)

    if "author" in data and data["author"] is not None:
        _check_line("author", data["author"], MAX_AUTHOR_CHARS, errors)

    program = data.get("program")
    if not isinstance(program, dict):
        errors.append("`program` must be a JSON object")
    else:
        command = program.get("command")
        if _check_line("program.command", command, MAX_ENTRY_CHARS, errors):
            assert isinstance(command, str)
            if "/" in command:
                if not _is_safe_relative_path(command):
                    errors.append(
                        "`program.command` must be a relative path inside the workplace folder"
                    )
                else:
                    cmd_path = folder / command
                    if os.path.islink(cmd_path) or not cmd_path.is_file():
                        errors.append(f"`program.command` ({command}) is not a file in the workplace")
                    elif not (cmd_path.stat().st_mode & 0o100):
                        errors.append(f"`program.command` ({command}) is not executable")
        if "args" in program and program["args"] is not None:
            _check_string_list("program.args", program["args"], errors)

    needs = data.get("needs")
    if needs is not None:
        if not isinstance(needs, dict):
            errors.append("`needs` must be a JSON object")
        else:
            if "folders" in needs and needs["folders"] is not None:
                _check_string_list("needs.folders", needs["folders"], errors)
            if "hosts" in needs and needs["hosts"] is not None:
                for host in _check_string_list("needs.hosts", needs["hosts"], errors):
                    if not _check_host_rule(host):
                        errors.append(f"`needs.hosts`: invalid host rule {host!r}")
            if "commands" in needs and needs["commands"] is not None:
                _check_string_list("needs.commands", needs["commands"], errors)

    downloads = data.get("downloads")
    if downloads is not None:
        if not isinstance(downloads, list):
            errors.append("`downloads` must be a list")
        else:
            if len(downloads) > MAX_DOWNLOADS:
                errors.append(f"`downloads` has at most {MAX_DOWNLOADS} entries")
            seen_dests: set[str] = set()
            for idx, entry in enumerate(downloads):
                prefix = f"downloads[{idx}]"
                if not isinstance(entry, dict):
                    errors.append(f"{prefix} must be a JSON object")
                    continue
                url = entry.get("url")
                if _check_line(f"{prefix}.url", url, MAX_URL_CHARS, errors):
                    assert isinstance(url, str)
                    if not _check_https_url(url):
                        errors.append(f"`{prefix}.url` must be an https:// URL without credentials")
                dl_size = entry.get("size")
                if isinstance(dl_size, bool) or not isinstance(dl_size, int) or not (1 <= dl_size <= MAX_DOWNLOAD_SIZE):
                    errors.append(f"`{prefix}.size` must be an integer between 1 and {MAX_DOWNLOAD_SIZE}")
                sha = entry.get("sha256")
                if not isinstance(sha, str) or not SHA256_RE.match(sha):
                    errors.append(f"`{prefix}.sha256` must be 64 lowercase hex digits")
                dest = entry.get("dest")
                if _check_line(f"{prefix}.dest", dest, MAX_ENTRY_CHARS, errors):
                    assert isinstance(dest, str)
                    if not _is_safe_relative_path(dest):
                        errors.append(f"`{prefix}.dest` must be a relative path inside the workplace folder")
                    elif dest == "workplace.json":
                        errors.append(f"`{prefix}.dest` must not overwrite workplace.json")
                    elif dest in seen_dests:
                        errors.append(f"`{prefix}.dest` ({dest!r}) is used twice")
                    else:
                        seen_dests.add(dest)
                unpack = entry.get("unpack")
                if unpack is not None and unpack not in ("tar.gz", "zip"):
                    errors.append(f"`{prefix}.unpack` must be 'tar.gz', 'zip', or omitted")

    return data


def _split_front_matter(text: str, rel: str, errors: list[str]) -> tuple[list[str], str] | None:
    lines = text.splitlines(keepends=True)
    if not lines or lines[0].rstrip("\r\n") != "---":
        errors.append(f"{rel}: must start with a `---` front-matter line")
        return None
    head: list[str] = []
    closed_idx: int | None = None
    for idx in range(1, len(lines)):
        if lines[idx].rstrip("\r\n") == "---":
            closed_idx = idx
            break
        head.append(lines[idx].rstrip("\r\n"))
    if closed_idx is None:
        errors.append(f"{rel}: front matter has no closing `---` line")
        return None
    body = "".join(lines[closed_idx + 1 :]).strip()
    return head, body


def _unquote(value: str) -> str:
    return value.strip().strip("\"'").strip()


def validate_roles(folder: pathlib.Path, errors: list[str]) -> None:
    roles_dir = folder / "roles"
    if not roles_dir.exists() and not os.path.islink(roles_dir):
        return
    if os.path.islink(roles_dir) or not roles_dir.is_dir():
        errors.append("roles: must be a regular directory")
        return
    for entry in sorted(roles_dir.iterdir()):
        if not entry.name.endswith(".md"):
            continue
        rel = str(entry.relative_to(folder))
        if os.path.islink(entry) or not entry.is_file():
            errors.append(f"{rel}: must be a regular file")
            continue
        if entry.stat().st_size > MAX_DOC_BYTES:
            errors.append(f"{rel}: exceeds {MAX_DOC_BYTES} bytes")
            continue
        try:
            text = entry.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as exc:
            errors.append(f"{rel}: cannot read as UTF-8: {exc}")
            continue
        parsed = _split_front_matter(text, rel, errors)
        if parsed is None:
            continue
        head, body = parsed
        if len(body) > MAX_ROLE_BODY_CHARS:
            errors.append(f"{rel}: instructions exceed {MAX_ROLE_BODY_CHARS} characters")
        seen_keys: set[str] = set()
        role_name = ""
        for raw_line in head:
            line = raw_line.strip()
            if not line or line.startswith("#"):
                continue
            if ":" not in line:
                errors.append(f"{rel}: front-matter line {line!r} is not `key: value`")
                continue
            key, val = line.split(":", 1)
            key = key.strip()
            val = _unquote(val)
            if key in seen_keys:
                errors.append(f"{rel}: duplicate front-matter key `{key}`")
                continue
            seen_keys.add(key)
            if key == "name":
                role_name = val
            elif key in ("model", "effort"):
                if not val:
                    errors.append(f"{rel}: `{key}` must not be empty")
            elif key == "skills":
                for skill in (s.strip() for s in val.split(",") if s.strip()):
                    if not SKILL_NAME_RE.match(skill):
                        errors.append(f"{rel}: invalid skill name {skill!r}")
            elif key in ROLE_PERMISSION_KINDS:
                if val not in ROLE_PERMISSION_LEVELS:
                    errors.append(f"{rel}: `{key}` must be `always`, `ask`, or `never`")
                elif key == "apple_change" and val == "always":
                    errors.append(f"{rel}: `apple_change` cannot be `always`")
            else:
                errors.append(f"{rel}: unknown role front-matter key `{key}`")
        if not role_name or len(role_name) > MAX_ROLE_NAME_CHARS or _has_control_or_break(role_name):
            errors.append(f"{rel}: `name` must be 1 to {MAX_ROLE_NAME_CHARS} characters")


def validate_skills(folder: pathlib.Path, errors: list[str]) -> None:
    skills_dir = folder / "skills"
    if not skills_dir.exists() and not os.path.islink(skills_dir):
        return
    if os.path.islink(skills_dir) or not skills_dir.is_dir():
        errors.append("skills: must be a regular directory")
        return
    for entry in sorted(skills_dir.iterdir()):
        if entry.name == "__pycache__":
            continue
        rel_dir = str(entry.relative_to(folder))
        if os.path.islink(entry) or not entry.is_dir():
            errors.append(f"{rel_dir}: each entry in skills/ must be a regular directory")
            continue
        if not SKILL_NAME_RE.match(entry.name):
            errors.append(f"{rel_dir}: skill folder name must match [a-z0-9-]{{1,64}}")
        skill_md = entry / "SKILL.md"
        rel = str(skill_md.relative_to(folder))
        if os.path.islink(skill_md) or not skill_md.is_file():
            errors.append(f"{rel}: missing regular SKILL.md")
            continue
        if skill_md.stat().st_size > MAX_DOC_BYTES:
            errors.append(f"{rel}: exceeds {MAX_DOC_BYTES} bytes")
            continue
        try:
            text = skill_md.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as exc:
            errors.append(f"{rel}: cannot read as UTF-8: {exc}")
            continue
        parsed = _split_front_matter(text, rel, errors)
        if parsed is None:
            continue
        head, _ = parsed
        fields: dict[str, str] = {}
        for raw_line in head:
            if ":" not in raw_line:
                continue
            key, val = raw_line.split(":", 1)
            key = key.strip()
            if key in ("name", "description", "author"):
                fields[key] = _unquote(val)
        skill_name = fields.get("name")
        if not skill_name or not SKILL_NAME_RE.match(skill_name):
            errors.append(f"{rel}: `name` must be 1 to 64 characters of a-z, 0-9, and -")
        elif skill_name != entry.name:
            errors.append(f"{rel}: `name` ({skill_name!r}) must match folder name ({entry.name!r})")
        description = fields.get("description")
        if not description or len(description) > MAX_SKILL_DESCRIPTION_CHARS or _has_control_or_break(description):
            errors.append(f"{rel}: `description` must be one line of 1 to {MAX_SKILL_DESCRIPTION_CHARS} characters")
        if "author" in fields:
            author = fields["author"]
            if not author or len(author) > MAX_AUTHOR_CHARS or _has_control_or_break(author):
                errors.append(f"{rel}: `author` must be one line of 1 to {MAX_AUTHOR_CHARS} characters")


def _load_pack_module() -> Any:
    pack_path = pathlib.Path(__file__).resolve().parent / "pack.py"
    spec = importlib.util.spec_from_file_location("_bate_workplaces_pack", pack_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot load {pack_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def validate_deterministic_pack(
    folder: pathlib.Path, errors: list[str]
) -> tuple[str | None, int | None, int | None, int | None]:
    pack_mod = _load_pack_module()
    try:
        first = pack_mod.pack(str(folder))
        second = pack_mod.pack(str(folder))
    except SystemExit as exc:
        errors.append(f"pack.py rejected folder: {exc}")
        return None, None, None, None
    except Exception as exc:
        errors.append(f"pack.py failed: {exc}")
        return None, None, None, None

    sha_first = hashlib.sha256(first).hexdigest()
    sha_second = hashlib.sha256(second).hexdigest()
    if first != second or sha_first != sha_second:
        errors.append(f"pack.py output is not deterministic ({sha_first} != {sha_second})")
        return None, None, None, None

    try:
        with tarfile.open(fileobj=io.BytesIO(first), mode="r:gz") as tf:
            members = tf.getmembers()
    except tarfile.TarError as exc:
        errors.append(f"packed archive is not readable as tar.gz: {exc}")
        return sha_first, len(first), None, None

    entry_count = len(members)
    if entry_count == 0:
        errors.append("packed archive has no entries")
    if entry_count > MAX_UNPACKED_ENTRIES:
        errors.append(f"packed archive has {entry_count} entries, exceeding cap {MAX_UNPACKED_ENTRIES}")

    total_bytes = 0
    has_manifest = False
    for member in members:
        if not (member.isfile() or member.isdir()):
            errors.append(f"packed archive member {member.name!r} is not a regular file or directory")
        if not _is_safe_relative_path(member.name.rstrip("/")):
            errors.append(f"packed archive member {member.name!r} has an unsafe path")
        if member.name == "workplace.json" and member.isfile():
            has_manifest = True
        total_bytes += member.size

    if not has_manifest:
        errors.append("packed archive does not contain top-level workplace.json")
    if total_bytes > MAX_UNPACKED_BYTES:
        errors.append(f"packed archive unpacks to {total_bytes} bytes, exceeding cap {MAX_UNPACKED_BYTES}")

    return sha_first, len(first), entry_count, total_bytes


class _UnixHTTPConnection(http.client.HTTPConnection):
    def __init__(self, socket_path: str, timeout: float = 10.0) -> None:
        super().__init__("localhost", timeout=timeout)
        self._socket_path = socket_path

    def connect(self) -> None:
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(self.timeout)
        sock.connect(self._socket_path)
        self.sock = sock


class _McpClient:
    def __init__(self, socket_path: str) -> None:
        self._socket_path = socket_path
        self._session_id: str | None = None
        self._next_id = 1

    def _post(self, payload: dict[str, Any]) -> tuple[int, dict[str, str], str]:
        body = json.dumps(payload).encode("utf-8")
        headers = {
            "Host": "localhost",
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "Content-Length": str(len(body)),
        }
        if self._session_id is not None:
            headers["Mcp-Session-Id"] = self._session_id
        conn = _UnixHTTPConnection(self._socket_path, timeout=10.0)
        try:
            conn.request("POST", "/mcp", body=body, headers=headers)
            resp = conn.getresponse()
            resp_headers = {k.lower(): v for k, v in resp.getheaders()}
            raw = resp.read().decode("utf-8")
            if "mcp-session-id" in resp_headers:
                self._session_id = resp_headers["mcp-session-id"]
            return resp.status, resp_headers, raw
        finally:
            conn.close()

    @staticmethod
    def _parse_sse(raw: str) -> list[dict[str, Any]]:
        messages: list[dict[str, Any]] = []
        data_parts: list[str] = []
        for line in raw.splitlines() + [""]:
            if line.startswith("data:"):
                data_parts.append(line[5:].lstrip())
            elif not line and data_parts:
                messages.append(json.loads("\n".join(data_parts)))
                data_parts.clear()
        return messages

    def notify(self, method: str, params: dict[str, Any] | None = None) -> None:
        payload: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            payload["params"] = params
        status, _, _ = self._post(payload)
        if status not in (200, 202, 204):
            raise RuntimeError(f"notification `{method}` returned HTTP {status}")

    def request(self, method: str, params: dict[str, Any] | None = None) -> Any:
        req_id = self._next_id
        self._next_id += 1
        payload: dict[str, Any] = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            payload["params"] = params
        status, headers, raw = self._post(payload)
        if status >= 300:
            raise RuntimeError(f"MCP `{method}` returned HTTP {status}: {raw[:200]}")
        content_type = headers.get("content-type", "")
        if content_type.startswith("text/event-stream"):
            events = self._parse_sse(raw)
            reply = next((ev for ev in events if ev.get("id") == req_id), None)
            if reply is None:
                raise RuntimeError(f"MCP `{method}` SSE stream held no reply for id {req_id}")
        else:
            reply = json.loads(raw)
        if not isinstance(reply, dict):
            raise RuntimeError(f"MCP `{method}` reply is not a JSON object")
        if reply.get("jsonrpc") != "2.0":
            raise RuntimeError(f"MCP `{method}` reply missing jsonrpc='2.0'")
        if reply.get("id") != req_id:
            raise RuntimeError(f"MCP `{method}` reply id {reply.get('id')!r} != {req_id!r}")
        if "error" in reply and reply["error"] is not None:
            raise RuntimeError(f"MCP `{method}` returned JSON-RPC error: {reply['error']}")
        if "result" not in reply:
            raise RuntimeError(f"MCP `{method}` reply missing `result`")
        return reply["result"]


def _validate_surface_document(uri: str, kind: str, doc: Any, errors: list[str]) -> None:
    if not isinstance(doc, dict):
        errors.append(f"surface {uri} ({kind}): decoded JSON must be an object")
        return

    if kind == "table":
        rows = doc.get("rows")
        if not isinstance(rows, list):
            errors.append(f"surface {uri} (table): missing list `rows`")
        else:
            for idx, row in enumerate(rows):
                if not isinstance(row, dict) or not isinstance(row.get("cells"), list):
                    errors.append(f"surface {uri} (table): rows[{idx}] must be an object with list `cells`")
                    break
                if "id" in row and not isinstance(row["id"], str):
                    errors.append(f"surface {uri} (table): rows[{idx}].id must be a string")
                    break
        if "columns" in doc and not isinstance(doc["columns"], list):
            errors.append(f"surface {uri} (table): `columns` must be a list")
    elif kind == "tree":
        nodes = doc.get("nodes")
        if not isinstance(nodes, list):
            errors.append(f"surface {uri} (tree): missing list `nodes`")
        else:
            for idx, node in enumerate(nodes):
                if not isinstance(node, dict) or "label" not in node:
                    errors.append(f"surface {uri} (tree): nodes[{idx}] must be an object with `label`")
                    break
                if "id" in node and not isinstance(node["id"], str):
                    errors.append(f"surface {uri} (tree): nodes[{idx}].id must be a string")
                    break
                depth = node.get("depth")
                if depth is not None and (isinstance(depth, bool) or not isinstance(depth, int) or depth < 0):
                    errors.append(f"surface {uri} (tree): nodes[{idx}].depth must be a non-negative integer")
                    break
    elif kind == "code":
        lines = doc.get("lines")
        if not isinstance(lines, list):
            errors.append(f"surface {uri} (code): missing list `lines`")
        if "language" in doc and doc["language"] is not None and not isinstance(doc["language"], str):
            errors.append(f"surface {uri} (code): `language` must be a string")
    elif kind == "notice":
        has_msg = isinstance(doc.get("message"), str) or isinstance(doc.get("text"), str) or isinstance(doc.get("lines"), list)
        if not has_msg:
            errors.append(f"surface {uri} (notice): must include string `message`/`text` or list `lines`")
    elif kind == "frame":
        has_body = any(
            isinstance(doc.get(k), str) and bool(doc.get(k))
            for k in ("url", "html", "src", "content")
        )
        if not has_body:
            errors.append(f"surface {uri} (frame): must include non-empty string `url`, `html`, `src`, or `content`")

    for opt_int in ("offset", "total"):
        if opt_int in doc and doc[opt_int] is not None:
            val = doc[opt_int]
            if isinstance(val, bool) or not isinstance(val, int) or val < 0:
                errors.append(f"surface {uri} ({kind}): `{opt_int}` must be a non-negative integer")

    for opt_tool in ("select", "open"):
        if opt_tool in doc and doc[opt_tool] is not None:
            val = doc[opt_tool]
            if not isinstance(val, str) or not val:
                errors.append(f"surface {uri} ({kind}): `{opt_tool}` must be a non-empty string")

    if "actions" in doc and doc["actions"] is not None:
        actions = doc["actions"]
        if not isinstance(actions, list):
            errors.append(f"surface {uri} ({kind}): `actions` must be a list")
        else:
            for idx, action in enumerate(actions):
                if not isinstance(action, dict) or not isinstance(action.get("tool"), str) or not action["tool"]:
                    errors.append(f"surface {uri} ({kind}): actions[{idx}] must have non-empty string `tool`")
                    break
                if "label" in action and not isinstance(action["label"], str):
                    errors.append(f"surface {uri} ({kind}): actions[{idx}].label must be a string")
                    break
                if "input" in action and not isinstance(action["input"], bool):
                    errors.append(f"surface {uri} ({kind}): actions[{idx}].input must be a boolean")
                    break


def _wait_for_socket(sock_path: str, proc: subprocess.Popen[bytes], timeout: float = 5.0) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            stderr_out = ""
            if proc.stderr is not None:
                stderr_out = proc.stderr.read().decode("utf-8", errors="replace").strip()
            raise RuntimeError(
                f"server exited prematurely with code {proc.returncode}"
                + (f": {stderr_out}" if stderr_out else "")
            )
        if os.path.exists(sock_path):
            probe = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                probe.settimeout(0.5)
                probe.connect(sock_path)
                return
            except OSError:
                pass
            finally:
                probe.close()
        time.sleep(0.02)
    raise RuntimeError(f"server did not listen on {sock_path} within {timeout:.1f}s")


def _stop_server(proc: subprocess.Popen[bytes]) -> None:
    try:
        try:
            if proc.stdin is not None and not proc.stdin.closed:
                proc.stdin.close()
        except OSError:
            pass
        try:
            proc.wait(timeout=2.0)
            return
        except subprocess.TimeoutExpired:
            pass
        proc.terminate()
        try:
            proc.wait(timeout=2.0)
            return
        except subprocess.TimeoutExpired:
            pass
        proc.kill()
        proc.wait(timeout=2.0)
    finally:
        for stream in (proc.stdin, proc.stdout, proc.stderr):
            if stream is not None and not stream.closed:
                try:
                    stream.close()
                except OSError:
                    pass


def validate_live_mcp(
    folder: pathlib.Path,
    manifest: dict[str, Any],
    require_live: bool,
    errors: list[str],
) -> tuple[str, int | None, list[str]]:
    downloads = manifest.get("downloads") or []
    missing_downloads = [
        d["dest"]
        for d in downloads
        if isinstance(d, dict) and isinstance(d.get("dest"), str) and not (folder / d["dest"]).exists()
    ]
    if missing_downloads:
        reason = f"external downloads not installed locally ({', '.join(missing_downloads)})"
        if require_live:
            errors.append(f"live MCP check required but cannot run: {reason}")
            return "failed", None, []
        return f"skipped ({reason})", None, []

    program = manifest.get("program")
    if not isinstance(program, dict) or not isinstance(program.get("command"), str):
        return "skipped (invalid program)", None, []

    cmd = program["command"]
    args = program.get("args") if isinstance(program.get("args"), list) else []
    if "/" in cmd:
        executable = str((folder / cmd).resolve())
    else:
        found = shutil.which(cmd)
        if found is None:
            reason = f"command `{cmd}` not found on PATH"
            if require_live:
                errors.append(f"live MCP check required but cannot run: {reason}")
                return "failed", None, []
            return f"skipped ({reason})", None, []
        executable = found

    surfaces_checked: list[str] = []
    tools_count: int | None = None

    with tempfile.TemporaryDirectory(prefix="bate-conf-", dir="/tmp") as tmp_dir:
        tmp = pathlib.Path(tmp_dir)
        state_dir = tmp / "state"
        work_dir = tmp / "work"
        state_dir.mkdir(mode=0o700)
        work_dir.mkdir(mode=0o700)
        sock_path = str(state_dir / "mcp")

        env = os.environ.copy()
        env["BATE_MCP_SOCKET"] = sock_path
        env["BATE_WORK_DIR"] = str(work_dir)
        env["BATE_PROJECT_SOCKET"] = sock_path
        env["BATE_PROJECT_FOLDER"] = str(work_dir)
        env["BATE_PROJECT_STATE"] = str(state_dir)

        proc = subprocess.Popen(
            [executable, *[str(a) for a in args]],
            cwd=str(folder),
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        try:
            _wait_for_socket(sock_path, proc)
            client = _McpClient(sock_path)

            init = client.request(
                "initialize",
                {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {"name": "bate-conformance", "version": "1.0.0"},
                },
            )
            if not isinstance(init, dict):
                errors.append("live MCP `initialize`: result must be an object")
                return "failed", None, surfaces_checked
            if not isinstance(init.get("protocolVersion"), str) or not init["protocolVersion"]:
                errors.append("live MCP `initialize`: missing `protocolVersion`")
            if not isinstance(init.get("capabilities"), dict):
                errors.append("live MCP `initialize`: missing object `capabilities`")
            server_info = init.get("serverInfo")
            if not isinstance(server_info, dict) or not isinstance(server_info.get("name"), str) or not server_info["name"]:
                errors.append("live MCP `initialize`: missing `serverInfo.name`")

            client.notify("notifications/initialized")

            tools_res = client.request("tools/list", {})
            if not isinstance(tools_res, dict) or not isinstance(tools_res.get("tools"), list):
                errors.append("live MCP `tools/list`: result must contain list `tools`")
            else:
                tools_list = tools_res["tools"]
                tools_count = len(tools_list)
                for idx, tool in enumerate(tools_list):
                    if not isinstance(tool, dict) or not isinstance(tool.get("name"), str) or not tool["name"]:
                        errors.append(f"live MCP `tools/list`: tools[{idx}] missing non-empty `name`")
                        break
                    if "inputSchema" in tool and not isinstance(tool["inputSchema"], dict):
                        errors.append(f"live MCP `tools/list`: tools[{idx}].inputSchema must be an object")
                        break

            caps = init.get("capabilities") if isinstance(init.get("capabilities"), dict) else {}
            if isinstance(caps.get("resources"), dict):
                res_list = client.request("resources/list", {})
                if not isinstance(res_list, dict) or not isinstance(res_list.get("resources"), list):
                    errors.append("live MCP `resources/list`: result must contain list `resources`")
                else:
                    for idx, resource in enumerate(res_list["resources"]):
                        if not isinstance(resource, dict):
                            errors.append(f"live MCP `resources/list`: resources[{idx}] must be an object")
                            continue
                        mime = resource.get("mimeType")
                        if not isinstance(mime, str):
                            continue
                        match = SURFACE_MIME_RE.match(mime)
                        if not match:
                            continue
                        kind = match.group(1)
                        if kind not in SURFACE_KINDS:
                            errors.append(f"live MCP `resources/list`: unknown Bate surface kind `{kind}`")
                            continue
                        uri = resource.get("uri")
                        if not isinstance(uri, str) or not uri or len(uri) > 500:
                            errors.append(f"live MCP `resources/list`: resources[{idx}] has invalid `uri`")
                            continue
                        read_res = client.request(
                            "resources/read",
                            {"uri": uri, "_meta": {"bate/part": {"offset": 0, "limit": 100}}},
                        )
                        if not isinstance(read_res, dict) or not isinstance(read_res.get("contents"), list) or not read_res["contents"]:
                            errors.append(f"live MCP `resources/read` ({uri}): missing non-empty `contents` list")
                            continue
                        first_content = read_res["contents"][0]
                        if not isinstance(first_content, dict):
                            errors.append(f"live MCP `resources/read` ({uri}): contents[0] must be an object")
                            continue
                        if first_content.get("mimeType") != mime:
                            errors.append(
                                f"live MCP `resources/read` ({uri}): mimeType {first_content.get('mimeType')!r} != {mime!r}"
                            )
                            continue
                        raw_text = first_content.get("text")
                        if not isinstance(raw_text, str):
                            errors.append(f"live MCP `resources/read` ({uri}): contents[0].text must be a string")
                            continue
                        try:
                            surface_doc = json.loads(raw_text)
                        except json.JSONDecodeError as exc:
                            errors.append(f"live MCP `resources/read` ({uri}): contents[0].text is not valid JSON: {exc}")
                            continue
                        _validate_surface_document(uri, kind, surface_doc, errors)
                        surfaces_checked.append(f"{uri} ({kind})")
        except Exception as exc:
            errors.append(f"live MCP conformance failed: {exc}")
            return "failed", tools_count, surfaces_checked
        finally:
            _stop_server(proc)

    status = "passed" if not errors else "failed"
    return status, tools_count, surfaces_checked


def check_workplace(
    workplace_dir: str | pathlib.Path,
    *,
    live: bool = True,
    require_live: bool = False,
) -> CheckResult:
    folder = pathlib.Path(workplace_dir)
    errors: list[str] = []

    check_symlinks_and_file_types(folder, errors)
    manifest = validate_manifest(folder, errors) if folder.is_dir() and not os.path.islink(folder) else None
    if folder.is_dir() and not os.path.islink(folder):
        validate_roles(folder, errors)
        validate_skills(folder, errors)

    pack_sha: str | None = None
    pack_size: int | None = None
    unpacked_entries: int | None = None
    unpacked_bytes: int | None = None
    if not errors:
        pack_sha, pack_size, unpacked_entries, unpacked_bytes = validate_deterministic_pack(folder, errors)

    live_status = "skipped (--no-live)"
    tools_count: int | None = None
    surfaces_checked: list[str] = []
    if live and manifest is not None and not errors:
        live_status, tools_count, surfaces_checked = validate_live_mcp(
            folder, manifest, require_live, errors
        )
    elif live and require_live and errors:
        live_status = "failed"

    return CheckResult(
        workplace=str(workplace_dir),
        passed=not errors,
        errors=errors,
        pack_sha256=pack_sha,
        pack_size=pack_size,
        unpacked_entries=unpacked_entries,
        unpacked_bytes=unpacked_bytes,
        live_status=live_status,
        tools_count=tools_count,
        surfaces_checked=surfaces_checked,
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Validate Bate workplace directories.")
    parser.add_argument("workplaces", nargs="+", help="Workplace directories to check")
    live_group = parser.add_mutually_exclusive_group()
    live_group.add_argument("--live", dest="live", action="store_true", default=True, help="Run live MCP checks when runnable (default)")
    live_group.add_argument("--no-live", dest="live", action="store_false", help="Skip live MCP checks")
    parser.add_argument("--require-live", action="store_true", help="Fail if live MCP checks cannot run")
    parser.add_argument("--json", dest="as_json", action="store_true", help="Emit JSON report")
    args = parser.parse_args(argv)
    if args.require_live and not args.live:
        parser.error("--no-live cannot be combined with --require-live")

    results = [
        check_workplace(path, live=args.live, require_live=args.require_live)
        for path in args.workplaces
    ]

    if args.as_json:
        print(json.dumps([r.__dict__ for r in results], indent=2))
    else:
        for res in results:
            status = "PASS" if res.passed else "FAIL"
            print(f"[{status}] {res.workplace}")
            if res.pack_sha256 is not None:
                print(
                    f"  pack: {res.pack_size} bytes, sha256={res.pack_sha256}, "
                    f"entries={res.unpacked_entries}, unpacked={res.unpacked_bytes} bytes"
                )
            print(f"  live: {res.live_status}")
            if res.tools_count is not None:
                print(f"  mcp: {res.tools_count} tools, {len(res.surfaces_checked)} surfaces ({', '.join(res.surfaces_checked)})")
            for err in res.errors:
                print(f"  ERROR: {err}", file=sys.stderr)

    return 0 if all(r.passed for r in results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
