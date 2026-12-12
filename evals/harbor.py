#!/usr/bin/env python3
"""Stdlib-only Harbor / Terminal-Bench 2.0 benchmark adapter for Bate evals.

Provides:
  - Harbor task directory loader (`load_harbor_task`, `load_harbor_tasks`)
  - Adapter to Bate's `EvalTask` (`harbor_to_eval_task`)
  - Isolated oracle verification (`verify_oracle`)
  - Harbor-compatible run exporter (`export_harbor`)
  - CLI (`list`, `verify-oracle` / `--verify-oracle`, `export-harbor`)
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any

try:
    from evals.analyze import classify_failure, parse_trace
    from evals.tasks import EvalTask, TaskTurn
except ImportError:  # pragma: no cover - direct script execution (`python3 evals/harbor.py`)
    _EVALS_DIR = str(Path(__file__).resolve().parent)
    if _EVALS_DIR not in sys.path:
        sys.path.insert(0, _EVALS_DIR)
    from analyze import classify_failure, parse_trace  # type: ignore[no-redef]
    from tasks import EvalTask, TaskTurn  # type: ignore[no-redef]

HARBOR_JOB_SCHEMA_VERSION = "harbor-job/v1"
DEFAULT_TIMEOUT_SEC = 180
MAX_TIMEOUT_SEC = 86400
_TASK_ID_RE = re.compile(r"^[A-Za-z0-9._-]{1,128}$")
_UNSAFE_SEG_RE = re.compile(r"[^A-Za-z0-9._-]+")
_MULTI_DOT_RE = re.compile(r"\.{2,}")


@dataclass
class HarborTask:
    id: str
    task_dir: Path
    instruction: str
    test_script: Path
    category: str = "harbor"
    difficulty: str = "unknown"
    timeout_sec: int = DEFAULT_TIMEOUT_SEC
    oracle_script: Path | None = None
    environment_dir: Path | None = None
    metadata: dict[str, Any] = field(default_factory=dict)


@dataclass
class OracleResult:
    task_id: str
    passed: bool
    pre_oracle_failed: bool
    oracle_exit: int | None
    post_oracle_exit: int | None
    reason: str
    wall_ms: int


def _validate_task_id(task_id: Any) -> str:
    if not isinstance(task_id, str):
        raise ValueError(f"Task ID must be a string, got {type(task_id).__name__}")
    if task_id in (".", "..") or not _TASK_ID_RE.fullmatch(task_id):
        raise ValueError(
            f"Invalid task ID {task_id!r}: must match [A-Za-z0-9._-]{{1..128}} and not be '.' or '..'"
        )
    return task_id


def _validate_timeout(value: Any, *, field_name: str = "timeout_sec") -> int:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"{field_name} must be a positive number, got {value!r}")
    if isinstance(value, float) and (math.isnan(value) or math.isinf(value)):
        raise ValueError(f"{field_name} must be finite, got {value!r}")
    if value <= 0 or value > MAX_TIMEOUT_SEC:
        raise ValueError(f"{field_name} must be in (0, {MAX_TIMEOUT_SEC}], got {value!r}")
    return max(1, int(math.ceil(value)))


def _validate_nonempty_str(value: Any, *, field_name: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field_name} must be a non-empty string, got {value!r}")
    return value.strip()


def _check_no_symlinks_under(base_dir: Path, target: Path, *, label: str) -> None:
    """Reject symlinks on any path component strictly inside `base_dir`."""
    try:
        rel = target.relative_to(base_dir)
    except ValueError as exc:
        raise ValueError(f"{label} escapes task directory: {target}") from exc
    cur = base_dir
    for part in rel.parts:
        cur = cur / part
        if cur.is_symlink():
            raise ValueError(f"{label} uses a disallowed symlink: {cur}")


def _resolve_task_path(
    task_dir: Path,
    task_root: Path,
    rel_path: str | Path,
    *,
    label: str,
    require_file: bool = False,
    require_dir: bool = False,
) -> Path:
    """Resolve `rel_path` strictly inside `task_root`, rejecting traversal and symlinks."""
    rel = Path(rel_path)
    if rel.is_absolute():
        raise ValueError(f"{label} must be relative to task directory, got absolute path {rel}")
    if ".." in rel.parts:
        raise ValueError(f"{label} contains path traversal segment '..': {rel}")

    candidate = task_dir / rel
    _check_no_symlinks_under(task_dir, candidate, label=label)

    resolved = candidate.resolve(strict=False)
    if not resolved.is_relative_to(task_root):
        raise ValueError(f"{label} escapes task directory: {candidate}")
    if not resolved.exists():
        raise ValueError(f"{label} not found: {candidate}")
    if require_file and not resolved.is_file():
        raise ValueError(f"{label} must be a regular file: {candidate}")
    if require_dir and not resolved.is_dir():
        raise ValueError(f"{label} must be a directory: {candidate}")
    return resolved


def _validate_environment_tree(env_dir: Path) -> None:
    """Ensure every entry under `env_dir` stays strictly inside `env_dir.resolve()`."""
    env_root = env_dir.resolve(strict=True)
    for dirpath, dirnames, filenames in os.walk(env_root, followlinks=False):
        cur_dir = Path(dirpath)
        for dname in dirnames:
            dpath = cur_dir / dname
            if dpath.is_symlink():
                raise ValueError(f"Symlink directory disallowed in environment/: {dpath}")
            if not dpath.resolve(strict=False).is_relative_to(env_root):
                raise ValueError(f"Directory escapes environment/: {dpath}")
        for fname in filenames:
            fpath = cur_dir / fname
            if fpath.is_symlink():
                target = fpath.resolve(strict=False)
                if not target.is_relative_to(env_root) or not target.exists():
                    raise ValueError(f"Symlink escapes environment/: {fpath}")
            elif not fpath.resolve(strict=False).is_relative_to(env_root):
                raise ValueError(f"File escapes environment/: {fpath}")


def _copy_environment(env_dir: Path, work_dir: Path) -> None:
    """Copy `env_dir` into `work_dir`, rejecting any symlink or entry escaping `env_dir`."""
    _validate_environment_tree(env_dir)
    env_root = env_dir.resolve(strict=True)
    work_dir.mkdir(parents=True, exist_ok=True)
    work_root = work_dir.resolve(strict=True)

    for dirpath, dirnames, filenames in os.walk(env_root, followlinks=False):
        cur_dir = Path(dirpath)
        rel_dir = cur_dir.relative_to(env_root)
        dst_dir = work_root / rel_dir
        if not dst_dir.resolve(strict=False).is_relative_to(work_root):
            raise ValueError(f"Destination directory escapes workspace: {dst_dir}")
        dst_dir.mkdir(parents=True, exist_ok=True)

        for dname in dirnames:
            sub = dst_dir / dname
            if not sub.resolve(strict=False).is_relative_to(work_root):
                raise ValueError(f"Destination directory escapes workspace: {sub}")
            sub.mkdir(parents=True, exist_ok=True)

        for fname in filenames:
            src_file = cur_dir / fname
            if src_file.is_symlink():
                resolved_src = src_file.resolve(strict=False)
                if not resolved_src.is_relative_to(env_root) or not resolved_src.is_file():
                    raise ValueError(f"Symlink escapes environment/: {src_file}")
                src_to_copy = resolved_src
            else:
                src_to_copy = src_file
            dst_file = dst_dir / fname
            if not dst_file.resolve(strict=False).is_relative_to(work_root):
                raise ValueError(f"Destination file escapes workspace: {dst_file}")
            shutil.copy2(src_to_copy, dst_file)


def load_harbor_task(task_dir: Path) -> HarborTask:
    """Load and validate a single Harbor task directory."""
    task_dir = Path(task_dir)
    if not task_dir.exists() or not task_dir.is_dir():
        raise ValueError(f"Harbor task directory does not exist or is not a directory: {task_dir}")
    task_root = task_dir.resolve(strict=True)

    toml_path = _resolve_task_path(task_dir, task_root, "task.toml", label="task.toml", require_file=True)
    try:
        raw_toml = toml_path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        raise ValueError(f"Failed to read task.toml in {task_dir}: {exc}") from exc
    try:
        parsed = tomllib.loads(raw_toml)
    except tomllib.TOMLDecodeError as exc:
        raise ValueError(f"Malformed task.toml in {task_dir}: {exc}") from exc

    metadata_raw = parsed.get("metadata", {})
    if not isinstance(metadata_raw, dict):
        raise ValueError(f"[metadata] in task.toml must be a table in {task_dir}")
    verifier_raw = parsed.get("verifier", {})
    if not isinstance(verifier_raw, dict):
        raise ValueError(f"[verifier] in task.toml must be a table in {task_dir}")
    solution_raw = parsed.get("solution", {})
    if not isinstance(solution_raw, dict):
        raise ValueError(f"[solution] in task.toml must be a table in {task_dir}")
    environment_raw = parsed.get("environment", {})
    if not isinstance(environment_raw, dict):
        raise ValueError(f"[environment] in task.toml must be a table in {task_dir}")

    raw_id = (
        parsed.get("id")
        if "id" in parsed
        else metadata_raw.get("id")
        if "id" in metadata_raw
        else parsed.get("name")
        if "name" in parsed
        else metadata_raw.get("name")
        if "name" in metadata_raw
        else task_root.name
    )
    task_id = _validate_task_id(raw_id)

    raw_category = (
        metadata_raw.get("category")
        if "category" in metadata_raw
        else parsed.get("category", "harbor")
    )
    category = _validate_nonempty_str(raw_category, field_name="category")

    raw_difficulty = (
        metadata_raw.get("difficulty")
        if "difficulty" in metadata_raw
        else parsed.get("difficulty", "unknown")
    )
    difficulty = _validate_nonempty_str(raw_difficulty, field_name="difficulty")

    if "timeout_sec" in verifier_raw:
        timeout_sec = _validate_timeout(verifier_raw["timeout_sec"], field_name="verifier.timeout_sec")
    elif "timeout_sec" in parsed:
        timeout_sec = _validate_timeout(parsed["timeout_sec"], field_name="timeout_sec")
    elif "timeout_sec" in metadata_raw:
        timeout_sec = _validate_timeout(metadata_raw["timeout_sec"], field_name="metadata.timeout_sec")
    else:
        timeout_sec = DEFAULT_TIMEOUT_SEC

    instr_rel = parsed.get("instruction", "instruction.md")
    if not isinstance(instr_rel, str):
        raise ValueError(f"instruction path in task.toml must be a string in {task_dir}")
    instr_path = _resolve_task_path(task_dir, task_root, instr_rel, label="instruction.md", require_file=True)
    try:
        instruction = instr_path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        raise ValueError(f"Failed to read instruction.md in {task_dir}: {exc}") from exc
    if not instruction.strip():
        raise ValueError(f"instruction.md must be non-empty in {task_dir}")

    # Test script: explicit override in [verifier], else tests/test.sh, else verify.sh.
    explicit_test = verifier_raw.get("test_script") or verifier_raw.get("script")
    if explicit_test is not None:
        if not isinstance(explicit_test, str):
            raise ValueError(f"verifier test script path must be a string in {task_dir}")
        test_script = _resolve_task_path(task_dir, task_root, explicit_test, label="test_script", require_file=True)
    else:
        default_test = task_dir / "tests" / "test.sh"
        alt_test = task_dir / "verify.sh"
        if default_test.exists() or default_test.is_symlink() or (task_dir / "tests").is_symlink():
            test_script = _resolve_task_path(task_dir, task_root, "tests/test.sh", label="tests/test.sh", require_file=True)
        elif alt_test.exists() or alt_test.is_symlink():
            test_script = _resolve_task_path(task_dir, task_root, "verify.sh", label="verify.sh", require_file=True)
        else:
            raise ValueError(f"Missing required test script (tests/test.sh or verify.sh) in {task_dir}")

    # Optional oracle script: explicit override in [solution], else solution/solve.sh if present.
    oracle_script: Path | None = None
    explicit_oracle = solution_raw.get("script") or solution_raw.get("oracle_script")
    if explicit_oracle is not None:
        if not isinstance(explicit_oracle, str):
            raise ValueError(f"solution script path must be a string in {task_dir}")
        oracle_script = _resolve_task_path(task_dir, task_root, explicit_oracle, label="oracle_script", require_file=True)
    else:
        default_oracle = task_dir / "solution" / "solve.sh"
        if default_oracle.exists() or default_oracle.is_symlink() or (task_dir / "solution").is_symlink():
            oracle_script = _resolve_task_path(
                task_dir, task_root, "solution/solve.sh", label="solution/solve.sh", require_file=True
            )

    # Optional environment directory.
    environment_dir: Path | None = None
    explicit_env = environment_raw.get("dir") or environment_raw.get("path")
    if explicit_env is not None:
        if not isinstance(explicit_env, str):
            raise ValueError(f"environment dir path must be a string in {task_dir}")
        environment_dir = _resolve_task_path(
            task_dir, task_root, explicit_env, label="environment", require_dir=True
        )
        _validate_environment_tree(environment_dir)
    else:
        default_env = task_dir / "environment"
        if default_env.exists() or default_env.is_symlink():
            environment_dir = _resolve_task_path(
                task_dir, task_root, "environment", label="environment", require_dir=True
            )
            _validate_environment_tree(environment_dir)

    return HarborTask(
        id=task_id,
        task_dir=task_root,
        instruction=instruction,
        test_script=test_script,
        category=category,
        difficulty=difficulty,
        timeout_sec=timeout_sec,
        oracle_script=oracle_script,
        environment_dir=environment_dir,
        metadata=dict(metadata_raw),
    )


def load_harbor_tasks(root: Path) -> list[HarborTask]:
    """Load all Harbor task directories under `root` (or `root` itself if it contains `task.toml`)."""
    root = Path(root)
    if not root.exists() or not root.is_dir():
        raise ValueError(f"Tasks root does not exist or is not a directory: {root}")
    root_resolved = root.resolve(strict=True)

    direct_toml = root / "task.toml"
    if direct_toml.exists() or direct_toml.is_symlink():
        return [load_harbor_task(root)]

    tasks: list[HarborTask] = []
    seen_ids: set[str] = set()
    for child in sorted(root.iterdir(), key=lambda p: p.name):
        if child.name.startswith(".") or child.name == "__pycache__":
            continue
        if child.is_symlink():
            resolved_child = child.resolve(strict=False)
            if not resolved_child.is_relative_to(root_resolved):
                raise ValueError(f"Symlinked task directory escapes root: {child}")
            raise ValueError(f"Symlinked task directory disallowed: {child}")
        if not child.is_dir():
            continue
        ht = load_harbor_task(child)
        if ht.id in seen_ids:
            raise ValueError(f"Duplicate Harbor task ID {ht.id!r} under {root}")
        seen_ids.add(ht.id)
        tasks.append(ht)
    return tasks


def _run_shell_script(
    script: Path,
    *,
    work_dir: Path,
    test_dir: Path,
    timeout_sec: int,
) -> tuple[int | None, str]:
    """Execute a POSIX shell script with `shell=False` and bounded timeout."""
    env = os.environ.copy()
    env["WORK_DIR"] = str(work_dir)
    env["TEST_DIR"] = str(test_dir)
    try:
        proc = subprocess.run(
            ["/bin/sh", str(script)],
            cwd=work_dir,
            env=env,
            shell=False,
            capture_output=True,
            text=True,
            timeout=timeout_sec,
        )
    except subprocess.TimeoutExpired:
        return None, f"timeout after {timeout_sec}s"
    except OSError as exc:
        return -1, str(exc)

    combined = (proc.stdout + "\n" + proc.stderr).strip()
    detail = combined[-400:] if combined else f"exit={proc.returncode}"
    return proc.returncode, detail


def harbor_to_eval_task(ht: HarborTask) -> EvalTask:
    """Convert a `HarborTask` into a Bate `EvalTask`."""
    first_line = next((line.strip() for line in ht.instruction.splitlines() if line.strip()), ht.id)
    description = first_line[:200]

    def _setup(work: Path, _bot: Path) -> None:
        work.mkdir(parents=True, exist_ok=True)
        if ht.environment_dir is not None:
            _copy_environment(ht.environment_dir, work)

    def _verify(work: Path, _bot: Path) -> tuple[bool, str]:
        task_root = ht.task_dir.resolve(strict=True)
        script_resolved = ht.test_script.resolve(strict=False)
        if not script_resolved.is_relative_to(task_root) or not script_resolved.is_file():
            raise ValueError(f"test_script escapes task directory or is missing: {ht.test_script}")
        code, detail = _run_shell_script(
            ht.test_script,
            work_dir=work,
            test_dir=ht.test_script.parent,
            timeout_sec=ht.timeout_sec,
        )
        return code == 0, detail

    return EvalTask(
        id=ht.id,
        category=ht.category,
        description=description,
        turns=[TaskTurn(ht.instruction)],
        setup=_setup,
        verify=_verify,
    )


def verify_oracle(ht: HarborTask, timeout: int | None = None) -> OracleResult:
    """Verify a task's oracle script in an isolated temp workspace.

    Steps:
      1. Confirm `tests/test.sh` FAILS before running the oracle (catches trivial tasks).
      2. Run `solution/solve.sh` with `shell=False` and bounded timeout.
      3. Confirm `tests/test.sh` exits 0 after running the oracle.
    """
    start = time.monotonic()

    def _elapsed_ms() -> int:
        return int((time.monotonic() - start) * 1000)

    eff_timeout = ht.timeout_sec if timeout is None else _validate_timeout(timeout, field_name="timeout")

    if ht.oracle_script is None or not ht.oracle_script.exists():
        return OracleResult(
            task_id=ht.id,
            passed=False,
            pre_oracle_failed=False,
            oracle_exit=None,
            post_oracle_exit=None,
            reason="missing_oracle",
            wall_ms=_elapsed_ms(),
        )

    task_root = ht.task_dir.resolve(strict=True)
    if not ht.oracle_script.resolve(strict=False).is_relative_to(task_root):
        raise ValueError(f"oracle_script escapes task directory: {ht.oracle_script}")
    if not ht.test_script.resolve(strict=False).is_relative_to(task_root):
        raise ValueError(f"test_script escapes task directory: {ht.test_script}")

    tmp_root = Path(tempfile.mkdtemp(prefix="bate-harbor-oracle-"))
    try:
        pre_work = tmp_root / "pre_work"
        work = tmp_root / "work"
        pre_work.mkdir()
        work.mkdir()
        if ht.environment_dir is not None:
            _copy_environment(ht.environment_dir, pre_work)
            _copy_environment(ht.environment_dir, work)

        # 1. Pre-oracle test must fail.
        pre_code, _pre_detail = _run_shell_script(
            ht.test_script,
            work_dir=pre_work,
            test_dir=ht.test_script.parent,
            timeout_sec=eff_timeout,
        )
        if pre_code is None:
            return OracleResult(
                task_id=ht.id,
                passed=False,
                pre_oracle_failed=False,
                oracle_exit=None,
                post_oracle_exit=None,
                reason="pre_oracle_test_timeout",
                wall_ms=_elapsed_ms(),
            )
        if pre_code == 0:
            return OracleResult(
                task_id=ht.id,
                passed=False,
                pre_oracle_failed=False,
                oracle_exit=None,
                post_oracle_exit=None,
                reason="test_passed_before_oracle",
                wall_ms=_elapsed_ms(),
            )

        # 2. Run oracle script.
        oracle_code, _oracle_detail = _run_shell_script(
            ht.oracle_script,
            work_dir=work,
            test_dir=ht.test_script.parent,
            timeout_sec=eff_timeout,
        )
        if oracle_code is None:
            return OracleResult(
                task_id=ht.id,
                passed=False,
                pre_oracle_failed=True,
                oracle_exit=None,
                post_oracle_exit=None,
                reason="oracle_timeout",
                wall_ms=_elapsed_ms(),
            )
        if oracle_code != 0:
            return OracleResult(
                task_id=ht.id,
                passed=False,
                pre_oracle_failed=True,
                oracle_exit=oracle_code,
                post_oracle_exit=None,
                reason=f"oracle_failed:exit={oracle_code}",
                wall_ms=_elapsed_ms(),
            )

        # 3. Post-oracle test must pass.
        post_code, _post_detail = _run_shell_script(
            ht.test_script,
            work_dir=work,
            test_dir=ht.test_script.parent,
            timeout_sec=eff_timeout,
        )
        if post_code is None:
            return OracleResult(
                task_id=ht.id,
                passed=False,
                pre_oracle_failed=True,
                oracle_exit=oracle_code,
                post_oracle_exit=None,
                reason="post_oracle_test_timeout",
                wall_ms=_elapsed_ms(),
            )
        if post_code != 0:
            return OracleResult(
                task_id=ht.id,
                passed=False,
                pre_oracle_failed=True,
                oracle_exit=oracle_code,
                post_oracle_exit=post_code,
                reason=f"post_oracle_test_failed:exit={post_code}",
                wall_ms=_elapsed_ms(),
            )

        return OracleResult(
            task_id=ht.id,
            passed=True,
            pre_oracle_failed=True,
            oracle_exit=oracle_code,
            post_oracle_exit=0,
            reason="ok",
            wall_ms=_elapsed_ms(),
        )
    finally:
        shutil.rmtree(tmp_root, ignore_errors=True)


def _sanitize_segment(raw: Any, *, fallback: str) -> str:
    text = str(raw) if raw is not None else ""
    cleaned = _UNSAFE_SEG_RE.sub("_", text)
    cleaned = _MULTI_DOT_RE.sub("_", cleaned).strip("._")
    if not cleaned:
        return fallback
    return cleaned[:128]


def _load_trials_from_jsonl(jsonl_path: Path) -> list[dict[str, Any]]:
    records: list[dict[str, Any]] = []
    lines = jsonl_path.read_text(encoding="utf-8").splitlines()
    for lineno, raw in enumerate(lines, start=1):
        if not raw.strip():
            continue
        try:
            rec = json.loads(raw)
        except json.JSONDecodeError as exc:
            raise ValueError(f"Malformed JSON in {jsonl_path}:{lineno}: {exc}") from exc
        if not isinstance(rec, dict):
            raise ValueError(f"Expected JSON object in {jsonl_path}:{lineno}")

        meta = rec.get("meta") if isinstance(rec.get("meta"), dict) else {}
        example_id = str(rec.get("example_id", ""))
        if "::" in example_id:
            ex_task, ex_trial = example_id.split("::", 1)
        else:
            ex_task, ex_trial = example_id, ""

        task_name = str(meta.get("task") or ex_task or rec.get("task_id") or f"task_{lineno}")
        trial_name = str(rec.get("trial") or ex_trial or f"t{lineno}")

        if "score" in rec and rec["score"] is not None:
            passed = float(rec["score"]) >= 1.0
        else:
            passed = bool(rec.get("passed", False))
        reward = 1.0 if passed else 0.0

        records.append(
            {
                "task_name": task_name,
                "trial_name": trial_name,
                "model": str(rec.get("model") or "unknown"),
                "reward": reward,
                "failure_mode": str(rec.get("failure_mode") or ("pass" if passed else "wrong_answer")),
                "tokens_in": int(rec.get("tokens_in", 0) or 0),
                "tokens_out": int(rec.get("tokens_out", 0) or 0),
                "tool_calls": int(rec.get("tool_calls", 0) or 0),
                "latency_ms": int(rec.get("latency_ms", rec.get("wall_ms", 0)) or 0),
            }
        )
    return records


def _load_trials_from_result_files(run_dir: Path) -> list[dict[str, Any]]:
    run_root = run_dir.resolve(strict=True)
    records: list[dict[str, Any]] = []
    for idx, res_file in enumerate(sorted(run_dir.glob("**/result.json")), start=1):
        if res_file.is_symlink() or not res_file.resolve(strict=False).is_relative_to(run_root):
            raise ValueError(f"result.json escapes run directory: {res_file}")
        try:
            res = json.loads(res_file.read_text(encoding="utf-8"))
        except json.JSONDecodeError as exc:
            raise ValueError(f"Malformed JSON in {res_file}: {exc}") from exc
        if not isinstance(res, dict):
            raise ValueError(f"Expected JSON object in {res_file}")

        trace_path = res_file.parent / "trace.jsonl"
        raw_trace = res.get("trace_path")
        if raw_trace and not trace_path.exists():
            candidate_trace = Path(str(raw_trace))
            if not candidate_trace.is_symlink() and candidate_trace.resolve(strict=False).is_relative_to(run_root):
                trace_path = candidate_trace
        traj = parse_trace(trace_path)

        task_name = str(res.get("task_id") or res_file.parent.parent.name or f"task_{idx}")
        trial_name = str(res.get("trial") or res_file.parent.name or f"t{idx}")
        if "passed" in res:
            passed = bool(res["passed"])
        else:
            passed = float(res.get("score", 0.0) or 0.0) >= 1.0
        reward = 1.0 if passed else 0.0
        failure_mode = str(res.get("failure_mode") or classify_failure({**res, "passed": passed}, traj))

        records.append(
            {
                "task_name": task_name,
                "trial_name": trial_name,
                "model": str(res.get("model") or "unknown"),
                "reward": reward,
                "failure_mode": failure_mode,
                "tokens_in": int(res.get("tokens_in", traj["tokens_in"]) or 0),
                "tokens_out": int(res.get("tokens_out", traj["tokens_out"]) or 0),
                "tool_calls": int(res.get("tool_calls", traj["tool_calls"]) or 0),
                "latency_ms": int(res.get("latency_ms", res.get("wall_ms", 0)) or 0),
            }
        )
    return records


def export_harbor(run_dir: Path, out_dir: Path) -> Path:
    """Export a Bate eval run directory into Harbor `job.json` + per-trial `result.json` files.

    Returns the path to the written `job.json`.
    """
    run_dir = Path(run_dir)
    out_dir = Path(out_dir)
    if not run_dir.exists() or not run_dir.is_dir():
        raise ValueError(f"Run directory does not exist or is not a directory: {run_dir}")

    jsonl_path = run_dir / "results.jsonl"
    if jsonl_path.exists():
        run_root = run_dir.resolve(strict=True)
        if jsonl_path.is_symlink() or not jsonl_path.resolve(strict=False).is_relative_to(run_root):
            raise ValueError(f"results.jsonl escapes run directory: {jsonl_path}")
        records = _load_trials_from_jsonl(jsonl_path)
    else:
        records = _load_trials_from_result_files(run_dir)

    out_dir.mkdir(parents=True, exist_ok=True)
    trials_dir = out_dir / "trials"
    trials_dir.mkdir(parents=True, exist_ok=True)
    out_root = out_dir.resolve(strict=True)
    trials_root = trials_dir.resolve(strict=True)

    trial_paths: list[str] = []
    used_dirs: set[str] = set()
    n_passed = 0
    reward_sum = 0.0
    total_tokens_in = 0
    total_tokens_out = 0

    for idx, rec in enumerate(records, start=1):
        safe_task = _sanitize_segment(rec["task_name"], fallback=f"task_{idx}")
        safe_trial = _sanitize_segment(rec["trial_name"], fallback=f"t{idx}")
        base_dirname = f"{safe_task}__{safe_trial}"
        dirname = base_dirname
        suffix = 2
        while dirname in used_dirs:
            dirname = f"{base_dirname}_{suffix}"
            suffix += 1
        used_dirs.add(dirname)

        trial_dir = trials_dir / dirname
        resolved_trial_dir = trial_dir.resolve(strict=False)
        if not resolved_trial_dir.is_relative_to(trials_root) or not resolved_trial_dir.is_relative_to(out_root):
            raise ValueError(f"Sanitized trial directory escapes output directory: {trial_dir}")
        trial_dir.mkdir(parents=True, exist_ok=True)

        reward = 1.0 if rec["reward"] >= 1.0 else 0.0
        if reward >= 1.0:
            n_passed += 1
        reward_sum += reward
        total_tokens_in += rec["tokens_in"]
        total_tokens_out += rec["tokens_out"]

        trial_payload = {
            "task_name": rec["task_name"],
            "trial_name": rec["trial_name"],
            "model": rec["model"],
            "verifier_result": {
                "rewards": {
                    "reward": reward,
                }
            },
            "failure_mode": rec["failure_mode"],
            "agent_execution": {
                "tokens_in": rec["tokens_in"],
                "tokens_out": rec["tokens_out"],
                "tool_calls": rec["tool_calls"],
                "latency_ms": rec["latency_ms"],
            },
        }
        result_path = trial_dir / "result.json"
        if not result_path.resolve(strict=False).is_relative_to(out_root):
            raise ValueError(f"Result file path escapes output directory: {result_path}")
        result_path.write_text(json.dumps(trial_payload, indent=2) + "\n", encoding="utf-8")
        trial_paths.append(f"trials/{dirname}/result.json")

    n_trials = len(records)
    mean_reward = (reward_sum / n_trials) if n_trials else 0.0
    job_payload = {
        "schema_version": HARBOR_JOB_SCHEMA_VERSION,
        "run_name": run_dir.name,
        "n_trials": n_trials,
        "n_passed": n_passed,
        "mean_reward": mean_reward,
        "total_tokens_in": total_tokens_in,
        "total_tokens_out": total_tokens_out,
        "trials": trial_paths,
    }
    job_path = out_dir / "job.json"
    job_path.write_text(json.dumps(job_payload, indent=2) + "\n", encoding="utf-8")
    return job_path


def _normalize_argv(argv: list[str]) -> list[str]:
    if not argv:
        return argv
    first = argv[0]
    if first == "--verify-oracle":
        return ["verify-oracle", *argv[1:]]
    if first.startswith("--verify-oracle="):
        return ["verify-oracle", first.split("=", 1)[1], *argv[1:]]
    return argv


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="harbor.py",
        description="Harbor / Terminal-Bench 2.0 adapter for Bate evals.",
        epilog="Shorthand: `harbor.py --verify-oracle <tasks_root> [--task <id>]` is equivalent to `verify-oracle`.",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_list = sub.add_parser("list", help="List Harbor tasks under a tasks root directory.")
    p_list.add_argument("tasks_root", type=Path, help="Directory containing Harbor task folders.")

    p_oracle = sub.add_parser("verify-oracle", help="Verify task oracle scripts in isolated temp workspaces.")
    p_oracle.add_argument("tasks_root", type=Path, help="Directory containing Harbor task folders.")
    p_oracle.add_argument("--task", dest="task_id", default=None, help="Verify only the task with this ID.")
    p_oracle.add_argument("--timeout", type=int, default=None, help="Override per-script timeout in seconds.")

    p_export = sub.add_parser("export-harbor", help="Export a Bate eval run into Harbor job.json + trials/ format.")
    p_export.add_argument("run_dir", type=Path, help="Bate eval run directory.")
    p_export.add_argument("--out", required=True, type=Path, help="Output directory for Harbor artifacts.")

    return parser


def main(argv: list[str] | None = None) -> int:
    raw_argv = list(sys.argv[1:] if argv is None else argv)
    normalized = _normalize_argv(raw_argv)
    parser = _build_parser()
    try:
        args = parser.parse_args(normalized)
    except SystemExit as exc:
        return int(exc.code) if isinstance(exc.code, int) else 2

    try:
        if args.command == "list":
            tasks = load_harbor_tasks(args.tasks_root)
            summary = [
                {
                    "id": t.id,
                    "category": t.category,
                    "difficulty": t.difficulty,
                    "timeout_sec": t.timeout_sec,
                    "has_oracle": t.oracle_script is not None,
                    "has_environment": t.environment_dir is not None,
                }
                for t in tasks
            ]
            print(json.dumps(summary, indent=2))
            return 0

        if args.command == "verify-oracle":
            tasks = load_harbor_tasks(args.tasks_root)
            if args.task_id is not None:
                tasks = [t for t in tasks if t.id == args.task_id]
                if not tasks:
                    print(f"Task not found: {args.task_id}", file=sys.stderr)
                    return 1
            if not tasks:
                print(f"No Harbor tasks found in {args.tasks_root}", file=sys.stderr)
                return 1
            results = [verify_oracle(t, timeout=args.timeout) for t in tasks]
            print(json.dumps([asdict(r) for r in results], indent=2))
            return 0 if all(r.passed for r in results) else 1

        if args.command == "export-harbor":
            job_path = export_harbor(args.run_dir, args.out)
            job = json.loads(job_path.read_text(encoding="utf-8"))
            print(json.dumps({"job_json": str(job_path), **job}, indent=2))
            return 0
    except ValueError as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
