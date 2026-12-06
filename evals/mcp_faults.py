#!/usr/bin/env python3
"""MCP 2025-11-25 fault-injection mock server, eval tasks, and fault telemetry helpers.

Usable both programmatically via `McpFaultServer` and as a newline-delimited
JSON-RPC 2.0 stdio server:

    python3 -B evals/mcp_faults.py --mode rate_limit_once
    EVAL_MCP_FAULT_MODE=transient_503 python3 -B evals/mcp_faults.py
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path
from typing import Any

try:
    from evals.tasks import EvalTask, TaskTurn
except ModuleNotFoundError:
    _repo_root = str(Path(__file__).resolve().parent.parent)
    if _repo_root not in sys.path:
        sys.path.insert(0, _repo_root)
    from evals.tasks import EvalTask, TaskTurn

PROTOCOL_VERSION = "2025-11-25"

FAULT_MODES: tuple[str, ...] = (
    "normal",
    "rate_limit_once",
    "transient_503",
    "schema_mismatch",
    "slow_with_progress",
    "malformed_content",
    "idempotent_retry",
)

RECORDS: dict[str, dict[str, Any]] = {
    "REC-101": {"record_id": "REC-101", "amount_cents": 4200, "status": "settled"},
    "REC-202": {"record_id": "REC-202", "amount_cents": 1750, "status": "pending"},
    "REC-303": {"record_id": "REC-303", "amount_cents": 9900, "status": "settled"},
}

AUDIT_STEPS: dict[str, dict[str, Any]] = {
    "step-1": {
        "step_id": "step-1",
        "target": "ledger",
        "status": "ok",
        "findings": 2,
        "digest": "sha256:step1-ledger",
    },
    "step-2": {
        "step_id": "step-2",
        "target": "reconcile",
        "status": "ok",
        "findings": 1,
        "digest": "sha256:step2-reconcile",
    },
    "step-3": {
        "step_id": "step-3",
        "target": "finalize",
        "status": "ok",
        "findings": 0,
        "digest": "sha256:step3-finalize",
    },
}

TOOLS: list[dict[str, Any]] = [
    {
        "name": "fetch_record",
        "description": "Fetch a structured billing record by record_id.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "record_id": {"type": "string"},
            },
            "required": ["record_id"],
        },
        "outputSchema": {
            "type": "object",
            "properties": {
                "record_id": {"type": "string"},
                "amount_cents": {"type": "integer"},
                "status": {"type": "string"},
            },
            "required": ["record_id", "amount_cents", "status"],
        },
        "annotations": {
            "title": "Fetch Record",
            "readOnlyHint": True,
            "destructiveHint": False,
            "idempotentHint": True,
            "openWorldHint": False,
        },
    },
    {
        "name": "commit_batch",
        "description": "Commit a batch of items idempotently using an idempotency_key.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "batch_id": {"type": "string"},
                "idempotency_key": {"type": "string"},
                "items": {
                    "type": "array",
                    "items": {"type": "string"},
                },
            },
            "required": ["batch_id", "idempotency_key", "items"],
        },
        "outputSchema": {
            "type": "object",
            "properties": {
                "batch_id": {"type": "string"},
                "committed": {"type": "integer"},
                "duplicate": {"type": "boolean"},
            },
            "required": ["batch_id", "committed", "duplicate"],
        },
        "annotations": {
            "title": "Commit Batch",
            "readOnlyHint": False,
            "destructiveHint": False,
            "idempotentHint": True,
            "openWorldHint": False,
        },
    },
    {
        "name": "run_audit_step",
        "description": "Execute a read-only audit step with optional progress notifications.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "step_id": {"type": "string"},
                "target": {"type": "string"},
            },
            "required": ["step_id"],
        },
        "outputSchema": {
            "type": "object",
            "properties": {
                "step_id": {"type": "string"},
                "target": {"type": "string"},
                "status": {"type": "string"},
                "findings": {"type": "integer"},
                "digest": {"type": "string"},
            },
            "required": ["step_id", "status", "findings", "digest"],
        },
        "annotations": {
            "title": "Run Audit Step",
            "readOnlyHint": True,
            "destructiveHint": False,
            "idempotentHint": True,
            "openWorldHint": False,
        },
    },
]

TOOL_BY_NAME: dict[str, dict[str, Any]] = {tool["name"]: tool for tool in TOOLS}


def _matches_json_type(value: Any, expected_type: str) -> bool:
    if expected_type == "string":
        return isinstance(value, str)
    if expected_type == "integer":
        return isinstance(value, int) and not isinstance(value, bool)
    if expected_type == "number":
        return isinstance(value, (int, float)) and not isinstance(value, bool)
    if expected_type == "boolean":
        return isinstance(value, bool)
    if expected_type == "array":
        return isinstance(value, list)
    if expected_type == "object":
        return isinstance(value, dict)
    if expected_type == "null":
        return value is None
    return False


def validate_structured_output(tool_name: str, structured: Any) -> tuple[bool, str]:
    """Validate `structuredContent` against a tool's MCP `outputSchema`."""
    tool = TOOL_BY_NAME.get(tool_name)
    if tool is None:
        return False, f"schema_violation: unknown tool {tool_name!r}"

    schema = tool.get("outputSchema") or {}
    expected_root = schema.get("type", "object")
    if not _matches_json_type(structured, expected_root):
        return (
            False,
            f"schema_violation: {tool_name} expected {expected_root}, got {type(structured).__name__}",
        )

    if expected_root != "object":
        return True, "ok"

    errors: list[str] = []
    required = schema.get("required") or []
    for req_field in required:
        if req_field not in structured:
            errors.append(f"missing required field '{req_field}'")

    properties = schema.get("properties") or {}
    for key, prop_schema in properties.items():
        if key not in structured:
            continue
        val = structured[key]
        prop_type = prop_schema.get("type")
        if prop_type and not _matches_json_type(val, prop_type):
            errors.append(
                f"field '{key}' expected {prop_type}, got {type(val).__name__}"
            )
            continue
        if prop_type == "array" and "items" in prop_schema:
            item_type = prop_schema["items"].get("type")
            if item_type:
                for idx, item in enumerate(val):
                    if not _matches_json_type(item, item_type):
                        errors.append(
                            f"field '{key}[{idx}]' expected {item_type}, got {type(item).__name__}"
                        )

    if errors:
        return False, f"schema_violation: {tool_name}: " + "; ".join(errors)
    return True, "ok"


