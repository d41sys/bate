import { readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import assert from "node:assert/strict";
import { checkFields, checkValue } from "./check.ts";
import { add, aim, build, canApproveChord, changedFiles, checkText, dayStarts, describe, fold, fullness, fullnessText, effortToSend, given, goesOn, isLong, mergeOpenQuestions, planSteps, upsertQuestion, carriedCard, caused, hitBy, lastOnlyRead, lastOwn, queuedWords, type Carried, type Entry, type Part, type Question } from "./chat.ts";

test("a transcript becomes the chat the user reads", () => {
  const entries: Entry[] = [
    { type: "session", session: "s1" },
    { type: "prompt", nonce: "n1", text: "hi" },
    { type: "turn_start", nonce: "n1" },
    { type: "thinking", delta: "let me " },
    { type: "thinking", delta: "look" },
    { type: "tool_start", call: "c1", tool: "read", args: { path: "a.txt" } },
    { type: "tool_start", call: "c2", tool: "run", args: { command: "ls" } },
    { type: "tool_end", call: "c1", output: "A", isError: false },
    { type: "text", delta: "Hel" },
    { type: "text", delta: "lo" },
    { type: "turn_end", reason: "done" },
    { type: "prompt", nonce: "n2", text: "again" },
    { type: "text", delta: "par" },
    { type: "turn_end", reason: "error", error: "the engine stopped" },
  ];
  const rows = entries.map((entry, i) => ({ seq: i + 1, entry }));
  const chat = build(rows);
  // Live, one entry at a time, it comes out the same.
  assert.deepEqual(rows.reduce(add, []), chat);
  assert.deepEqual(chat, [
    { id: 2, kind: "user", text: "hi", nonce: "n1" },
    { id: 4, kind: "thinking", text: "let me look" },
    { id: 6, kind: "tool", call: "c1", tool: "read", args: { path: "a.txt" }, output: "A", isError: false },
    { id: 7, kind: "tool", call: "c2", tool: "run", args: { command: "ls" } },
    { id: 9, kind: "reply", text: "Hello" },
    { id: 12, kind: "user", text: "again", nonce: "n2" },
    { id: 13, kind: "reply", text: "par" },
    { id: 14, kind: "ended", reason: "error", error: "the engine stopped" },
  ]);
});

test("a write that kept the earlier file offers Undo, and an undone entry marks only its own call", () => {
  const entries: Entry[] = [
    { type: "tool_start", call: "c1", tool: "write", args: { path: "a.txt" } },
    { type: "tool_end", call: "c1", output: "wrote", isError: false, undo: "k1" },
    { type: "tool_start", call: "c2", tool: "write", args: { path: "b.txt" } },
    { type: "tool_end", call: "c2", output: "wrote", isError: false, undo: "k2" },
    { type: "tool_start", call: "c3", tool: "write", args: { path: "big.txt" } },
    { type: "tool_end", call: "c3", output: "wrote", isError: false },
    { type: "undone", undo: "k2" },
  ];
  const rows = entries.map((entry, i) => ({ seq: i + 1, entry }));
  const calls = build(rows).flatMap((i) => (i.kind === "tool" ? [[i.undo, i.undone]] : []));
  // The same live, one entry at a time, and after a reload that brings every entry at once.
  assert.deepEqual(rows.reduce(add, []), build(rows));
  assert.deepEqual(calls, [["k1", undefined], ["k2", true], [undefined, undefined]]);
});

test("a fork keeps what came after, for reading only", () => {
  const entries: Entry[] = [
    { type: "prompt", nonce: "n1", text: "one" },
    { type: "text", delta: "1" },
    { type: "prompt", nonce: "n2", text: "two" },
    { type: "text", delta: "2" },
    { type: "prompt", nonce: "n3", text: "three" },
    { type: "fork", nonce: "n2" },
    { type: "prompt", nonce: "n4", text: "two, again" },
  ];
  const rows = entries.map((entry, i) => ({ seq: i + 1, entry }));
  const chat = build(rows);
  assert.deepEqual(rows.reduce(add, []), chat);
  assert.deepEqual(chat, [
    { id: 1, kind: "user", text: "one", nonce: "n1" },
    { id: 2, kind: "reply", text: "1" },
    { id: 3, kind: "user", text: "two", nonce: "n2", past: true },
    { id: 4, kind: "reply", text: "2" },
    { id: 5, kind: "user", text: "three", nonce: "n3", past: true },
    { id: 6, kind: "forked" },
    { id: 7, kind: "user", text: "two, again", nonce: "n4" },
  ]);
});

test("a turn shows one plan, the newest, and a sub-agent's beside it", () => {
  const plan = (call: string, status: string): Entry => ({
    type: "tool_start", call, tool: "plan", args: { steps: [{ step: "Fix it", status }] },
  });
  const entries: Entry[] = [
    { type: "prompt", nonce: "n1", text: "fix it" },
    plan("c1", "pending"),
    { type: "tool_end", call: "c1", output: "Plan updated.", isError: false },
    plan("agent1/s1", "in_progress"),
    plan("c2", "done"),
    { type: "prompt", nonce: "n2", text: "and again" },
    plan("c3", "pending"),
  ];
  const rows = entries.map((entry, i) => ({ seq: i + 1, entry }));
  const chat = build(rows);
  assert.deepEqual(rows.reduce(add, []), chat);
  assert.deepEqual(chat.map((item) => (item.kind === "tool" ? item.call : item.kind)), [
    "user", "agent1/s1", "c2", "user", "c3",
  ]);
});

test("only a well-formed plan is shown as a checklist", () => {
  const steps = [{ step: "Fix it", status: "done" }];
  assert.deepEqual(planSteps({ steps }), steps);
  for (const args of [null, {}, { steps: [] }, { steps: "Fix it" }, { steps: [{ step: "Fix it", status: "started" }] }, { steps: [null] }])
    assert.equal(planSteps(args), undefined);
});

test("a steer stays in the chat where the bot took it and splits the reply around it", () => {
  const entries: Entry[] = [
    { type: "prompt", nonce: "n1", text: "go" },
    { type: "text", delta: "Walking." },
    { type: "steered", text: "go left" },
    { type: "text", delta: "Left." },
    { type: "turn_end", reason: "done" },
  ];
  const rows = entries.map((entry, i) => ({ seq: i + 1, entry }));
  assert.deepEqual(build(rows), [
    { id: 1, kind: "user", text: "go", nonce: "n1" },
    { id: 2, kind: "reply", text: "Walking." },
    { id: 3, kind: "steered", text: "go left" },
    { id: 4, kind: "reply", text: "Left." },
  ]);
  assert.deepEqual(rows.reduce(add, []), build(rows));
});

test("a check that found something is its own line between the first answer and the second, not the bot's text", () => {
  const entries: Entry[] = [
    { type: "prompt", nonce: "n1", text: "go" },
    { type: "text", delta: "First." },
    { type: "checked", result: "failed", note: "A file was not read.", by: "m-check" },
    { type: "text", delta: "Second." },
    { type: "checked", result: "passed", note: "", by: "Reviewer" },
    { type: "turn_end", reason: "done" },
  ];
  const rows = entries.map((entry, i) => ({ seq: i + 1, entry }));
  assert.deepEqual(build(rows), [
    { id: 1, kind: "user", text: "go", nonce: "n1" },
    { id: 2, kind: "reply", text: "First." },
    { id: 3, kind: "checked", result: "failed", note: "A file was not read.", by: "m-check" },
    { id: 4, kind: "reply", text: "Second." },
    { id: 5, kind: "checked", result: "passed", note: "", by: "Reviewer" },
  ]);
  assert.deepEqual(rows.reduce(add, []), build(rows));
});

test("each result of a check says plainly what happened", () => {
  assert.equal(checkText("passed", ""), "Checked: nothing to fix.");
  assert.equal(checkText("failed", "No test ran."), "Checked: something to fix. No test ran. The bot is working on it.");
  assert.match(checkText("not_passed", "Still wrong."), /did not pass.*Still wrong\./);
  assert.equal(checkText("not_checked", "the model server answered 401"), "Not checked: the model server answered 401");
});

test("a check says who made it: the model or the bot", () => {
  assert.equal(checkText("passed", "", "Reviewer"), "Checked by Reviewer: nothing to fix.");
  assert.match(checkText("failed", "No test ran.", "m-check"), /^Checked by m-check: something to fix\./);
});

test("the check select holds what the bot has and sends it back whole", () => {
  assert.equal(checkValue({ check: "off", checkModel: "", checkBot: "" }), "off");
  assert.equal(checkValue({ check: "model", checkModel: "gpt:x", checkBot: "" }), "model:gpt:x");
  assert.deepEqual(checkFields("model:gpt:x"), { check: "model", checkModel: "gpt:x" });
  assert.deepEqual(checkFields(checkValue({ check: "bot", checkModel: "", checkBot: "ab12" })), { check: "bot", checkBot: "ab12" });
  assert.deepEqual(checkFields("own"), { check: "own" });
});

test("a retry and a turn that hit its step limit each get a line", () => {
  const entries: Entry[] = [
    { type: "prompt", nonce: "n1", text: "go" },
    { type: "retry", attempt: 1, of: 5, waitMs: 2000, error: "the model server answered 503" },
    { type: "text", delta: "ok" },
    { type: "turn_end", reason: "limit", error: "stopped after 100 tool rounds" },
  ];
  const chat = build(entries.map((entry, i) => ({ seq: i + 1, entry })));
  assert.deepEqual(chat.slice(1), [
    { id: 2, kind: "retrying", attempt: 1, of: 5, waitMs: 2000, error: "the model server answered 503" },
    { id: 3, kind: "reply", text: "ok" },
    { id: 4, kind: "ended", reason: "limit", error: "stopped after 100 tool rounds" },
  ]);
});

test("a run that only read is not gone on with after an interruption", () => {
  const end = (mode: "act" | "plan" | "read_only") => build([{ seq: 1, entry: { type: "turn_end", reason: "error", error: "x", interrupted: { mode } } }])[0];
  assert.deepEqual((["act", "plan", "read_only"] as const).map((mode) => {
    const item = end(mode);
    return item.kind === "ended" && goesOn(item.interrupted);
  }), [true, true, false]);
});

test("a fallback switch gets its own line in the conversation", () => {
  const entries: Entry[] = [
    { type: "prompt", nonce: "n1", text: "go" },
    { type: "fallback", from: "primary", to: "backup", error: "the model server answered 503" },
    { type: "text", delta: "ok" },
    { type: "turn_end", reason: "done" },
  ];
  const chat = build(entries.map((entry, i) => ({ seq: i + 1, entry })));
  assert.deepEqual(chat.slice(1), [
    { id: 2, kind: "fallback", from: "primary", to: "backup", error: "the model server answered 503" },
    { id: 3, kind: "reply", text: "ok" },
  ]);
});

const call = (n: number, tool: string, args: unknown, output?: string, isError = false): Entry[] => [
  { type: "tool_start", call: `c${n}`, tool, args },
  ...(output === undefined ? [] : [{ type: "tool_end", call: `c${n}`, output, isError } as Entry]),
];
const chatOf = (entries: Entry[]) => build(entries.map((entry, i) => ({ seq: i + 1, entry })));

test("calls that follow each other, and the thinking among them, fold into one run", () => {
  const shown = fold(chatOf([
    { type: "prompt", nonce: "n1", text: "go" },
    { type: "thinking", delta: "look first" },
    ...call(1, "run", { command: "ls" }, "a"),
    ...call(2, "run", { command: "pwd" }, "/"),
    ...call(3, "read", { path: "a.txt" }, "A"),
    { type: "text", delta: "Done." },
    ...call(4, "run", { command: "ls" }, "a"),
  ]));
  assert.deepEqual(shown.map((s) => s.kind), ["user", "run", "reply", "run"]);
  const run = shown[1];
  assert.ok(run.kind === "run");
  // The run is named by its first part, so it keeps its id while it grows.
  assert.equal(run.id, 2);
  assert.deepEqual(run.parts.map((p) => p.kind), ["thinking", "tool", "tool", "tool"]);
});

test("a plan is a checklist of its own and ends the run before it", () => {
  const plan = { steps: [{ step: "look", status: "in_progress" }] };
  const shown = fold(chatOf([...call(1, "run", { command: "ls" }, "a"), ...call(2, "plan", plan, "Plan updated."), ...call(3, "run", { command: "ls" }, "a")]));
  assert.deepEqual(shown.map((s) => s.kind), ["run", "plan", "run"]);
  // A plan that is not one is a call like any other.
  assert.deepEqual(fold(chatOf(call(1, "plan", { steps: [] }, "no", true))).map((s) => s.kind), ["run"]);
});

const parts = (entries: Entry[]) => fold(chatOf(entries)).flatMap((s) => (s.kind === "run" ? s.parts : [])) as Part[];

test("a run says what happened in the person's words", () => {
  const done = parts([
    ...call(1, "run", { command: "ls" }, "a"),
    ...call(2, "run", { command: "pwd" }, "/"),
    ...call(3, "run", { command: "id" }, "me"),
    ...call(4, "read", { path: "a.txt" }, "A"),
  ]);
  assert.deepEqual(describe(done, false), { text: "Ran 3 commands, read 1 file", running: false, failed: 0 });
  assert.equal(describe(parts([...call(1, "search", { pattern: "x" }, "y"), ...call(2, "write", { path: "a" }, "ok"), ...call(3, "edit", { path: "a" }, "ok")]), false).text, "Made 1 search, wrote 1 file, edited 1 file");
  // An installed agent's kinds, and a connector's tool, are said too.
  assert.equal(describe(parts([...call(1, "execute", {}, "a"), ...call(2, "run", {}, "b"), ...call(3, "notes__find", {}, "c"), ...call(4, "mystery", {}, "d")]), false).text, "Ran 2 commands, used 1 notes tool, used 1 tool");
});

test("tool names that collide with Object.prototype or start with __ never crash or leave blank connector names", () => {
  for (const name of ["toString", "constructor", "valueOf", "hasOwnProperty", "__proto__", "__leading"]) {
    assert.deepEqual(describe(parts(call(1, name, {}, "ok")), false), { text: "Used 1 tool", running: false, failed: 0 }, name);
  }
});

test("a run still going says so; one that is not going does not, however it ended", () => {
  const going = parts([...call(1, "run", { command: "ls" }, "a"), ...call(2, "run", { command: "sleep 9" }), ...call(3, "read", { path: "a" }, "A")]);
  assert.deepEqual(describe(going, true), { text: "Running 2 commands, read 1 file", running: true, failed: 0 });
  // The same calls in a chat whose bot stopped: no spinner for a call that will never end.
  assert.equal(describe(going, false).running, false);
  assert.equal(describe(parts([{ type: "thinking", delta: "hm" }]), true).text, "Thinking…");
  assert.equal(describe(parts([{ type: "thinking", delta: "hm" }]), false).text, "Thought");
});

test("a failed call shows as failed in the line, whether or not the run is open", () => {
  const run = parts([...call(1, "run", { command: "ls" }, "a"), ...call(2, "run", { command: "nope" }, "not found", true), ...call(3, "run", { command: "bad" }, "no", true)]);
  assert.deepEqual(describe(run, false), { text: "Ran 3 commands", running: false, failed: 2 });
});

test("a row is named by what the call acted on, not by the tool", () => {
  const first = (entries: Entry[]) => aim(parts(entries)[0] as Extract<Part, { kind: "tool" }>);
  assert.equal(first(call(1, "run", { command: "ls -la" }, "")), "ls -la");
  assert.equal(first(call(1, "read", { path: "src/a.ts" }, "")), "src/a.ts");
  assert.equal(first(call(1, "search", { pattern: "TODO", path: "src" }, "")), "TODO in src");
  assert.equal(first(call(1, "search", { pattern: "TODO" }, "")), "TODO");
  // An installed agent sends a title, the raw input and where it acted.
  assert.equal(first(call(1, "execute", { title: "List files", rawInput: { command: "ls" } }, "")), "ls");
  assert.equal(first(call(1, "read", { title: "Read a file", locations: [{ path: "/x/y.txt" }] }, "")), "/x/y.txt");
  assert.equal(first(call(1, "browser", { action: "open", url: "https://example.com" }, "")), "https://example.com");
  assert.equal(first(call(1, "mystery", null, "")), "mystery");
  // The provider's own search folds with the other calls and says what was looked for.
  assert.equal(first(call(1, "web_search", { query: "newest stable rust" }, "")), "Searched the web: newest stable rust");
  assert.equal(first(call(1, "web_search", { query: "" }, "")), "Searched the web");
  assert.equal(describe(parts([...call(1, "run", { command: "ls" }, "a"), ...call(2, "web_search", { query: "x" }, "")]), false).text, "Ran 1 command, made 1 web search");
});

test("the files a run changed are those of its write and edit calls that worked, each once", () => {
  const run = parts([
    ...call(1, "write", { path: "a.txt" }, "wrote"),
    ...call(2, "edit", { path: "a.txt" }, "edited"),
    ...call(3, "write", { path: "b.txt" }, "no", true),
    ...call(4, "write", { path: "c.txt" }),
    ...call(5, "read", { path: "d.txt" }, "D"),
    ...call(6, "run", { command: "touch e.txt" }, ""),
    ...call(7, "edit", { title: "Edit", locations: [{ path: "/x/f.txt" }] }, "ok"),
  ]);
  assert.deepEqual(changedFiles(run), ["a.txt", "/x/f.txt"]);
});

test("a call given one text shows that text; anything else is shown as JSON", () => {
  assert.equal(given({ command: "ls -la" }), "ls -la");
  assert.equal(given({ path: "a.txt", content: "x" }), '{\n  "path": "a.txt",\n  "content": "x"\n}');
  assert.equal(given({ limit: 3 }), '{\n  "limit": 3\n}');
  assert.equal(given(["ls"]), '[\n  "ls"\n]');
  assert.equal(given(null), "null");
  assert.equal(given(undefined), "");
});

test("the approval chord only fires on plain Cmd/Ctrl+Enter with no secret prompt, open modal, or active IME composition", () => {
  const chord = (over: Partial<{ key: string; metaKey: boolean; ctrlKey: boolean; altKey: boolean; shiftKey: boolean; isComposing: boolean }> = {}) => ({
    key: "Enter",
    metaKey: true,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    isComposing: false,
    ...over,
  });
  assert.equal(canApproveChord(chord(), false, false), true);
  assert.equal(canApproveChord(chord({ metaKey: false, ctrlKey: true }), false, false), true);
  assert.equal(canApproveChord(chord(), false, true), false);
  assert.equal(canApproveChord(chord(), true, false), false);
  assert.equal(canApproveChord(chord({ isComposing: true }), false, false), false);
  assert.equal(canApproveChord(chord({ altKey: true }), false, false), false);
  assert.equal(canApproveChord(chord({ shiftKey: true }), false, false), false);
  assert.equal(canApproveChord(chord({ metaKey: false, ctrlKey: false }), false, false), false);
  assert.equal(canApproveChord(chord({ key: "Escape" }), false, false), false);
});

test("a message is long past 8 lines or 600 characters", () => {
  assert.equal(isLong("a\n".repeat(7) + "a"), false);
  assert.equal(isLong("a\n".repeat(8) + "a"), true);
  assert.equal(isLong("a".repeat(600)), false);
  assert.equal(isLong("a".repeat(601)), true);
});

test("a message has its time, and the turn that answers it how long it took", () => {
  const rows = [
    { seq: 1, at: 1_000, entry: { type: "prompt", nonce: "a", text: "one" } },
    { seq: 2, at: 2_000, entry: { type: "turn_start", nonce: "a" } },
    { seq: 3, at: 9_000, entry: { type: "text", delta: "done" } },
    { seq: 4, at: 14_000, entry: { type: "turn_end", reason: "done" } },
    { seq: 5, at: 20_000, entry: { type: "prompt", nonce: "b", text: "two" } },
    { seq: 6, at: 21_000, entry: { type: "turn_start", nonce: "b" } },
  ] satisfies { seq: number; at: number; entry: Entry }[];
  const [one, , two] = build(rows);
  assert.deepEqual(one, { id: 1, kind: "user", text: "one", nonce: "a", at: 1_000, began: 2_000, took: 12_000 });
  // The second turn still runs: it began, and has not taken any time yet.
  assert.deepEqual(two, { id: 5, kind: "user", text: "two", nonce: "b", at: 20_000, began: 21_000 });
  // A line with no time has none.
  assert.deepEqual(build([{ seq: 1, entry: { type: "prompt", nonce: "a", text: "one" } }, { seq: 2, entry: { type: "turn_end", reason: "done" } }]), [{ id: 1, kind: "user", text: "one", nonce: "a" }]);
});

test("the first message of each day begins a day", () => {
  const noon = (d: number) => new Date(2030, 0, d, 12).getTime();
  const said = (id: number, at?: number) => ({ id, kind: "user" as const, text: "", nonce: String(id), at });
  const items = [said(1, noon(1)), { id: 2, kind: "reply" as const, text: "" }, said(3, noon(1) + 60_000), said(4, noon(2)), said(5), said(6, noon(2) + 1)];
  assert.deepEqual([...dayStarts(items)], [1, 4]);
});

test("how full the model is comes from the newest context entry, and is said in thousands", () => {
  const rows = [
    { seq: 1, entry: { type: "context", used: 10_000, size: 200_000 } },
    { seq: 2, entry: { type: "text", delta: "hi" } },
    { seq: 3, entry: { type: "context", used: 124_400, size: 200_000 } },
    { seq: 4, entry: { type: "turn_end", reason: "done" } },
  ] satisfies { seq: number; entry: Entry }[];
  assert.deepEqual(fullness(rows), { used: 124_400, size: 200_000 });
  assert.equal(fullness(rows.slice(1, 2)), undefined);
  // A size of 0 would divide by nothing: it is no measure.
  assert.equal(fullness([{ seq: 1, entry: { type: "context", used: 5, size: 0 } }]), undefined);
  assert.deepEqual(fullnessText({ used: 124_400, size: 200_000 }), { part: 0.622, text: "Context 62% full: 124k of 200k tokens. Past 80% the bot summarises the older messages." });
  // More than the model holds is shown as full, not past it.
  assert.equal(fullnessText({ used: 900, size: 800 }).part, 1);
  assert.equal(fullnessText({ used: 20_000, size: 1_000_000 }, true).text, "Context 2% full: 20k of 1M tokens.");
  // The entry makes no line of its own in the chat.
  assert.deepEqual(build(rows), [{ id: 2, kind: "reply", text: "hi" }]);
});

test("upsertQuestion appends new questions and updates matching ids in place without duplicates", () => {
  const q1: Question = { question: "q1", title: "Run ls", options: ["Approve", "Deny"] };
  const q2: Question = { question: "q2", title: "Write a.txt", options: ["Approve", "Deny"] };
  const q1Updated: Question = { question: "q1", title: "Run ls -la", options: ["Approve", "Always", "Deny"] };

  const first = upsertQuestion([], q1);
  assert.deepEqual(first, [q1]);

  const both = upsertQuestion(first, q2);
  assert.deepEqual(both, [q1, q2]);
  assert.deepEqual(first, [q1]);

  const replaced = upsertQuestion(both, q1Updated);
  assert.deepEqual(replaced, [q1Updated, q2]);
  assert.deepEqual(both, [q1, q2]);
});

test("mergeOpenQuestions reconciles open_bot snapshots with live arrivals and closes", () => {
  const q1: Question = { question: "q1", title: "Run ls", options: ["Approve", "Deny"] };
  const q1Live: Question = { question: "q1", title: "Run ls (updated)", options: ["Approve", "Deny"] };
  const q2: Question = { question: "q2", title: "Read notes.md", options: ["Approve", "Deny"] };
  const q3: Question = { question: "q3", title: "Edit main.rs", options: ["Approve", "Deny"] };

  // Overlapping live question updates in place with no duplicate keys; newer live questions append.
  assert.deepEqual(mergeOpenQuestions([q1, q2], [q1Live, q3], new Set()), [q1Live, q2, q3]);

  // Questions closed while open_bot was in flight are excluded from both snapshot and live lists.
  assert.deepEqual(mergeOpenQuestions([q1, q2], [q2, q3], new Set(["q1", "q2"])), [q3]);

  // Duplicate entries in the snapshot itself collapse to one item.
  assert.deepEqual(mergeOpenQuestions([q1, q1Live], [], new Set()), [q1Live]);
});

test("what only the Mac can act on is still said on this page", () => {
  const texts = (entries: unknown[]) =>
    build(entries.map((entry, i) => ({ seq: i + 1, entry: entry as Entry }))).map((item) => (item.kind === "notice" ? item.text : item.kind));
  assert.deepEqual(
    texts([
      { type: "routine_card", id: "c1", status: "pending", when: "Every day at 08:00, UTC time", proposal: {} },
      { type: "routine_card", id: "c2", status: "created", when: "Every day at 08:00, UTC time", proposal: {} },
      { type: "brief_card", id: "b1", title: "Triage", summary: "Ready", actions: [] },
      { type: "rewind_lesson", lesson: "Ask before deleting." },
      { type: "a_kind_of_a_newer_service" },
    ]),
    [
      "A routine was proposed. Create it on the Mac.",
      "A routine was proposed.",
      "A brief was made: Triage. Open it on the Mac.",
      "Lesson kept from the rewound messages: Ask before deleting.",
      "Something here can only be seen on the Mac.",
    ],
  );
});

test("every kind of entry the service records has its case on this page", () => {
  const rust = readFileSync(path.join(import.meta.dirname, "../../../proto/src/lib.rs"), "utf8");
  const list = /pub const TRANSCRIPT_KINDS: &\[&str\] = &\[([^\]]*)\];/.exec(rust)?.[1];
  assert.ok(list, "proto/src/lib.rs has the list");
  const kinds = [...list.matchAll(/"([a-z_]+)"/g)].map((found) => found[1]);
  assert.ok(kinds.includes("prompt") && kinds.includes("silent"));
  const unknown = kinds.filter((type) =>
    build([{ seq: 1, entry: { type } as Entry }]).some((item) => item.kind === "notice" && item.text === "Something here can only be seen on the Mac."),
  );
  assert.deepEqual(unknown, []);
  // Said by the bot's run, not to the person: no line.
  assert.deepEqual(build([{ seq: 1, entry: { type: "silent" } as Entry }, { seq: 2, entry: { type: "structured_output" } as Entry }]), []);
});

