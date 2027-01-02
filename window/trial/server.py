#!/usr/bin/env python3
"""The model server, the Telegram and the Messages history of a trial (window/trial.sh), made up, for
this Mac only.

    server.py <folder>     serves on the port in <folder>/port, or on a free one it writes there

The model repeats the prompt. A line of the prompt that starts with one of these words does more:

    tool <name> <json>     calls that tool; several lines are called one after the other, and the
                           reply is what the last one said
    slow <seconds>         the reply takes that long
    error <status>         the server answers with that HTTP status
    tokens <number>        the reply says it used that many tokens of input

A prompt that asks for a brief card (the Morning Brief recipe) gets one, with a reply to approve.
What the model was asked is in model.log.

Telegram takes any token of the form 1:word. Writing to the bot and pressing its buttons:

    curl -d 'hello' 'http://127.0.0.1:<port>/say?chat=7'
    curl -d '<callback_data>' 'http://127.0.0.1:<port>/press?chat=7'

What the bot sent, its buttons with their callback_data too, is in telegram.log.

The Messages history, which Bate Helper reads, is stand-ins/messages.db.
"""

import errno
import json
import re
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

FOLDER = Path(sys.argv[1])
CHANGED = threading.Condition()
UPDATES = []
# Ids go on growing over a restart: the service asks for what comes after the last one it had.
NEXT_ID = [int(time.time())]


def write_down(name, value):
    with CHANGED, open(FOLDER / name, "a", encoding="utf-8") as log:
        log.write(json.dumps(value, ensure_ascii=False) + "\n")


def text_of(content):
    if isinstance(content, str):
        return content
    return "\n".join(part.get("text", "") for part in content or [])


def brief_calls(tools):
    """What a brief takes: reading Calendar and Mail, then the card with one reply to approve."""

    def app(name, args):
        return (name, args) if name in tools else ("apple", {"tool": name, "args": args})

    reply = {
        "action": "draft",
        "id": "101",
        "to": "ada@example.com",
        "subject": "Re: Lunch on Friday?",
        "body": "Yes, 12:30 on Friday works. See you there!",
    }
    card = {
        "title": "Morning Brief",
        "summary": "Two events today. Ada asks about lunch on Friday; Ben's draft waits.",
        "actions": [
            {
                "id": "reply-ada",
                "label": "Draft a reply to Ada",
                "preview": reply["body"],
                "tool": "apple",
                "arguments": {"tool": "mail", "args": reply},
                "editableFields": ["body"],
                "risk": "low",
            }
        ],
    }
    return [
        app("calendar", {"action": "list"}),
        app("mail", {"action": "search"}),
        app("mail", {"action": "read", "id": "101"}),
        ("emit_brief_card", card),
    ]