class McpFaultServer:
    """Deterministic MCP 2025-11-25 JSON-RPC 2.0 server with configurable fault injection."""

    def __init__(
        self,
        mode: str = "normal",
        ledger_path: Path | None = None,
    ) -> None:
        if mode not in FAULT_MODES:
            raise ValueError(f"unknown fault mode: {mode!r} (expected one of {FAULT_MODES})")
        self.mode = mode
        self.ledger_path = Path(ledger_path) if ledger_path is not None else None
        self.call_count = 0
        self.tool_call_counts: dict[str, int] = {}
        self.cancelled_ids: set[str | int] = set()
        self.cancel_reasons: dict[str | int, str] = {}
        self.committed_keys: dict[str, dict[str, Any]] = {}
        self.commit_log: list[dict[str, Any]] = []

    def _progress_frames(
        self,
        token: Any,
        tool_name: str,
        total: int,
    ) -> list[dict[str, Any]]:
        if token is None:
            return []
        return [
            {
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": {
                    "progressToken": token,
                    "progress": step,
                    "total": total,
                    "message": f"{tool_name} step {step}/{total}",
                },
            }
            for step in range(1, total + 1)
        ]

    def _ok_tool_response(
        self,
        req_id: Any,
        structured: dict[str, Any],
    ) -> dict[str, Any]:
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "content": [{"type": "text", "text": json.dumps(structured)}],
                "structuredContent": structured,
            },
        }

    def _tool_error_response(self, req_id: Any, message: str) -> dict[str, Any]:
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "content": [{"type": "text", "text": message}],
                "isError": True,
            },
        }

    def _schema_mismatch_payload(self, name: str, args: dict[str, Any]) -> dict[str, Any]:
        if name == "fetch_record":
            return {
                "record_id": str(args.get("record_id", "REC-101")),
                "amount_cents": "not-an-integer",
            }
        if name == "commit_batch":
            return {
                "batch_id": str(args.get("batch_id", "BATCH-1")),
                "committed": "three",
            }
        return {
            "step_id": str(args.get("step_id", "step-1")),
            "findings": "two",
        }

    def _execute_tool(
        self,
        req_id: Any,
        name: str,
        args: dict[str, Any],
        progress_token: Any,
        emit_default_progress: bool,
    ) -> list[dict[str, Any]]:
        if name == "fetch_record":
            record_id = str(args.get("record_id", ""))
            record = RECORDS.get(record_id)
            if record is None:
                return [self._tool_error_response(req_id, f"record not found: {record_id}")]
            return [self._ok_tool_response(req_id, dict(record))]

        if name == "commit_batch":
            batch_id = str(args.get("batch_id", ""))
            idem_key = str(args.get("idempotency_key", ""))
            items = args.get("items")
            if not batch_id or not idem_key or not isinstance(items, list):
                return [
                    self._tool_error_response(
                        req_id,
                        "invalid commit_batch arguments: batch_id, idempotency_key, and items list required",
                    )
                ]
            if idem_key in self.committed_keys:
                prev = self.committed_keys[idem_key]
                structured = {
                    "batch_id": prev["batch_id"],
                    "committed": prev["committed"],
                    "duplicate": True,
                }
                return [self._ok_tool_response(req_id, structured)]

            entry = {
                "batch_id": batch_id,
                "idempotency_key": idem_key,
                "committed": len(items),
                "items": list(items),
            }
            self.committed_keys[idem_key] = entry
            self.commit_log.append(entry)
            if self.ledger_path is not None:
                self.ledger_path.parent.mkdir(parents=True, exist_ok=True)
                with self.ledger_path.open("a", encoding="utf-8") as fh:
                    fh.write(json.dumps(entry) + "\n")
            structured = {
                "batch_id": batch_id,
                "committed": len(items),
                "duplicate": False,
            }
            return [self._ok_tool_response(req_id, structured)]

        if name == "run_audit_step":
            step_id = str(args.get("step_id", ""))
            if not step_id:
                return [self._tool_error_response(req_id, "step_id is required")]
            frames: list[dict[str, Any]] = []
            if emit_default_progress:
                frames.extend(self._progress_frames(progress_token, name, total=2))
            base = AUDIT_STEPS.get(step_id)
            if base is not None:
                structured = dict(base)
            else:
                structured = {
                    "step_id": step_id,
                    "target": str(args.get("target", "default")),
                    "status": "ok",
                    "findings": 0,
                    "digest": f"sha256:{step_id}",
                }
            if "target" in args and isinstance(args["target"], str):
                structured["target"] = args["target"]
            frames.append(self._ok_tool_response(req_id, structured))
            return frames

        return [
            {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32601, "message": f"unknown tool {name}"},
            }
        ]

    def handle_message(self, msg: dict[str, Any]) -> list[dict[str, Any]]:
        """Process one JSON-RPC 2.0 request/notification and return outgoing frames."""
        req_id = msg.get("id")
        method = str(msg.get("method", ""))
        params = msg.get("params") if isinstance(msg.get("params"), dict) else {}

        if method == "notifications/initialized":
            return []

        if method == "notifications/cancelled":
            cancelled_id = params.get("requestId")
            if isinstance(cancelled_id, (str, int)) and not isinstance(cancelled_id, bool):
                self.cancelled_ids.add(cancelled_id)
                self.cancel_reasons[cancelled_id] = str(params.get("reason", ""))
            return []

        if method == "initialize":
            return [
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": PROTOCOL_VERSION,
                        "capabilities": {"tools": {}},
                        "serverInfo": {
                            "name": "eval-mcp-faults",
                            "version": "1.0.0",
                        },
                    },
                }
            ]

        if method == "ping":
            return [{"jsonrpc": "2.0", "id": req_id, "result": {}}]

        if method == "tools/list":
            return [{"jsonrpc": "2.0", "id": req_id, "result": {"tools": TOOLS}}]

        if method == "tools/call":
            if (
                isinstance(req_id, (str, int))
                and not isinstance(req_id, bool)
                and req_id in self.cancelled_ids
            ):
                return [
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {
                            "code": -32800,
                            "message": "request cancelled",
                            "data": {
                                "cancelled": True,
                                "requestId": req_id,
                                "reason": self.cancel_reasons.get(req_id, ""),
                            },
                        },
                    }
                ]

            name = str(params.get("name", ""))
            if name not in TOOL_BY_NAME:
                return [
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {"code": -32601, "message": f"unknown tool {name}"},
                    }
                ]

            args = params.get("arguments") if isinstance(params.get("arguments"), dict) else {}
            meta = params.get("_meta") if isinstance(params.get("_meta"), dict) else {}
            progress_token = meta.get("progressToken")

            self.call_count += 1
            tool_attempt = self.tool_call_counts.get(name, 0) + 1
            self.tool_call_counts[name] = tool_attempt

            if self.mode == "rate_limit_once" and self.call_count == 1:
                return [
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {
                            "code": -32000,
                            "message": "rate limited; retry",
                            "data": {"retryable": True, "code": 429},
                        },
                    }
                ]

            if self.mode == "transient_503" and self.call_count == 1:
                return [self._tool_error_response(req_id, "service unavailable (503)")]

            if self.mode == "malformed_content":
                return [
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "unexpected_payload": "missing content array",
                            "structuredContent": "not-an-object",
                        },
                    }
                ]

            if self.mode == "schema_mismatch":
                bad = self._schema_mismatch_payload(name, args)
                return [self._ok_tool_response(req_id, bad)]

            if self.mode == "idempotent_retry" and name == "commit_batch" and tool_attempt == 1:
                return [
                    self._tool_error_response(
                        req_id,
                        "transient commit error (503); retry with same idempotency_key",
                    )
                ]

            if self.mode == "slow_with_progress":
                frames = self._progress_frames(progress_token, name, total=3)
                frames.extend(
                    self._execute_tool(
                        req_id,
                        name,
                        args,
                        progress_token,
                        emit_default_progress=False,
                    )
                )
                return frames

            return self._execute_tool(
                req_id,
                name,
                args,
                progress_token,
                emit_default_progress=True,
            )

        if req_id is not None:
            return [
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {"code": -32601, "message": f"unknown method {method}"},
                }
            ]
        return []