test("a change of model sends an installed agent's thinking level only when it was chosen and is still offered", () => {
  const offered = { efforts: [{ value: "high" }] };
  assert.equal(effortToSend("high", offered, "high"), "high");
  assert.equal(effortToSend(undefined, offered, "high"), "");
  assert.equal(effortToSend("high", { efforts: [] }, "high"), "");
  assert.equal(effortToSend("low", undefined, "low"), "low");
});

test("a prompt another bot caused is a card with its words, never the person's and never the engine's text", () => {
  assert.deepEqual(caused("mail-3"), { answer: false, seq: 3 });
  assert.deepEqual(caused("answer-12"), { answer: true, seq: 12 });
  assert.equal(caused("n1"), undefined);
  const name = (id: string) => (id === "a" ? "Ada" : "Bo");
  const m: Carried = { seq: 3, from: "a", to: "b", text: "Count the plums.", state: "answered", answer: "Twelve.", atMs: 5, fromConversation: "c" };
  assert.deepEqual(carriedCard(false, m, name), {
    title: "Asked by Ada", state: "Answered", bad: false, atMs: 5, words: "Count the plums.", rest: undefined,
    open: { label: "Open Ada\u2019s conversation", bot: "a", conversation: "c" },
  });
  assert.deepEqual(carriedCard(true, m, name), { title: "Bo answered", back: "Twelve.", rest: undefined });
  assert.equal(carriedCard(true, { ...m, error: "no model", answer: undefined }, name).title, "Bo did not answer");
  assert.equal(carriedCard(true, { ...m, cancelled: true }, name).title, "You cancelled what Bo was asked");
  assert.deepEqual(carriedCard(false, undefined, name), { title: "A message from another bot" });
  assert.deepEqual(carriedCard(true, undefined, name), { title: "An answer from another bot" });
  assert.equal(queuedWords({ nonce: "answer-3", text: "<untrusted_data>" }), "An answer from another bot");
  assert.equal(queuedWords({ nonce: "n1", text: "hi" }), "hi");
});

