#!/usr/bin/env python3
"""Minimal stdio MCP server for Bate agentcore evals (JSON-RPC 2.0, newline-delimited)."""

import json
import os
import sys
from pathlib import Path

ORDERS = {
    "ORD-42": {
        "order_id": "ORD-42",
        "customer": "Maya Lin",
        "subtotal_cents": 8500,
        "damaged_items_cents": 2350,
        "status": "delivered",
    },
    "ORD-99": {
        "order_id": "ORD-99",
        "customer": "Samira Patel",
        "subtotal_cents": 4000,
        "damaged_items_cents": 0,
        "status": "delivered",
    },
}

TOOLS = [
    {
        "name": "lookup_order",
        "description": "Look up an order record by order_id.",
        "inputSchema": {
            "type": "object",
            "properties": {"order_id": {"type": "string"}},
            "required": ["order_id"],
        },
        "annotations": {"readOnlyHint": True},
    },
    {
        "name": "apply_credit",
        "description": "Issue a store credit (in cents) for an order_id and log the reason.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "order_id": {"type": "string"},
                "amount_cents": {"type": "integer"},
                "reason": {"type": "string"},
            },
            "required": ["order_id", "amount_cents", "reason"],
        },
    },
]


def send(obj: dict) -> None:
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def _tool_error(req_id: object, text: str) -> dict:
    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "result": {
            "content": [{"type": "text", "text": text}],
            "isError": True,
        },
    }


def _rpc_error(req_id: object, code: int, message: str) -> dict:
    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "error": {"code": code, "message": message},
    }


def handle_line(raw: str, ledger: Path) -> dict | None:
    """Process one JSON-RPC 2.0 line and return a response dict, or None for notifications."""
    raw = raw.strip()
    if not raw:
        return None
    try:
        msg = json.loads(raw)
    except json.JSONDecodeError:
        return _rpc_error(None, -32700, "Parse error")
    if not isinstance(msg, dict):
        return _rpc_error(None, -32600, "Invalid Request")

    has_id = "id" in msg
    req_id = msg.get("id")
    method = msg.get("method")
    if not isinstance(method, str):
        return _rpc_error(req_id, -32600, "Invalid Request") if has_id else None

    if not has_id:
        return None

    raw_params = msg.get("params")
    if raw_params is None:
        params: dict = {}
    elif isinstance(raw_params, dict):
        params = raw_params
    else:
        return _rpc_error(req_id, -32602, "Invalid params: expected object")

    if method == "initialize":
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "eval-store", "version": "1.0.0"},
            },
        }
    if method == "tools/list":
        return {"jsonrpc": "2.0", "id": req_id, "result": {"tools": TOOLS}}
    if method == "tools/call":
        name = params.get("name")
        if not isinstance(name, str) or not name:
            return _rpc_error(req_id, -32602, "Invalid params: missing tool name")
        raw_args = params.get("arguments")
        if raw_args is None:
            args: dict = {}
        elif isinstance(raw_args, dict):
            args = raw_args
        else:
            return _rpc_error(req_id, -32602, "Invalid params: arguments must be an object")

        if name == "lookup_order":
            order_id = args.get("order_id")
            if not isinstance(order_id, str):
                return _tool_error(req_id, "order_id must be a string")
            order = ORDERS.get(order_id)
            if not order:
                return _tool_error(req_id, "order not found")
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [{"type": "text", "text": json.dumps(order)}],
                },
            }
        if name == "apply_credit":
            order_id = args.get("order_id")
            if not isinstance(order_id, str) or not order_id:
                return _tool_error(req_id, "order_id must be a non-empty string")
            amount_cents = args.get("amount_cents")
            if isinstance(amount_cents, bool) or not isinstance(amount_cents, int):
                return _tool_error(req_id, "amount_cents must be an integer")
            reason = args.get("reason", "")
            if not isinstance(reason, str):
                return _tool_error(req_id, "reason must be a string")
            record = {
                "order_id": order_id,
                "amount_cents": amount_cents,
                "reason": reason,
            }
            ledger.parent.mkdir(parents=True, exist_ok=True)
            with ledger.open("a", encoding="utf-8") as f:
                f.write(json.dumps(record) + "\n")
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [
                        {
                            "type": "text",
                            "text": f"Credit of {record['amount_cents']} cents applied to {record['order_id']}.",
                        }
                    ]
                },
            }
        return _rpc_error(req_id, -32601, f"unknown tool {name}")

    return _rpc_error(req_id, -32601, f"unknown method {method}")


def main() -> None:
    ledger = Path(os.environ.get("EVAL_MCP_LEDGER", "mcp_credits.jsonl"))
    for raw in sys.stdin:
        resp = handle_line(raw, ledger)
        if resp is not None:
            send(resp)


if __name__ == "__main__":
    main()