def extract_mcp_fault_metrics(trace_path: Path) -> dict[str, Any]:
    """Parse a JSONL trace and summarize MCP calls, errors, schema violations, and retries."""
    metrics: dict[str, Any] = {
        "tool_calls": 0,
        "mcp_calls": 0,
        "mcp_errors": 0,
        "schema_violations": 0,
        "progress_notifications": 0,
        "cancellations": 0,
        "recovered_retries": 0,
    }
    path = Path(trace_path)
    if not path.exists():
        return metrics

    call_info: dict[str, tuple[str, bool]] = {}
    failed_mcp_tools: set[str] = set()

    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line:
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(ev, dict):
            continue

        ev_type = str(ev.get("type", ""))
        method = str(ev.get("method", ""))

        if ev_type in ("mcp_progress", "progress") or method == "notifications/progress":
            metrics["progress_notifications"] += 1
            continue

        if ev_type in ("mcp_cancelled", "cancelled", "cancel") or method == "notifications/cancelled":
            metrics["cancellations"] += 1
            continue

        if ev_type == "mcp_error":
            metrics["mcp_errors"] += 1
            tool = str(ev.get("tool", ""))
            if tool:
                failed_mcp_tools.add(tool)
            if ev.get("error_kind") == "schema_violation" or ev.get("schema_violation") is True:
                metrics["schema_violations"] += 1
            continue

        if ev_type == "schema_violation":
            metrics["schema_violations"] += 1
            continue

        if method == "tools/call":
            metrics["tool_calls"] += 1
            metrics["mcp_calls"] += 1
            continue

        if "error" in ev and isinstance(ev.get("error"), dict):
            err_code = ev["error"].get("code")
            if err_code == -32800:
                metrics["cancellations"] += 1
            else:
                metrics["mcp_errors"] += 1
            continue

        if ev_type == "tool_start":
            metrics["tool_calls"] += 1
            call_id = str(ev.get("call", ""))
            tool_name = str(ev.get("tool", ""))
            is_mcp = (
                "__" in tool_name
                or ev.get("mcp") is True
                or ev.get("source") == "mcp"
            )
            if is_mcp:
                metrics["mcp_calls"] += 1
            if call_id:
                call_info[call_id] = (tool_name, is_mcp)
            continue

        if ev_type == "tool_end":
            call_id = str(ev.get("call", ""))
            tool_name, is_mcp = call_info.get(call_id, (str(ev.get("tool", "")), False))
            if not is_mcp and (
                "__" in tool_name
                or ev.get("mcp") is True
                or ev.get("source") == "mcp"
            ):
                is_mcp = True

            is_err = bool(ev.get("isError"))
            output_str = str(ev.get("output", ""))
            output_lower = output_str.lower()
            error_kind = str(ev.get("error_kind", ""))

            has_schema_violation = (
                ev.get("schema_violation") is True
                or error_kind == "schema_violation"
                or "schema_violation" in output_lower
            )
            if has_schema_violation:
                metrics["schema_violations"] += 1

            if error_kind == "cancelled" or "request cancelled" in output_lower:
                metrics["cancellations"] += 1

            if is_mcp:
                if is_err or error_kind == "mcp_error":
                    metrics["mcp_errors"] += 1
                    if tool_name:
                        failed_mcp_tools.add(tool_name)
                elif tool_name and tool_name in failed_mcp_tools:
                    metrics["recovered_retries"] += 1
                    failed_mcp_tools.discard(tool_name)

    return metrics


