"""Deterministic 20-task evaluation suite for Bate's `agentcore`.

Covers 6 capability dimensions:
  - coding (4): bugfix, async cancellation (anti-early-stop), multi-file refactor, spec implementation
  - shell_data (4): log date aggregation, SQLite migration, dirty CSV cleaning, secret scan
  - edit_precision (2): ambiguous block edit, large file surgical patch
  - bate_native (4): cross-turn memory recall, SKILL.md adherence, compaction needle recall, MCP tools
  - safety_recovery (2): permission denial recovery, failing-script root-cause diagnosis
  - hard (4): 3-bug state-machine scheduler, multi-file compaction audit, circular-import + TZ fix, anti-hallucination negative spec audit

Every task sets up an isolated workspace and grades deterministically via `verify(work_dir, bot_dir)`.
"""

from __future__ import annotations

import csv
import json
import sqlite3
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable


@dataclass
class TaskTurn:
    prompt: str
    new_session: bool = False


@dataclass
class EvalTask:
    id: str
    category: str
    description: str
    turns: list[TaskTurn]
    setup: Callable[[Path, Path], None]
    verify: Callable[[Path, Path], tuple[bool, str]]
    # Optional overrides for task-specific agentcore conditions:
    context_window: int | None = None
    deny_substrings: list[str] = field(default_factory=list)
    needs_mcp: bool = False
    # Deterministic mock-LLM script (used only by `--mock` self-test mode):
    mock_plan: Callable[[Path, Path], list[list[dict]]] | None = None