def answer_of(body):
    """What the model does next: a tool to call, or a text; and how the reply is given."""
    messages = body["messages"]
    asked = max(i for i, m in enumerate(messages) if m["role"] == "user")
    prompt, after = text_of(messages[asked]["content"]), messages[asked + 1 :]
    told = {"slow": 0.0, "error": 0, "tokens": len(json.dumps(messages)) // 4}
    for word, number in re.findall(r"^(slow|error|tokens) (\d+)\s*$", prompt, re.MULTILINE):
        told[word] = int(number)
    tools = {t["function"]["name"] for t in body.get("tools", [])}
    calls = []
    for name, args in re.findall(r"^tool (\S+)[ \t]*(.*)$", prompt, re.MULTILINE):
        try:
            calls.append((name, json.loads(args or "{}")))
        except ValueError as e:
            return None, f"The arguments of `{name}` are not JSON: {e}", told
    if not calls and "emit_brief_card" in prompt and "emit_brief_card" in tools:
        calls = brief_calls(tools)
    done = sum(len(m.get("tool_calls") or []) for m in after if m["role"] == "assistant")
    if done < len(calls):
        return calls[done], "", told
    if calls:
        said = [text_of(m["content"]) for m in after if m["role"] == "tool"]
        return None, f"The tool said:\n\n{said[-1][:4000] if said else ''}", told
    if "You check another assistant" in text_of(messages[0]["content"]):
        return None, "OK", told
    return None, f"You said: {prompt}", told


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def give(self, value, status=200):
        data = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_any(self):
        url = urlsplit(self.path)
        query = {k: v[0] for k, v in parse_qs(url.query).items()}
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()
        if url.path == "/v1/models":
            self.give({"data": [{"id": m, "context_length": 200_000} for m in ("trial", "trial-small")]})
        elif url.path == "/v1/chat/completions":
            self.complete(json.loads(body))
        elif url.path in ("/say", "/press"):
            self.person(url.path, int(query.get("chat", 7)), body)
        elif method := re.fullmatch(r"/bot\d+:[\w-]+/(\w+)", url.path):
            self.telegram(method[1], query, json.loads(body or "{}"))
        else:
            self.give({"ok": False, "error": {"message": "the trial has no such address"}}, 404)

    do_GET = do_POST = handle_any

    def complete(self, body):
        write_down("model.log", body)
        call, text, told = answer_of(body)
        if told["error"]:
            message = f"the prompt asked for the error {told['error']}"
            return self.give({"error": {"message": message}}, told["error"])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def send(value):
            self.wfile.write(f"data: {json.dumps(value)}\n\n".encode())

        def delta(value, finish=None):
            send({"choices": [{"index": 0, "delta": value, "finish_reason": finish}]})

        pieces = re.findall(r"\s*\S+\s*", text)
        pause = max(told["slow"] / max(len(pieces), 1), 0.02)
        if told["slow"] and call:
            time.sleep(told["slow"])
        for piece in pieces:
            time.sleep(pause)
            delta({"content": piece})
        if call:
            function = {"name": call[0], "arguments": json.dumps(call[1])}
            made = {"index": 0, "id": f"call_{time.time_ns()}", "type": "function", "function": function}
            delta({"tool_calls": [made]})
        delta({}, "tool_calls" if call else "stop")
        send({"choices": [], "usage": {"prompt_tokens": told["tokens"], "completion_tokens": len(pieces) + 1}})
        self.wfile.write(b"data: [DONE]\n\n")

    def person(self, path, chat, text):
        with CHANGED:
            NEXT_ID[0] += 1
            number = NEXT_ID[0]
            message = {
                "message_id": number,
                "date": int(time.time()),
                "chat": {"id": chat, "type": "private"},
                "from": {"id": chat, "is_bot": False, "first_name": f"Person {chat}"},
            }
            if path == "/say":
                update = {"message": message | {"text": text}}
            else:
                press = {"id": str(number), "from": message["from"], "message": message, "data": text}
                update = {"callback_query": press}
            UPDATES.append({"update_id": number} | update)
            CHANGED.notify_all()
        self.give({"ok": True})

    def telegram(self, method, query, body):
        result = True
        if method == "getUpdates":
            offset = int(query.get("offset", 0))

            def waiting():
                return [u for u in UPDATES if u["update_id"] >= offset]

            with CHANGED:
                CHANGED.wait_for(waiting, timeout=float(query.get("timeout", 0)))
                result = UPDATES[:] = waiting()
                result = result[: int(query.get("limit", 100))]
        elif method == "getMe":
            result = {"id": 1, "is_bot": True, "first_name": "Trial", "username": "trial_bot"}
        elif method == "sendMessage":
            write_down("telegram.log", body)
            result = {"message_id": time.time_ns() // 1_000_000}
        self.give({"ok": True, "result": result})


def make_messages():
    """The history as macOS keeps it, of the tables and columns that Bate reads."""
    path = FOLDER / "stand-ins" / "messages.db"
    if path.exists():
        return
    made = path.with_suffix(".new")
    made.unlink(missing_ok=True)
    history = sqlite3.connect(made)
    history.executescript("""
        CREATE TABLE handle (id TEXT);
        CREATE TABLE chat (chat_identifier TEXT, display_name TEXT);
        CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER);
        CREATE TABLE message (date INTEGER, is_from_me INTEGER, handle_id INTEGER, text TEXT, attributedBody BLOB);
        INSERT INTO handle VALUES ('ada@example.com'), ('+15550100');
        INSERT INTO chat VALUES ('ada@example.com', ''), ('+15550100', '');
    """)
    said = [
        (90, 0, 1, "Are you coming on Friday?"),
        (80, 1, 1, "Yes, see you at 12:30"),
        (30, 0, 2, "The parcel is at the door"),
    ]
    for number, (minutes, mine, who, text) in enumerate(said, 1):
        # Nanoseconds since 2001.
        date = (int(time.time()) - minutes * 60 - 978_307_200) * 1_000_000_000
        history.execute("INSERT INTO message VALUES (?, ?, ?, ?, NULL)", (date, mine, who, text))
        history.execute("INSERT INTO chat_message_join VALUES (?, ?)", (who, number))
    history.commit()
    history.close()
    made.rename(path)


def main():
    make_messages()
    kept = FOLDER / "port"
    port = int(kept.read_text()) if kept.exists() else 0
    try:
        server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    except OSError as error:
        if error.errno != errno.EADDRINUSE:
            raise
        # Another program has it now; `trial.sh` starts the service anew with the new address.
        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    kept.write_text(str(server.server_address[1]))
    server.serve_forever()


main()