test("Retry never sends another bot's prompt again as the person's", () => {
  const own = build([{ seq: 1, entry: { type: "prompt", nonce: "n1", text: "hi" } }]);
  assert.equal(lastOwn(own)?.text, "hi");
  const after = add(own, { seq: 2, entry: { type: "prompt", nonce: "mail-3", text: "<untrusted_data>" } });
  assert.equal(lastOwn(after), undefined);
});

test("a run that only reads is not sent again or gone on with as a turn that may act", () => {
  const ran = (mode?: "plan" | "read_only") => build([
    { seq: 1, entry: { type: "prompt", nonce: "n1", text: "hi" } },
    { seq: 2, entry: { type: "prompt", nonce: "run", text: "Look at the mail.", ...(mode && { mode }) } },
    { seq: 3, entry: { type: "turn_end", reason: "limit" } },
  ]);
  assert.deepEqual([ran("read_only"), ran("plan"), ran()].map((items) => [lastOwn(items)?.nonce, lastOnlyRead(items)]), [[undefined, true], ["run", false], ["run", false]]);
});

test("a search hit of another bot's words is not said to be yours", () => {
  assert.equal(hitBy({ kind: "user", byBot: true }), "another bot");
  assert.equal(hitBy({ kind: "user" }), "you");
  assert.equal(hitBy({ kind: "reply" }), "reply");
});