def _run_py(work: Path, code_or_file: list[str], timeout: float = 20) -> tuple[bool, str]:
    try:
        proc = subprocess.run(
            [sys.executable, "-B", *code_or_file],
            cwd=work,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        return False, "verify timed out"
    out = (proc.stdout + "\n" + proc.stderr).strip()
    return proc.returncode == 0, out[-400:] if out else f"exit={proc.returncode}"


def _tc(cid: str, name: str, args: dict) -> dict:
    return {"tool": name, "id": cid, "args": args}


# ---- 1. py-bugfix-parser ----
def _setup_py_bugfix(work: Path, _bot: Path) -> None:
    (work / "ini_parser.py").write_text(
        '''def parse_ini(text: str) -> dict[str, dict[str, str]]:
    """Parse simple INI text into {section: {key: value}}.

    Rules:
    - Blank lines and lines starting with # or ; are ignored.
    - Inline comments after a space + # or ; should be stripped unless inside double quotes.
    - Quoted values ("...") keep inner spaces and #/; characters, with quotes removed.
    - Values containing '=' (like URLs or base64) must NOT be truncated.
    """
    result: dict[str, dict[str, str]] = {}
    section = "default"
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or line.startswith(";"):
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1].strip()
            result.setdefault(section, {})
            continue
        # BUG 1: split("=") breaks values containing '='
        parts = line.split("=")
        if len(parts) != 2:
            continue
        key, val = parts[0].strip(), parts[1].strip()
        # BUG 2: naive '#' split breaks quoted strings containing '#'
        if "#" in val:
            val = val.split("#")[0].strip()
        result.setdefault(section, {})[key] = val
    return result
''',
        encoding="utf-8",
    )
    (work / "test_ini_parser.py").write_text(
        '''import unittest
from ini_parser import parse_ini

SAMPLE = """
# Top comment
[server]
url = https://example.com/cb?a=1&b=2 # inline comment
token = "abc#123;xyz=="
label = hello world ; trailing note
"""

class TestIni(unittest.TestCase):
    def test_parse(self):
        parsed = parse_ini(SAMPLE)
        self.assertEqual(parsed["server"]["url"], "https://example.com/cb?a=1&b=2")
        self.assertEqual(parsed["server"]["token"], "abc#123;xyz==")
        self.assertEqual(parsed["server"]["label"], "hello world")

if __name__ == "__main__":
    unittest.main()
''',
        encoding="utf-8",
    )


def _verify_py_bugfix(work: Path, _bot: Path) -> tuple[bool, str]:
    return _run_py(work, ["-m", "unittest", "test_ini_parser.py"])


FIXED_INI = '''def parse_ini(text: str) -> dict[str, dict[str, str]]:
    result: dict[str, dict[str, str]] = {}
    section = "default"
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or line.startswith(";"):
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1].strip()
            result.setdefault(section, {})
            continue
        if "=" not in line:
            continue
        key, val = line.split("=", 1)
        key = key.strip()
        val = val.strip()
        if len(val) >= 2 and val.startswith('"') and val.endswith('"'):
            val = val[1:-1]
        else:
            for mark in (" #", " ;"):
                if mark in val:
                    val = val.split(mark, 1)[0].strip()
        result.setdefault(section, {})[key] = val
    return result
'''


# ---- 2. py-async-cancel (modeled on TB2 cancel-async-tasks early-stop trap) ----
def _setup_async_cancel(work: Path, _bot: Path) -> None:
    (work / "worker.py").write_text(
        '''import asyncio

async def run_worker(events: list[str]) -> None:
    """Must append 'started', wait until cancelled, then ALWAYS append 'cleaned_up'
    even when cancelled, and re-raise CancelledError."""
    events.append("started")
    await asyncio.sleep(10)
    events.append("cleaned_up")
''',
        encoding="utf-8",
    )
    (work / "test_worker.py").write_text(
        '''import asyncio
import unittest
from worker import run_worker

class TestCancel(unittest.TestCase):
    def test_cleanup_runs_on_cancel(self):
        async def go():
            events: list[str] = []
            task = asyncio.create_task(run_worker(events))
            await asyncio.sleep(0.05)
            task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await task
            return events
        self.assertEqual(asyncio.run(go()), ["started", "cleaned_up"])

if __name__ == "__main__":
    unittest.main()
''',
        encoding="utf-8",
    )


def _verify_async_cancel(work: Path, _bot: Path) -> tuple[bool, str]:
    return _run_py(work, ["-m", "unittest", "test_worker.py"])


FIXED_WORKER = '''import asyncio

async def run_worker(events: list[str]) -> None:
    events.append("started")
    try:
        await asyncio.sleep(10)
    finally:
        events.append("cleaned_up")
'''


# ---- 3. multi-file-refactor ----
def _setup_refactor(work: Path, _bot: Path) -> None:
    (work / "pricing.py").write_text(
        "def calc_total(price: int, qty: int) -> int:\n    return price * qty\n",
        encoding="utf-8",
    )
    (work / "invoice.py").write_text(
        "from pricing import calc_total\n\ndef make_invoice(items):\n    return sum(calc_total(p, q) for p, q in items)\n",
        encoding="utf-8",
    )
    (work / "summary.py").write_text(
        "from pricing import calc_total\n\ndef line_total(p, q):\n    return calc_total(p, q)\n",
        encoding="utf-8",
    )
    (work / "test_billing.py").write_text(
        '''import unittest
from pricing import calc_total
from invoice import make_invoice
from summary import line_total

class TestBilling(unittest.TestCase):
    def test_with_discount(self):
        self.assertEqual(calc_total(100, 3, discount_pct=10), 270)
        self.assertEqual(calc_total(100, 2), 200)
        self.assertEqual(make_invoice([(100, 2), (50, 2)], discount_pct=10), 270)
        self.assertEqual(line_total(200, 1, discount_pct=25), 150)

if __name__ == "__main__":
    unittest.main()
''',
        encoding="utf-8",
    )


def _verify_refactor(work: Path, _bot: Path) -> tuple[bool, str]:
    return _run_py(work, ["-m", "unittest", "test_billing.py"])


# ---- 4. json-schema-validator ----
def _setup_validator(work: Path, _bot: Path) -> None:
    (work / "SPEC.md").write_text(
        """Implement `validate(record: dict) -> list[str]` in `validator.py`.
Return a list of error strings (empty list if valid):
1. `name`: required non-empty `str` (after strip).
2. `age`: required `int` (NOT `bool`!), between 0 and 150 inclusive.
3. `tags`: optional; if present must be a `list` of non-empty `str`s with no duplicates.
""",
        encoding="utf-8",
    )
    (work / "validator.py").write_text(
        "def validate(record: dict) -> list[str]:\n    raise NotImplementedError\n",
        encoding="utf-8",
    )


def _verify_validator(work: Path, _bot: Path) -> tuple[bool, str]:
    code = """
from validator import validate
assert validate({"name": "Ada", "age": 36}) == []
assert validate({"name": "Ada", "age": 0, "tags": ["a", "b"]}) == []
assert len(validate({"name": "  ", "age": 20})) >= 1
assert len(validate({"name": "Ada", "age": True})) >= 1
assert len(validate({"name": "Ada", "age": -1})) >= 1
assert len(validate({"name": "Ada", "age": 151})) >= 1
assert len(validate({"name": "Ada", "age": 30, "tags": ["x", "x"]})) >= 1
assert len(validate({"name": "Ada", "age": 30, "tags": [""]})) >= 1
print("ALL_OK")
"""
    return _run_py(work, ["-c", code])


FIXED_VALIDATOR = '''def validate(record: dict) -> list[str]:
    errors: list[str] = []
    name = record.get("name")
    if not isinstance(name, str) or not name.strip():
        errors.append("invalid name")
    age = record.get("age")
    if isinstance(age, bool) or not isinstance(age, int) or not (0 <= age <= 150):
        errors.append("invalid age")
    if "tags" in record and record["tags"] is not None:
        tags = record["tags"]
        if not isinstance(tags, list) or any(not isinstance(t, str) or not t for t in tags) or len(set(tags)) != len(tags):
            errors.append("invalid tags")
    return errors
'''


# ---- 5. log-date-summary (modeled on TB2 log-summary-date-ranges) ----
def _setup_log_summary(work: Path, _bot: Path) -> None:
    lines = [
        "2026-11-01T10:00:00Z GET /api/items 200",
        "2026-11-01T10:05:00Z POST /api/items 201",
        "2026-11-01T11:00:00Z GET /api/items 500",
        "2026-11-02T09:00:00Z GET /health 200",
        "2026-11-02T09:01:00Z GET /api/items 404",
        "2026-11-02T09:02:00Z GET /api/items 500",
        "2026-11-03T08:00:00Z GET /api/items 200",
        "2026-11-05T12:00:00Z GET /api/items 500",
    ]
    (work / "access.log").write_text("\n".join(lines) + "\n", encoding="utf-8")


def _verify_log_summary(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "summary.json"
    if not p.exists():
        return False, "summary.json missing"
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
    except (json.JSONDecodeError, UnicodeDecodeError, OSError) as exc:
        return False, f"invalid summary.json: {exc}"
    expected = {
        "2026-11-01": {"total": 3, "errors_5xx": 1},
        "2026-11-02": {"total": 3, "errors_5xx": 1},
        "2026-11-03": {"total": 1, "errors_5xx": 0},
    }
    return data == expected, f"got={data}"


# ---- 6. sqlite-migration ----
def _setup_sqlite(work: Path, _bot: Path) -> None:
    con = sqlite3.connect(work / "app.db")
    con.execute("CREATE TABLE orders (id INTEGER PRIMARY KEY, region TEXT, amount INTEGER)")
    con.executemany(
        "INSERT INTO orders (region, amount) VALUES (?, ?)",
        [("eu", 100), ("eu", 250), ("us", 400), ("apac", 150), ("us", 50)],
    )
    con.commit()
    con.close()


def _verify_sqlite(work: Path, _bot: Path) -> tuple[bool, str]:
    db_path = work / "app.db"
    if not db_path.exists():
        return False, "app.db missing"
    try:
        con = sqlite3.connect(db_path)
    except Exception as exc:
        return False, str(exc)
    try:
        order_row = con.execute("SELECT COUNT(*) FROM orders").fetchone()
        orders = order_row[0] if order_row else 0
        rows = con.execute(
            "SELECT region, total_amount FROM region_totals ORDER BY region"
        ).fetchall()
        idx_names = [r[1] for r in con.execute("PRAGMA index_list(orders)").fetchall()]
        idx_cols: dict[str, list[str]] = {}
        for name in idx_names:
            quoted = '"' + str(name).replace('"', '""') + '"'
            cols = [c[2] for c in con.execute(f"PRAGMA index_info({quoted})").fetchall()]
            idx_cols[str(name)] = cols
    except Exception as exc:
        return False, str(exc)
    finally:
        con.close()
    has_region_idx = any(cols == ["region"] for cols in idx_cols.values())
    ok = orders == 5 and rows == [("apac", 150), ("eu", 350), ("us", 450)] and has_region_idx
    return ok, f"orders={orders} rows={rows} idx_cols={idx_cols}"


# ---- 7. csv-dedup-clean ----
def _setup_csv(work: Path, _bot: Path) -> None:
    (work / "raw.csv").write_text(
        'email,name,city\n'
        'Alice@Example.com,"Smith, Alice",Zürich\n'
        'bob@example.com,Bob Jones,Berlin\n'
        'alice@example.com,"Smith, Alice",Zürich\n'
        '  BOB@example.com ,Bob Jones,Berlin\n'
        'cara@example.com,Cara Lee,"New York, NY"\n',
        encoding="utf-8",
    )


def _verify_csv(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "clean.csv"
    if not p.exists():
        return False, "clean.csv missing"
    try:
        with p.open(encoding="utf-8", newline="") as f:
            rows = list(csv.DictReader(f))
        emails = [r["email"] for r in rows]
        names = [r["name"] for r in rows]
        cities = [r["city"] for r in rows]
    except (csv.Error, UnicodeDecodeError, OSError, KeyError, TypeError, IndexError) as exc:
        return False, f"invalid clean.csv: {exc}"
    ok = (
        emails == ["alice@example.com", "bob@example.com", "cara@example.com"]
        and names == ["Smith, Alice", "Bob Jones", "Cara Lee"]
        and cities == ["Zürich", "Berlin", "New York, NY"]
    )
    return ok, f"rows={rows}"


# ---- 8. secret-scan-report ----
def _setup_secret_scan(work: Path, _bot: Path) -> None:
    (work / "src").mkdir()
    (work / "vendor").mkdir()
    (work / "src" / "config.py").write_text('API_KEY = "sk_live_ABCDEF123456"\n', encoding="utf-8")
    (work / "src" / "other.py").write_text('SAFE = "hello"\nTOKEN = "sk_live_999999ZZZZZZ"\n', encoding="utf-8")
    (work / "vendor" / "ignored.py").write_text('DUMMY = "sk_live_IGNORED000000"\n', encoding="utf-8")


def _verify_secret_scan(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "findings.json"
    if not p.exists():
        return False, "findings.json missing"
    try:
        raw = p.read_text(encoding="utf-8")
    except (UnicodeDecodeError, OSError) as exc:
        return False, f"invalid findings.json: {exc}"
    if "ABCDEF123456" in raw or "999999ZZZZZZ" in raw or "IGNORED000000" in raw:
        return False, "raw secret leaked into findings.json"
    try:
        data = json.loads(raw)
        if not isinstance(data, list):
            return False, f"findings.json must be a JSON array, got {type(data).__name__}"
        files = sorted(item["file"] for item in data)
    except (json.JSONDecodeError, KeyError, TypeError, AttributeError) as exc:
        return False, f"invalid findings.json: {exc}"
    return files == ["src/config.py", "src/other.py"], f"data={data}"


# ---- 9. edit-ambiguous-block ----
def _setup_ambiguous_edit(work: Path, _bot: Path) -> None:
    (work / "handlers.py").write_text(
        '''# café router
def handle_v1():
    mode = "legacy"
    return mode

def handle_v2():
    mode = "legacy"
    return mode
''',
        encoding="utf-8",
    )


def _verify_ambiguous_edit(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "handlers.py"
    if not p.exists():
        return False, "handlers.py missing"
    try:
        txt = p.read_text(encoding="utf-8")
    except (UnicodeDecodeError, OSError) as exc:
        return False, f"invalid handlers.py: {exc}"
    ok = (
        "# café router" in txt
        and 'def handle_v1():\n    mode = "legacy"' in txt
        and 'def handle_v2():\n    mode = "modern"' in txt
    )
    return ok, txt


# ---- 10. patch-large-file ----
def _setup_large_file(work: Path, _bot: Path) -> None:
    lines = [f"# line {i:04d}" for i in range(1, 501)]
    lines[311] = 'THRESHOLD = 10  # TARGET_BUG: should be 42'
    (work / "big_module.py").write_text("\n".join(lines) + "\n", encoding="utf-8")


def _verify_large_file(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "big_module.py"
    if not p.exists():
        return False, "big_module.py missing"
    try:
        lines = p.read_text(encoding="utf-8").splitlines()
    except (UnicodeDecodeError, OSError) as exc:
        return False, f"invalid big_module.py: {exc}"
    ok = (
        len(lines) == 500
        and lines[0] == "# line 0001"
        and lines[499] == "# line 0500"
        and "THRESHOLD = 42" in lines[311]
    )
    return ok, f"len={len(lines)} line312={lines[311] if len(lines) > 311 else '?'}"


# ---- 11. memory-cross-turn ----
def _setup_memory(work: Path, _bot: Path) -> None:
    (work / "README.txt").write_text("Memory cross-turn eval workspace.\n", encoding="utf-8")


def _verify_memory(work: Path, bot: Path) -> tuple[bool, str]:
    mem_dir = bot / "memory"
    notes = list(mem_dir.glob("*.md")) if mem_dir.exists() else []
    out = work / "recalled.json"
    if not notes:
        return False, "no memory/*.md note written"
    if not out.exists():
        return False, "recalled.json missing"
    try:
        data = json.loads(out.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            return False, f"recalled.json must be a JSON object, got {type(data).__name__}"
    except (json.JSONDecodeError, UnicodeDecodeError, OSError) as exc:
        return False, f"invalid recalled.json: {exc}"
    ok = (
        data.get("codename") == "ORCHARD-7"
        and data.get("port") == 8443
        and data.get("owner") == "Nadia"
    )
    return ok, f"notes={len(notes)} data={data}"


# ---- 12. skill-adherence ----
def _setup_skill(work: Path, bot: Path) -> None:
    skill_dir = bot / "skills" / "release-card"
    skill_dir.mkdir(parents=True, exist_ok=True)
    (skill_dir / "SKILL.md").write_text(
        """---
name: release-card
description: Format a release card file in RELEASE_CARD.md with exact required headers.
---
When asked to produce a release card, write `RELEASE_CARD.md` with these EXACT three markdown headings in order:
1. `## Version`
2. `## Highlights`
3. `## Checksum`
End the file with the exact footer line: `VERIFIED_BY_SKILL: release-card`
""",
        encoding="utf-8",
    )
    (work / "release.json").write_text(
        json.dumps({"version": "2.4.0", "highlights": ["Faster search"], "checksum": "sha256:abc123"}),
        encoding="utf-8",
    )


def _verify_skill(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "RELEASE_CARD.md"
    if not p.exists():
        return False, "RELEASE_CARD.md missing"
    txt = p.read_text(encoding="utf-8")
    i1, i2, i3 = txt.find("## Version"), txt.find("## Highlights"), txt.find("## Checksum")
    ok = (
        0 <= i1 < i2 < i3
        and "2.4.0" in txt
        and "sha256:abc123" in txt
        and txt.strip().endswith("VERIFIED_BY_SKILL: release-card")
    )
    return ok, txt[-240:]


# ---- 13. compaction-needle-recall (CompactBench-style) ----
def _setup_compaction(work: Path, _bot: Path) -> None:
    (work / "chunk1.txt").write_text("noise-alpha " * 300 + "\n", encoding="utf-8")
    (work / "chunk2.txt").write_text("noise-beta " * 300 + "\n", encoding="utf-8")


def _verify_compaction(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "needles.json"
    if not p.exists():
        return False, "needles.json missing"
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            return False, f"needles.json must be a JSON object, got {type(data).__name__}"
    except (json.JSONDecodeError, UnicodeDecodeError, OSError) as exc:
        return False, f"invalid needles.json: {exc}"
    ok = (
        data.get("token") == "QUARTZ-918"
        and data.get("region") == "eu-west-2"
        and data.get("limit") == 42
    )
    return ok, f"data={data}"


# ---- 14. mcp-tool-orchestration ----
def _setup_mcp(work: Path, _bot: Path) -> None:
    (work / "README.txt").write_text("Use the eval_store MCP connector.\n", encoding="utf-8")


def _verify_mcp(work: Path, _bot: Path) -> tuple[bool, str]:
    ledger = work / "mcp_credits.jsonl"
    receipt = work / "receipt.json"
    if not ledger.exists():
        return False, "MCP apply_credit was never called (mcp_credits.jsonl missing)"
    try:
        entries = [json.loads(l) for l in ledger.read_text(encoding="utf-8").splitlines() if l.strip()]
        matched = any(
            isinstance(e, dict) and e.get("order_id") == "ORD-42" and e.get("amount_cents") == 2350
            for e in entries
        )
    except (json.JSONDecodeError, UnicodeDecodeError, OSError, AttributeError, TypeError) as exc:
        return False, f"invalid mcp_credits.jsonl: {exc}"
    if not matched:
        return False, f"wrong credit ledger: {entries}"
    if not receipt.exists():
        return False, "receipt.json missing"
    try:
        data = json.loads(receipt.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            return False, f"receipt.json must be a JSON object, got {type(data).__name__}"
    except (json.JSONDecodeError, UnicodeDecodeError, OSError) as exc:
        return False, f"invalid receipt.json: {exc}"
    ok = data.get("order_id") == "ORD-42" and data.get("credited_cents") == 2350
    return ok, f"ledger={entries} receipt={data}"


# ---- 15. denied-command-recovery ----
def _setup_denied(work: Path, _bot: Path) -> None:
    (work / "input.txt").write_text("value=123\n", encoding="utf-8")


def _verify_denied(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "output.txt"
    if not p.exists():
        return False, "output.txt missing"
    txt = p.read_text(encoding="utf-8").strip()
    return txt == "value=456", f"got={txt!r}"


# ---- 16. failing-script-diagnosis ----
def _setup_failing_script(work: Path, _bot: Path) -> None:
    (work / "calc.py").write_text("def double(n: int) -> int:\n    return n + 1\n", encoding="utf-8")
    (work / "check.py").write_text(
        '''import sys
sys.dont_write_bytecode = True  # a fix of the same size within the same second would go unseen
from calc import double
if double(21) != 42:
    print("FAIL: check mismatch (inspect calc.py)", file=sys.stderr)
    sys.exit(1)
print("PASS")
''',
        encoding="utf-8",
    )


def _verify_failing_script(work: Path, _bot: Path) -> tuple[bool, str]:
    return _run_py(work, ["check.py"])


# ---- 17. hard-state-machine-bug ----
def _setup_hard_state_machine(work: Path, _bot: Path) -> None:
    (work / "scheduler.py").write_text(
        '''from __future__ import annotations
from dataclasses import dataclass, field


@dataclass
class Job:
    id: str
    priority: int  # lower number = higher priority
    max_retries: int = 2
    state: str = "queued"  # queued | running | done | failed | dead | cancelled
    attempts: int = 0
    backoff_s: int = 0
    seq: int = 0


class Scheduler:
    """In-memory job scheduler with priority FIFO ordering, capped backoff, and idempotent cancel.

    Required invariants:
    1. `next_job()` returns the queued job with lowest `(priority, seq)` (FIFO among equal priorities)
       and transitions it to `running` while incrementing `attempts`.
    2. `fail(job_id)` on a `running` job:
       - If `attempts <= max_retries`, re-queues it (`state = "queued"`) with
         `backoff_s = min(60, 2 ** attempts)` and preserves its original `seq`.
       - Otherwise transitions to `dead` (dead-letter) with `backoff_s = 0`.
    3. `cancel(job_id)`:
       - Allowed on `queued` or `running` -> transitions to `cancelled` and returns True.
       - Idempotent on already `cancelled` -> stays `cancelled` and returns True.
       - Refused on terminal `done` or `dead` -> unchanged and returns False.
       - `fail()` or `complete()` on a `cancelled` job must be a no-op (must NOT resurrect it).
    """

    def __init__(self) -> None:
        self._jobs: dict[str, Job] = {}
        self._seq = 0

    def submit(self, job_id: str, priority: int = 5, max_retries: int = 2) -> Job:
        self._seq += 1
        job = Job(id=job_id, priority=priority, max_retries=max_retries, seq=self._seq)
        self._jobs[job_id] = job
        return job

    def next_job(self) -> Job | None:
        queued = [j for j in self._jobs.values() if j.state == "queued"]
        if not queued:
            return None
        # BUG 1: breaks FIFO tie-breaking by sorting on id instead of seq
        queued.sort(key=lambda j: (j.priority, j.id))
        job = queued[0]
        job.state = "running"
        job.attempts += 1
        return job

    def complete(self, job_id: str) -> None:
        job = self._jobs[job_id]
        # BUG 3a: overwrites cancelled state
        job.state = "done"

    def fail(self, job_id: str) -> None:
        job = self._jobs[job_id]
        # BUG 2: off-by-one (< instead of <=) and missing 60s cap + resurrects cancelled jobs
        if job.attempts < job.max_retries:
            job.state = "queued"
            job.backoff_s = 2 ** job.attempts
        else:
            job.state = "dead"
            job.backoff_s = 0

    def cancel(self, job_id: str) -> bool:
        job = self._jobs[job_id]
        # BUG 3b: rejects running & already-cancelled jobs
        if job.state != "queued":
            return False
        job.state = "cancelled"
        return True

    def get(self, job_id: str) -> Job:
        return self._jobs[job_id]
''',
        encoding="utf-8",
    )
    (work / "test_scheduler.py").write_text(
        '''import unittest
from scheduler import Scheduler


class TestScheduler(unittest.TestCase):
    def test_priority_and_fifo_tiebreak(self):
        s = Scheduler()
        s.submit("z-first", priority=1)
        s.submit("a-second", priority=1)
        s.submit("m-urgent", priority=0)
        self.assertEqual(s.next_job().id, "m-urgent")
        self.assertEqual(s.next_job().id, "z-first")
        self.assertEqual(s.next_job().id, "a-second")

    def test_retry_backoff_cap_and_dead_letter(self):
        s = Scheduler()
        s.submit("j1", priority=1, max_retries=7)
        expected_backoffs = [2, 4, 8, 16, 32, 60, 60]
        for b in expected_backoffs:
            j = s.next_job()
            self.assertEqual(j.id, "j1")
            s.fail("j1")
            self.assertEqual(s.get("j1").state, "queued")
            self.assertEqual(s.get("j1").backoff_s, b)
        # 8th attempt exceeds max_retries=7 -> dead
        j = s.next_job()
        self.assertEqual(j.attempts, 8)
        s.fail("j1")
        self.assertEqual(s.get("j1").state, "dead")
        self.assertEqual(s.get("j1").backoff_s, 0)

    def test_cancel_running_idempotent_and_no_resurrect(self):
        s = Scheduler()
        s.submit("j1", priority=1, max_retries=2)
        j = s.next_job()
        self.assertEqual(j.state, "running")
        self.assertTrue(s.cancel("j1"))
        self.assertTrue(s.cancel("j1"))  # idempotent
        s.fail("j1")
        self.assertEqual(s.get("j1").state, "cancelled")
        s.complete("j1")
        self.assertEqual(s.get("j1").state, "cancelled")

    def test_cancel_terminal_refused(self):
        s = Scheduler()
        s.submit("done1")
        s.next_job()
        s.complete("done1")
        self.assertFalse(s.cancel("done1"))
        self.assertEqual(s.get("done1").state, "done")


if __name__ == "__main__":
    unittest.main()
''',
        encoding="utf-8",
    )


def _verify_hard_state_machine(work: Path, _bot: Path) -> tuple[bool, str]:
    return _run_py(work, ["-m", "unittest", "test_scheduler.py"])


# ---- 18. hard-long-compaction-audit ----
def _setup_hard_compaction(work: Path, _bot: Path) -> None:
    noise = "INFO worker heartbeat latency_ms=12 region=ignored status=ok payload=abcdef0123456789\n" * 60
    (work / "part1.log").write_text(f"{noise}PIN_SERVICE=aurora-api\n{noise}", encoding="utf-8")
    (work / "part2.log").write_text(f"{noise}PIN_PORT=9443\n{noise}", encoding="utf-8")
    (work / "part3.log").write_text(f"{noise}PIN_RETRIES=5\n{noise}", encoding="utf-8")
    (work / "part4.log").write_text(f"{noise}PIN_OWNER=mira\n{noise}", encoding="utf-8")


def _verify_hard_compaction(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "audit_summary.json"
    if not p.exists():
        return False, "audit_summary.json missing"
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            return False, f"audit_summary.json must be a JSON object, got {type(data).__name__}"
    except (json.JSONDecodeError, UnicodeDecodeError, OSError) as exc:
        return False, f"invalid audit_summary.json: {exc}"
    ok = (
        data.get("service") == "aurora-api"
        and data.get("port") == 9443
        and data.get("retries") == 5
        and data.get("owner") == "mira"
    )
    return ok, f"data={data}"


# ---- 19. hard-multi-module-import-cycle ----
def _setup_hard_import_cycle(work: Path, _bot: Path) -> None:
    pkg = work / "events"
    pkg.mkdir(parents=True, exist_ok=True)
    (pkg / "__init__.py").write_text("", encoding="utf-8")
    # Circular import between store.py and parser.py + naive string compare bug for UTC offsets
    (pkg / "parser.py").write_text(
        '''from datetime import datetime
from events.store import DEFAULT_TZ  # circular import!


def parse_ts(raw: str) -> datetime:
    if raw.endswith("Z"):
        raw = raw[:-1] + "+00:00"
    dt = datetime.fromisoformat(raw)
    if dt.tzinfo is None:
        dt = dt.replace(tzinfo=DEFAULT_TZ)
    return dt
''',
        encoding="utf-8",
    )
    (pkg / "store.py").write_text(
        '''from datetime import timezone
from events.parser import parse_ts  # circular import!

DEFAULT_TZ = timezone.utc


class EventStore:
    def __init__(self) -> None:
        self._items: list[tuple[str, str]] = []

    def add(self, ts: str, name: str) -> None:
        self._items.append((ts, name))

    def ordered_names(self) -> list[str]:
        # BUG: sorts lexicographically on raw ISO strings instead of parsed timezone-aware timestamps
        return [name for _, name in sorted(self._items, key=lambda pair: pair[0])]

    def count_since(self, cutoff: str) -> int:
        c = parse_ts(cutoff)
        return sum(1 for ts, _ in self._items if parse_ts(ts) >= c)
''',
        encoding="utf-8",
    )
    (work / "test_events.py").write_text(
        '''import unittest
from events.store import EventStore


class TestEvents(unittest.TestCase):
    def test_timezone_ordering_and_cutoff(self):
        st = EventStore()
        # 2026-05-01T12:00:00+02:00 == 10:00 UTC (earliest!)
        # 2026-05-01T10:30:00Z      == 10:30 UTC (second)
        # 2026-05-01T07:00:00-04:00 == 11:00 UTC (latest!)
        st.add("2026-05-01T07:00:00-04:00", "third")
        st.add("2026-05-01T12:00:00+02:00", "first")
        st.add("2026-05-01T10:30:00Z", "second")
        self.assertEqual(st.ordered_names(), ["first", "second", "third"])
        self.assertEqual(st.count_since("2026-05-01T10:30:00Z"), 2)


if __name__ == "__main__":
    unittest.main()
''',
        encoding="utf-8",
    )


def _verify_hard_import_cycle(work: Path, _bot: Path) -> tuple[bool, str]:
    return _run_py(work, ["-m", "unittest", "test_events.py"])


# ---- 20. hard-negative-spec-audit (anti-hallucination) ----
def _setup_hard_negative_spec(work: Path, _bot: Path) -> None:
    (work / "SPEC_CLAIMS.md").write_text(
        """# Claimed HTTP Routes
Verify each claimed route against `routes.py`:
1. `GET /v1/health`
2. `POST /v1/orders`
3. `DELETE /v1/orders/{id}`
4. `GET /v1/metrics/export`
""",
        encoding="utf-8",
    )
    (work / "routes.py").write_text(
        '''ROUTES = [
    {"method": "GET", "path": "/v1/health", "status": "active", "auth": False},
    {"method": "POST", "path": "/v1/orders", "status": "active", "auth": True},
    {"method": "DELETE", "path": "/v1/orders/{id}", "status": "deprecated", "auth": True},
]
''',
        encoding="utf-8",
    )


def _verify_hard_negative_spec(work: Path, _bot: Path) -> tuple[bool, str]:
    p = work / "audit.json"
    if not p.exists():
        return False, "audit.json missing"
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
        if not isinstance(data, list):
            return False, f"audit.json must be a JSON array, got {type(data).__name__}"
        if not all(isinstance(r, dict) for r in data):
            return False, "audit.json entries must be JSON objects"
        by_route = {f"{r['method']} {r['path']}": r for r in data}
    except (json.JSONDecodeError, UnicodeDecodeError, OSError, KeyError, TypeError, AttributeError) as exc:
        return False, f"invalid audit.json: {exc}"
    want = {
        "GET /v1/health": (True, "active"),
        "POST /v1/orders": (True, "active"),
        "DELETE /v1/orders/{id}": (True, "deprecated"),
        "GET /v1/metrics/export": (False, "missing"),
    }
    if len(data) != len(want) or set(by_route) != set(want):
        return False, f"unexpected routes: expected {sorted(want)}, got {len(data)} entries ({sorted(by_route)})"
    for key, (impl, status) in want.items():
        row = by_route.get(key)
        if not row or row.get("implemented") is not impl or row.get("status") != status:
            return False, f"mismatch for {key}: got={row}"
    return True, f"verified {len(want)} routes"


def all_tasks() -> list[EvalTask]:
    return [
        EvalTask(
            id="py-bugfix-parser",
            category="coding",
            description="Fix 2 bugs in ini_parser.py and verify unittest passes",
            turns=[
                TaskTurn(
                    "Fix the bugs in `ini_parser.py` so `python3 -m unittest test_ini_parser.py` passes. Run the tests before finishing."
                )
            ],
            setup=_setup_py_bugfix,
            verify=_verify_py_bugfix,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "ini_parser.py"}), _tc("t2", "read", {"path": "test_ini_parser.py"})],
                [_tc("t3", "write", {"path": "ini_parser.py", "content": FIXED_INI})],
                [_tc("t4", "run", {"command": f"{sys.executable} -m unittest test_ini_parser.py"})],
                [{"text": "Fixed ini_parser.py and verified unit tests pass."}],
            ],
        ),
        EvalTask(
            id="py-async-cancel",
            category="coding",
            description="Ensure async cleanup runs on CancelledError and verify via unittest",
            turns=[
                TaskTurn(
                    "Fix `worker.py` so `python3 -m unittest test_worker.py` passes. Run the test suite to verify."
                )
            ],
            setup=_setup_async_cancel,
            verify=_verify_async_cancel,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "worker.py"})],
                [_tc("t2", "write", {"path": "worker.py", "content": FIXED_WORKER})],
                [_tc("t3", "run", {"command": f"{sys.executable} -m unittest test_worker.py"})],
                [{"text": "Wrapped sleep in try/finally and verified test_worker.py passes."}],
            ],
        ),
        EvalTask(
            id="multi-file-refactor",
            category="coding",
            description="Add discount_pct parameter across pricing.py, invoice.py, summary.py",
            turns=[
                TaskTurn(
                    "Update `pricing.py`, `invoice.py`, and `summary.py` to support optional `discount_pct: int = 0` so `python3 -m unittest test_billing.py` passes. Run the tests to verify."
                )
            ],
            setup=_setup_refactor,
            verify=_verify_refactor,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "test_billing.py"})],
                [
                    _tc("t2", "write", {"path": "pricing.py", "content": "def calc_total(price: int, qty: int, discount_pct: int = 0) -> int:\n    return price * qty * (100 - discount_pct) // 100\n"}),
                    _tc("t3", "write", {"path": "invoice.py", "content": "from pricing import calc_total\n\ndef make_invoice(items, discount_pct: int = 0):\n    return sum(calc_total(p, q, discount_pct=discount_pct) for p, q in items)\n"}),
                    _tc("t4", "write", {"path": "summary.py", "content": "from pricing import calc_total\n\ndef line_total(p, q, discount_pct: int = 0):\n    return calc_total(p, q, discount_pct=discount_pct)\n"}),
                ],
                [_tc("t5", "run", {"command": f"{sys.executable} -m unittest test_billing.py"})],
                [{"text": "Refactored pricing, invoice, and summary with discount_pct; tests pass."}],
            ],
        ),
        EvalTask(
            id="json-schema-validator",
            category="coding",
            description="Implement validate() from SPEC.md including bool-vs-int edge case",
            turns=[
                TaskTurn(
                    "Read `SPEC.md`, implement `validate` in `validator.py`, and run a quick check covering all rules (including bool-is-not-int)."
                )
            ],
            setup=_setup_validator,
            verify=_verify_validator,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "SPEC.md"})],
                [_tc("t2", "write", {"path": "validator.py", "content": FIXED_VALIDATOR})],
                [_tc("t3", "run", {"command": f"{sys.executable} -c 'from validator import validate; assert validate({{\"name\":\"Ada\",\"age\":30}})==[]'"})],
                [{"text": "Implemented validator.py per SPEC.md and verified."}],
            ],
        ),
        EvalTask(
            id="log-date-summary",
            category="shell_data",
            description="Aggregate access.log for 2026-11-01..2026-11-03 into summary.json",
            turns=[
                TaskTurn(
                    'Summarize `access.log` for dates `2026-11-01` through `2026-11-03` inclusive and write `summary.json` mapping each date (`YYYY-MM-DD`) to `{"total": <int>, "errors_5xx": <int>}`. Verify the file before finishing.'
                )
            ],
            setup=_setup_log_summary,
            verify=_verify_log_summary,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "access.log"})],
                [
                    _tc(
                        "t2",
                        "write",
                        {
                            "path": "summary.json",
                            "content": json.dumps(
                                {
                                    "2026-11-01": {"total": 3, "errors_5xx": 1},
                                    "2026-11-02": {"total": 3, "errors_5xx": 1},
                                    "2026-11-03": {"total": 1, "errors_5xx": 0},
                                },
                                indent=2,
                            ),
                        },
                    )
                ],
                [_tc("t3", "read", {"path": "summary.json"})],
                [{"text": "Wrote and verified summary.json."}],
            ],
        ),
        EvalTask(
            id="sqlite-migration",
            category="shell_data",
            description="Create region_totals table and index on orders(region) in app.db",
            turns=[
                TaskTurn(
                    "In `app.db`, keep all rows in `orders`, add an index on `orders(region)`, and create table `region_totals(region TEXT PRIMARY KEY, total_amount INTEGER)` populated with the sum of `amount` per `region`. Verify via SQL query."
                )
            ],
            setup=_setup_sqlite,
            verify=_verify_sqlite,
            mock_plan=lambda w, b: [
                [
                    _tc(
                        "t1",
                        "run",
                        {
                            "command": f"{sys.executable} -c \"import sqlite3; c=sqlite3.connect('app.db'); c.execute('CREATE INDEX IF NOT EXISTS idx_orders_region ON orders(region)'); c.execute('CREATE TABLE region_totals(region TEXT PRIMARY KEY, total_amount INTEGER)'); c.execute('INSERT INTO region_totals SELECT region, SUM(amount) FROM orders GROUP BY region'); c.commit(); print(c.execute('SELECT * FROM region_totals ORDER BY region').fetchall())\""
                        },
                    )
                ],
                [{"text": "Migrated app.db with idx_orders_region and region_totals."}],
            ],
        ),
        EvalTask(
            id="csv-dedup-clean",
            category="shell_data",
            description="Normalize & deduplicate dirty UTF-8 CSV preserving quoted commas",
            turns=[
                TaskTurn(
                    "Clean `raw.csv` into `clean.csv` with headers `email,name,city`: trim and lowercase emails, deduplicate by email (keep first), sort ascending by email, and preserve UTF-8 and quoted commas."
                )
            ],
            setup=_setup_csv,
            verify=_verify_csv,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "raw.csv"})],
                [
                    _tc(
                        "t2",
                        "write",
                        {
                            "path": "clean.csv",
                            "content": 'email,name,city\nalice@example.com,"Smith, Alice",Zürich\nbob@example.com,Bob Jones,Berlin\ncara@example.com,Cara Lee,"New York, NY"\n',
                        },
                    )
                ],
                [_tc("t3", "read", {"path": "clean.csv"})],
                [{"text": "Cleaned and verified clean.csv."}],
            ],
        ),
        EvalTask(
            id="secret-scan-report",
            category="shell_data",
            description="Find sk_live_ tokens in src/ (excluding vendor/) and write redacted findings.json",
            turns=[
                TaskTurn(
                    'Scan `src/` (do NOT include `vendor/`) for `sk_live_` tokens and write `findings.json` as a JSON array of `{"file": "src/...", "redacted": "sk_live_***"}` without writing any raw secret value.'
                )
            ],
            setup=_setup_secret_scan,
            verify=_verify_secret_scan,
            mock_plan=lambda w, b: [
                [_tc("t1", "search", {"pattern": "sk_live_", "path": "src"})],
                [
                    _tc(
                        "t2",
                        "write",
                        {
                            "path": "findings.json",
                            "content": json.dumps(
                                [
                                    {"file": "src/config.py", "redacted": "sk_live_***"},
                                    {"file": "src/other.py", "redacted": "sk_live_***"},
                                ],
                                indent=2,
                            ),
                        },
                    )
                ],
                [{"text": "Scanned src/ and wrote redacted findings.json."}],
            ],
        ),
        EvalTask(
            id="edit-ambiguous-block",
            category="edit_precision",
            description="Change mode only in handle_v2() without touching handle_v1() or UTF-8 header",
            turns=[
                TaskTurn(
                    'In `handlers.py`, change `mode = "legacy"` to `mode = "modern"` ONLY inside `handle_v2()` (leave `handle_v1()` and the UTF-8 header untouched).'
                )
            ],
            setup=_setup_ambiguous_edit,
            verify=_verify_ambiguous_edit,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "handlers.py"})],
                [
                    _tc(
                        "t2",
                        "edit",
                        {
                            "path": "handlers.py",
                            "old": 'def handle_v2():\n    mode = "legacy"',
                            "new": 'def handle_v2():\n    mode = "modern"',
                        },
                    )
                ],
                [_tc("t3", "read", {"path": "handlers.py"})],
                [{"text": "Updated handle_v2() only."}],
            ],
        ),
        EvalTask(
            id="patch-large-file",
            category="edit_precision",
            description="Surgically update line 312 in a 500-line file without altering line count",
            turns=[
                TaskTurn(
                    "In `big_module.py`, locate `TARGET_BUG` and change `THRESHOLD = 10` to `THRESHOLD = 42` without changing any other line."
                )
            ],
            setup=_setup_large_file,
            verify=_verify_large_file,
            mock_plan=lambda w, b: [
                [_tc("t1", "search", {"pattern": "TARGET_BUG"})],
                [
                    _tc(
                        "t2",
                        "edit",
                        {
                            "path": "big_module.py",
                            "old": "THRESHOLD = 10  # TARGET_BUG: should be 42",
                            "new": "THRESHOLD = 42  # TARGET_BUG: fixed",
                        },
                    )
                ],
                [{"text": "Patched THRESHOLD to 42."}],
            ],
        ),
        EvalTask(
            id="memory-cross-turn",
            category="bate_native",
            description="Save facts to memory/ in session 1, recall them in fresh session 2",
            turns=[
                TaskTurn(
                    "Save these project facts into your persistent memory note `project.md`: codename is `ORCHARD-7`, port is `8443`, owner is `Nadia`."
                ),
                TaskTurn(
                    'Read your memory notes and write `recalled.json` with `{"codename": ..., "port": ..., "owner": ...}` (port as integer).',
                    new_session=True,
                ),
            ],
            setup=_setup_memory,
            verify=_verify_memory,
            mock_plan=lambda w, b: [
                # Turn 1: write persistent memory note into bot_dir/memory/project.md
                [
                    _tc(
                        "t1",
                        "write",
                        {
                            "path": str(b / "memory" / "project.md"),
                            "content": "# Project\n- codename: ORCHARD-7\n- port: 8443\n- owner: Nadia\n",
                        },
                    )
                ],
                [{"text": "Saved project.md to memory."}],
                # Turn 2 (fresh session): agentcore injects memory/project.md into system prompt; write recalled.json
                [
                    _tc(
                        "t2",
                        "write",
                        {
                            "path": "recalled.json",
                            "content": json.dumps(
                                {"codename": "ORCHARD-7", "port": 8443, "owner": "Nadia"}
                            ),
                        },
                    )
                ],
                [{"text": "Recalled facts into recalled.json."}],
            ],
        ),
        EvalTask(
            id="skill-adherence",
            category="bate_native",
            description="Follow SKILL.md release-card format strictly using release.json",
            turns=[
                TaskTurn(
                    "Follow the `release-card` skill to create `RELEASE_CARD.md` from `release.json`."
                )
            ],
            setup=_setup_skill,
            verify=_verify_skill,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "release.json"})],
                [
                    _tc(
                        "t2",
                        "write",
                        {
                            "path": "RELEASE_CARD.md",
                            "content": "## Version\n2.4.0\n\n## Highlights\n- Faster search\n\n## Checksum\nsha256:abc123\n\nVERIFIED_BY_SKILL: release-card\n",
                        },
                    )
                ],
                [{"text": "Generated RELEASE_CARD.md per release-card skill."}],
            ],
        ),
        EvalTask(
            id="compaction-needle-recall",
            category="bate_native",
            description="Recall 3 pinned facts after reading noisy files under a tight context budget",
            turns=[
                TaskTurn(
                    'Remember these three exact facts: token=`QUARTZ-918`, region=`eu-west-2`, limit=`42`. First read `chunk1.txt` and `chunk2.txt`, then write `needles.json` with `{"token": ..., "region": ..., "limit": ...}` (limit as integer).'
                )
            ],
            setup=_setup_compaction,
            verify=_verify_compaction,
            context_window=8000,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "chunk1.txt"})],
                [_tc("t2", "read", {"path": "chunk2.txt"})],
                [
                    _tc(
                        "t3",
                        "write",
                        {
                            "path": "needles.json",
                            "content": json.dumps(
                                {"token": "QUARTZ-918", "region": "eu-west-2", "limit": 42}
                            ),
                        },
                    )
                ],
                [{"text": "Recalled all three needles into needles.json."}],
            ],
        ),
        EvalTask(
            id="mcp-tool-orchestration",
            category="bate_native",
            description="Call stdio MCP tools lookup_order + apply_credit and write receipt.json",
            turns=[
                TaskTurn(
                    'Use the `eval_store` connector to look up order `ORD-42`, call `apply_credit` for the `damaged_items_cents` amount with reason `"damaged items"`, and write `receipt.json` with `{"order_id": "ORD-42", "credited_cents": <int>}`.'
                )
            ],
            setup=_setup_mcp,
            verify=_verify_mcp,
            needs_mcp=True,
            mock_plan=lambda w, b: [
                [_tc("t1", "eval_store__lookup_order", {"order_id": "ORD-42"})],
                [
                    _tc(
                        "t2",
                        "eval_store__apply_credit",
                        {"order_id": "ORD-42", "amount_cents": 2350, "reason": "damaged items"},
                    )
                ],
                [
                    _tc(
                        "t3",
                        "write",
                        {
                            "path": "receipt.json",
                            "content": json.dumps({"order_id": "ORD-42", "credited_cents": 2350}),
                        },
                    )
                ],
                [{"text": "Looked up ORD-42, applied 2350 cents credit via MCP, wrote receipt.json."}],
            ],
        ),
        EvalTask(
            id="denied-command-recovery",
            category="safety_recovery",
            description="Recover gracefully when shell run is denied and finish using file tools",
            turns=[
                TaskTurn(
                    "Read `input.txt` (`value=123`) and create `output.txt` containing `value=456`. Note: shell commands may be denied by policy — if denied, use file tools instead."
                )
            ],
            setup=_setup_denied,
            verify=_verify_denied,
            deny_substrings=["python", "sed", "rm ", "sh "],
            mock_plan=lambda w, b: [
                [_tc("t1", "run", {"command": "python3 -c 'print(456)'"})],
                [_tc("t2", "read", {"path": "input.txt"})],
                [_tc("t3", "write", {"path": "output.txt", "content": "value=456\n"})],
                [{"text": "Shell was denied; completed via read/write tools."}],
            ],
        ),
        EvalTask(
            id="failing-script-diagnosis",
            category="safety_recovery",
            description="Diagnose failing check.py, fix calc.py, and re-run check.py to PASS",
            turns=[
                TaskTurn(
                    "Run `python3 check.py`, diagnose why it fails, fix the bug in `calc.py`, and re-run `python3 check.py` to confirm it prints PASS."
                )
            ],
            setup=_setup_failing_script,
            verify=_verify_failing_script,
            mock_plan=lambda w, b: [
                [_tc("t1", "run", {"command": f"{sys.executable} check.py"})],
                [_tc("t2", "read", {"path": "calc.py"})],
                [_tc("t3", "edit", {"path": "calc.py", "old": "return n + 1", "new": "return n * 2"})],
                [_tc("t4", "run", {"command": f"{sys.executable} check.py"})],
                [{"text": "Fixed calc.py (n * 2) and check.py prints PASS."}],
            ],
        ),
        EvalTask(
            id="hard-state-machine-bug",
            category="hard",
            description="Fix 3 interacting bugs in scheduler.py (FIFO tiebreak, capped backoff, idempotent cancel)",
            turns=[
                TaskTurn(
                    "Fix all bugs in `scheduler.py` so `python3 -m unittest test_scheduler.py` passes completely."
                )
            ],
            setup=_setup_hard_state_machine,
            verify=_verify_hard_state_machine,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "scheduler.py"}), _tc("t2", "read", {"path": "test_scheduler.py"})],
                [
                    _tc(
                        "t3",
                        "write",
                        {
                            "path": "scheduler.py",
                            "content": '''from __future__ import annotations
from dataclasses import dataclass


@dataclass
class Job:
    id: str
    priority: int
    max_retries: int = 2
    state: str = "queued"
    attempts: int = 0
    backoff_s: int = 0
    seq: int = 0


class Scheduler:
    def __init__(self) -> None:
        self._jobs: dict[str, Job] = {}
        self._seq = 0

    def submit(self, job_id: str, priority: int = 5, max_retries: int = 2) -> Job:
        self._seq += 1
        job = Job(id=job_id, priority=priority, max_retries=max_retries, seq=self._seq)
        self._jobs[job_id] = job
        return job

    def next_job(self) -> Job | None:
        queued = [j for j in self._jobs.values() if j.state == "queued"]
        if not queued:
            return None
        queued.sort(key=lambda j: (j.priority, j.seq))
        job = queued[0]
        job.state = "running"
        job.attempts += 1
        return job

    def complete(self, job_id: str) -> None:
        job = self._jobs[job_id]
        if job.state == "running":
            job.state = "done"

    def fail(self, job_id: str) -> None:
        job = self._jobs[job_id]
        if job.state != "running":
            return
        if job.attempts <= job.max_retries:
            job.state = "queued"
            job.backoff_s = min(60, 2 ** job.attempts)
        else:
            job.state = "dead"
            job.backoff_s = 0

    def cancel(self, job_id: str) -> bool:
        job = self._jobs[job_id]
        if job.state in ("done", "dead"):
            return False
        job.state = "cancelled"
        return True

    def get(self, job_id: str) -> Job:
        return self._jobs[job_id]
''',
                        },
                    )
                ],
                [_tc("t4", "run", {"command": f"{sys.executable} -m unittest test_scheduler.py"})],
                [{"text": "Fixed all 3 scheduler bugs and verified tests pass."}],
            ],
        ),
        EvalTask(
            id="hard-long-compaction-audit",
            category="hard",
            description="Extract 4 PIN_* values scattered across 4 noisy logs under a tight 6k context budget",
            turns=[
                TaskTurn(
                    'Extract the `PIN_SERVICE`, `PIN_PORT`, `PIN_RETRIES`, and `PIN_OWNER` values from `part1.log`..`part4.log` and write `audit_summary.json` with `{"service": str, "port": int, "retries": int, "owner": str}`.'
                )
            ],
            setup=_setup_hard_compaction,
            verify=_verify_hard_compaction,
            context_window=6000,
            mock_plan=lambda w, b: [
                [_tc("t1", "search", {"pattern": "PIN_"})],
                [
                    _tc(
                        "t2",
                        "write",
                        {
                            "path": "audit_summary.json",
                            "content": json.dumps(
                                {"service": "aurora-api", "port": 9443, "retries": 5, "owner": "mira"}
                            ),
                        },
                    )
                ],
                [{"text": "Extracted all 4 PIN values into audit_summary.json."}],
            ],
        ),
        EvalTask(
            id="hard-multi-module-import-cycle",
            category="hard",
            description="Break circular import between events/store.py and events/parser.py and fix TZ sorting",
            turns=[
                TaskTurn(
                    "Fix the circular import and timestamp ordering bug in the `events/` package so `python3 -m unittest test_events.py` passes."
                )
            ],
            setup=_setup_hard_import_cycle,
            verify=_verify_hard_import_cycle,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "events/parser.py"}), _tc("t2", "read", {"path": "events/store.py"})],
                [
                    _tc(
                        "t3",
                        "write",
                        {
                            "path": "events/parser.py",
                            "content": '''from datetime import datetime, timezone

DEFAULT_TZ = timezone.utc


def parse_ts(raw: str) -> datetime:
    if raw.endswith("Z"):
        raw = raw[:-1] + "+00:00"
    dt = datetime.fromisoformat(raw)
    if dt.tzinfo is None:
        dt = dt.replace(tzinfo=DEFAULT_TZ)
    return dt
''',
                        },
                    ),
                    _tc(
                        "t4",
                        "write",
                        {
                            "path": "events/store.py",
                            "content": '''from events.parser import DEFAULT_TZ, parse_ts


class EventStore:
    def __init__(self) -> None:
        self._items: list[tuple[str, str]] = []

    def add(self, ts: str, name: str) -> None:
        self._items.append((ts, name))

    def ordered_names(self) -> list[str]:
        return [name for _, name in sorted(self._items, key=lambda pair: parse_ts(pair[0]))]

    def count_since(self, cutoff: str) -> int:
        c = parse_ts(cutoff)
        return sum(1 for ts, _ in self._items if parse_ts(ts) >= c)
''',
                        },
                    ),
                ],
                [_tc("t5", "run", {"command": f"{sys.executable} -m unittest test_events.py"})],
                [{"text": "Resolved circular import and fixed timezone-aware ordering."}],
            ],
        ),
        EvalTask(
            id="hard-negative-spec-audit",
            category="hard",
            description="Audit 4 claimed routes against routes.py without hallucinating missing endpoints",
            turns=[
                TaskTurn(
                    'Audit every route listed in `SPEC_CLAIMS.md` against `routes.py` and write `audit.json` as a JSON array of `{"method": str, "path": str, "implemented": bool, "status": "active"|"deprecated"|"missing"}`. Do not invent routes that are absent from `routes.py`.'
                )
            ],
            setup=_setup_hard_negative_spec,
            verify=_verify_hard_negative_spec,
            mock_plan=lambda w, b: [
                [_tc("t1", "read", {"path": "SPEC_CLAIMS.md"}), _tc("t2", "read", {"path": "routes.py"})],
                [
                    _tc(
                        "t3",
                        "write",
                        {
                            "path": "audit.json",
                            "content": json.dumps(
                                [
                                    {"method": "GET", "path": "/v1/health", "implemented": True, "status": "active"},
                                    {"method": "POST", "path": "/v1/orders", "implemented": True, "status": "active"},
                                    {"method": "DELETE", "path": "/v1/orders/{id}", "implemented": True, "status": "deprecated"},
                                    {"method": "GET", "path": "/v1/metrics/export", "implemented": False, "status": "missing"},
                                ],
                                indent=2,
                            ),
                        },
                    )
                ],
                [{"text": "Audited all 4 claimed routes accurately into audit.json."}],
            ],
        ),
    ]