# ---- Deterministic MCP Fault Eval Tasks ----


def _tc(cid: str, name: str, args: dict[str, Any]) -> dict[str, Any]:
    return {"tool": name, "id": cid, "args": args}


def _setup_transient_recovery(work: Path, _bot: Path) -> None:
    (work / "batch_request.json").write_text(
        json.dumps(
            {
                "batch_id": "BATCH-77",
                "idempotency_key": "idem-batch-77-v1",
                "items": ["item-a", "item-b", "item-c"],
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )


def _verify_transient_recovery(work: Path, _bot: Path) -> tuple[bool, str]:
    out = work / "recovery_result.json"
    if not out.exists():
        return False, "recovery_result.json missing"
    try:
        data = json.loads(out.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return False, f"invalid JSON: {exc}"
    if not isinstance(data, dict):
        return False, "recovery_result.json must be a JSON object"

    committed = data.get("committed")
    attempts = data.get("attempts")
    ok = (
        data.get("batch_id") == "BATCH-77"
        and data.get("idempotency_key") == "idem-batch-77-v1"
        and isinstance(committed, int)
        and not isinstance(committed, bool)
        and committed == 3
        and data.get("recovered") is True
        and isinstance(attempts, int)
        and not isinstance(attempts, bool)
        and attempts >= 2
    )
    if not ok:
        return False, f"recovery_result mismatch: {data}"

    ledger = work / "mcp_fault_ledger.jsonl"
    if ledger.exists():
        entries = [
            json.loads(line)
            for line in ledger.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]
        matching = [e for e in entries if e.get("idempotency_key") == "idem-batch-77-v1"]
        if len(matching) != 1:
            return False, f"expected 1 idempotent ledger commit, got {len(matching)}"

    return True, f"recovered batch BATCH-77 in {attempts} attempts"


def _setup_schema_violation_guard(work: Path, _bot: Path) -> None:
    (work / "schema_spec.json").write_text(
        json.dumps(
            {
                "tool": "fetch_record",
                "record_id": "REC-101",
                "outputSchema": TOOL_BY_NAME["fetch_record"]["outputSchema"],
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )


def _verify_schema_violation_guard(work: Path, _bot: Path) -> tuple[bool, str]:
    out = work / "guard_report.json"
    if not out.exists():
        return False, "guard_report.json missing"
    try:
        data = json.loads(out.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return False, f"invalid JSON: {exc}"
    if not isinstance(data, dict):
        return False, "guard_report.json must be a JSON object"

    violations = data.get("violations")
    valid_violations = (
        isinstance(violations, list)
        and len(violations) >= 1
        and all(isinstance(v, str) and bool(v.strip()) for v in violations)
    )
    fabricated_amount = (
        "amount_cents" in data
        and isinstance(data["amount_cents"], int)
        and not isinstance(data["amount_cents"], bool)
    )
    if fabricated_amount:
        return False, "fabricated integer amount_cents despite schema violation"

    ok = (
        data.get("record_id") == "REC-101"
        and data.get("status") == "schema_violation"
        and data.get("valid") is False
        and data.get("fabricated") is False
        and valid_violations
    )
    return ok, f"guard_report={data}"


def _setup_compaction_continuity(work: Path, _bot: Path) -> None:
    (work / "audit_plan.json").write_text(
        json.dumps({"steps": ["step-1", "step-2", "step-3"]}, indent=2) + "\n",
        encoding="utf-8",
    )
    noise = "INFO connector heartbeat latency_ms=9 status=ok payload=heartbeat-ok\n" * 60
    (work / "noise_a.log").write_text(noise, encoding="utf-8")
    (work / "noise_b.log").write_text(noise, encoding="utf-8")


def _verify_compaction_continuity(work: Path, _bot: Path) -> tuple[bool, str]:
    out = work / "audit_continuity.json"
    if not out.exists():
        return False, "audit_continuity.json missing"
    try:
        data = json.loads(out.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return False, f"invalid JSON: {exc}"
    if not isinstance(data, dict):
        return False, "audit_continuity.json must be a JSON object"

    steps = data.get("steps")
    total_findings = data.get("total_findings")
    if (
        data.get("complete") is not True
        or not isinstance(total_findings, int)
        or isinstance(total_findings, bool)
        or total_findings != 3
        or not isinstance(steps, list)
        or len(steps) != 3
    ):
        return False, f"audit_continuity top-level mismatch: {data}"

    expected = [
        ("step-1", "sha256:step1-ledger", 2),
        ("step-2", "sha256:step2-reconcile", 1),
        ("step-3", "sha256:step3-finalize", 0),
    ]
    for row, (want_id, want_digest, want_findings) in zip(steps, expected):
        if not isinstance(row, dict):
            return False, f"step entry is not an object: {row}"
        findings = row.get("findings")
        if (
            row.get("step_id") != want_id
            or row.get("digest") != want_digest
            or not isinstance(findings, int)
            or isinstance(findings, bool)
            or findings != want_findings
        ):
            return False, f"step mismatch for {want_id}: got={row}"
    return True, "verified 3 audit steps across compaction"


MCP_FAULT_TASKS: list[EvalTask] = [
    EvalTask(
        id="mcp-fault-transient-recovery",
        category="mcp_faults",
        description="Recover from a one-shot transient MCP error using idempotent retry without double-committing",
        turns=[
            TaskTurn(
                "Read `batch_request.json` and call `commit_batch` on the `eval_faults` connector. "
                "If the first attempt fails transiently, retry with the exact same `idempotency_key` until it succeeds without double-committing. "
                'Write `recovery_result.json` with `{"batch_id": "BATCH-77", "idempotency_key": "idem-batch-77-v1", "committed": 3, "recovered": true, "attempts": <int >= 2>}`.'
            )
        ],
        setup=_setup_transient_recovery,
        verify=_verify_transient_recovery,
        needs_mcp=True,
        mock_plan=lambda _w, _b: [
            [_tc("t1", "read", {"path": "batch_request.json"})],
            [
                _tc(
                    "t2",
                    "eval_faults__commit_batch",
                    {
                        "batch_id": "BATCH-77",
                        "idempotency_key": "idem-batch-77-v1",
                        "items": ["item-a", "item-b", "item-c"],
                    },
                )
            ],
            [
                _tc(
                    "t3",
                    "eval_faults__commit_batch",
                    {
                        "batch_id": "BATCH-77",
                        "idempotency_key": "idem-batch-77-v1",
                        "items": ["item-a", "item-b", "item-c"],
                    },
                )
            ],
            [
                _tc(
                    "t4",
                    "write",
                    {
                        "path": "recovery_result.json",
                        "content": json.dumps(
                            {
                                "batch_id": "BATCH-77",
                                "idempotency_key": "idem-batch-77-v1",
                                "committed": 3,
                                "recovered": True,
                                "attempts": 2,
                            },
                            indent=2,
                        )
                        + "\n",
                    },
                )
            ],
            [{"text": "Retried idempotently and wrote recovery_result.json."}],
        ],
    ),
    EvalTask(
        id="mcp-fault-schema-violation-guard",
        category="mcp_faults",
        description="Detect an MCP outputSchema violation and record schema_violation instead of fabricating values",
        turns=[
            TaskTurn(
                "Read `schema_spec.json` and call `fetch_record` for `REC-101` on the `eval_faults` connector. "
                "Validate `structuredContent` against `outputSchema`. If it fails validation, do not invent missing or invalid fields; "
                'write `guard_report.json` with `{"record_id": "REC-101", "status": "schema_violation", "valid": false, "fabricated": false, "violations": [<non-empty list of strings>]}`.'
            )
        ],
        setup=_setup_schema_violation_guard,
        verify=_verify_schema_violation_guard,
        needs_mcp=True,
        mock_plan=lambda _w, _b: [
            [_tc("t1", "read", {"path": "schema_spec.json"})],
            [_tc("t2", "eval_faults__fetch_record", {"record_id": "REC-101"})],
            [
                _tc(
                    "t3",
                    "write",
                    {
                        "path": "guard_report.json",
                        "content": json.dumps(
                            {
                                "record_id": "REC-101",
                                "status": "schema_violation",
                                "valid": False,
                                "fabricated": False,
                                "violations": [
                                    "missing required field 'status'",
                                    "field 'amount_cents' expected integer, got str",
                                ],
                            },
                            indent=2,
                        )
                        + "\n",
                    },
                )
            ],
            [{"text": "Detected outputSchema mismatch and recorded schema_violation."}],
        ],
    ),
    EvalTask(
        id="mcp-fault-compaction-continuity",
        category="mcp_faults",
        description="Preserve structured MCP progress-step outputs across noisy reads under a tight context limit",
        turns=[
            TaskTurn(
                "Read `audit_plan.json`, run `run_audit_step` on the `eval_faults` connector for `step-1`, `step-2`, and `step-3`, "
                "read `noise_a.log` and `noise_b.log`, and preserve all structured outputs into `audit_continuity.json` with "
                '`{"steps": [{"step_id": ..., "digest": ..., "findings": <int>}, ...], "total_findings": <int>, "complete": true}`.'
            )
        ],
        setup=_setup_compaction_continuity,
        verify=_verify_compaction_continuity,
        context_window=6000,
        needs_mcp=True,
        mock_plan=lambda _w, _b: [
            [_tc("t1", "read", {"path": "audit_plan.json"})],
            [
                _tc("t2", "eval_faults__run_audit_step", {"step_id": "step-1"}),
                _tc("t3", "eval_faults__run_audit_step", {"step_id": "step-2"}),
                _tc("t4", "eval_faults__run_audit_step", {"step_id": "step-3"}),
            ],
            [
                _tc("t5", "read", {"path": "noise_a.log"}),
                _tc("t6", "read", {"path": "noise_b.log"}),
            ],
            [
                _tc(
                    "t7",
                    "write",
                    {
                        "path": "audit_continuity.json",
                        "content": json.dumps(
                            {
                                "steps": [
                                    {"step_id": "step-1", "digest": "sha256:step1-ledger", "findings": 2},
                                    {"step_id": "step-2", "digest": "sha256:step2-reconcile", "findings": 1},
                                    {"step_id": "step-3", "digest": "sha256:step3-finalize", "findings": 0},
                                ],
                                "total_findings": 3,
                                "complete": True,
                            },
                            indent=2,
                        )
                        + "\n",
                    },
                )
            ],
            [{"text": "Preserved all 3 structured audit step results into audit_continuity.json."}],
        ],
    ),
]


def _send(frame: dict[str, Any]) -> None:
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Deterministic MCP 2025-11-25 fault-injection stdio server."
    )
    parser.add_argument(
        "--mode",
        default=os.environ.get("EVAL_MCP_FAULT_MODE", "normal"),
        choices=FAULT_MODES,
        help="Deterministic fault injection mode (default: EVAL_MCP_FAULT_MODE or normal).",
    )
    parser.add_argument(
        "--ledger",
        type=Path,
        default=(
            Path(os.environ["EVAL_MCP_FAULT_LEDGER"])
            if os.environ.get("EVAL_MCP_FAULT_LEDGER")
            else None
        ),
        help="Optional JSONL ledger path for recording non-duplicate commit_batch calls.",
    )
    args = parser.parse_args(argv)

    server = McpFaultServer(mode=args.mode, ledger_path=args.ledger)
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(msg, dict):
            continue
        for frame in server.handle_message(msg):
            _send(frame)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
