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


def main() -> None:
    ledger = Path(os.environ.get("EVAL_MCP_LEDGER", "mcp_credits.jsonl"))
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        try:
            msg = json.loads(raw)
        except json.JSONDecodeError:
            continue
        req_id = msg.get("id")
        method = msg.get("method", "")
        params = msg.get("params") or {}

        if method == "initialize":
            send(
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": "2024-11-05",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "eval-store", "version": "1.0.0"},
                    },
                }
            )
        elif method == "notifications/initialized":
            continue
        elif method == "tools/list":
            send({"jsonrpc": "2.0", "id": req_id, "result": {"tools": TOOLS}})
        elif method == "tools/call":
            name = params.get("name")
            args = params.get("arguments") or {}
            if name == "lookup_order":
                order = ORDERS.get(args.get("order_id", ""))
                if not order:
                    send(
                        {
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "content": [{"type": "text", "text": "order not found"}],
                                "isError": True,
                            },
                        }
                    )
                else:
                    send(
                        {
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "content": [{"type": "text", "text": json.dumps(order)}]
                            },
                        }
                    )
            elif name == "apply_credit":
                record = {
                    "order_id": args.get("order_id"),
                    "amount_cents": int(args.get("amount_cents", 0)),
                    "reason": str(args.get("reason", "")),
                }
                ledger.parent.mkdir(parents=True, exist_ok=True)
                with ledger.open("a", encoding="utf-8") as f:
                    f.write(json.dumps(record) + "\n")
                send(
                    {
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
                )
            else:
                send(
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {"code": -32601, "message": f"unknown tool {name}"},
                    }
                )
        elif req_id is not None:
            send(
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {"code": -32601, "message": f"unknown method {method}"},
                }
            )


if __name__ == "__main__":
    main()
