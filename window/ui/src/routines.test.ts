import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { afterText, allowedRoutine, checkText, heldText, pauseReport, reasonClass, runNote, runWord, scheduleOf, skipWhy, watchArguments, watchText, watchTools } from "./routines.ts";
import { dayTime, localTime } from "./times.ts";

test("a skipped run says why, and names the connector or the precheck's line", () => {
  assert.equal(skipWhy({ outcome: "skipped" }), undefined);
  assert.equal(skipWhy({ outcome: "skipped", reason: "paused" }), "The bot was paused.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "signed_out", detail: "notes" }), "The connector notes needs a sign-in.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "precheck", detail: "nothing new" }), "The precheck stopped it: nothing new");
  assert.equal(skipWhy({ outcome: "skipped", reason: "limit", detail: "the bot used its limit of 50 tokens for today; it counts again from midnight" }), "The token limit stopped it: the bot used its limit of 50 tokens for today; it counts again from midnight.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "busy" }), "The bot was busy.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "routine_limit", detail: "this routine used its token limit of 50 for today" }), "The token limit stopped it: this routine used its token limit of 50 for today.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "backoff" }), "Held back: the last runs failed.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "rate" }), "Held back: it already started 20 times in the last hour.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "something new" }), "something new");
  // Missing or blank detail never interpolates "undefined".
  assert.equal(skipWhy({ outcome: "skipped", reason: "signed_out" }), "A connector needs a sign-in.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "signed_out", detail: "   " }), "A connector needs a sign-in.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "limit" }), "The token limit stopped it.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "limit", detail: "" }), "The token limit stopped it.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "precheck" }), "The precheck stopped it.");
  assert.equal(skipWhy({ outcome: "skipped", reason: "precheck", detail: "" }), "The precheck stopped it.");
});

test("a run says how it ended, and never says done of one that has not", () => {
  assert.equal(runWord({ outcome: "sent", runId: "a" }), "Running");
  assert.equal(runWord({ outcome: "sent" }), "Sent");
  assert.equal(runWord({ outcome: "done", runId: "a" }), "Done");
  assert.equal(runWord({ outcome: "silent", runId: "a" }), "Nothing to report");
  assert.equal(runWord({ outcome: "limit", runId: "a" }), "Stopped");
  assert.equal(skipWhy({ outcome: "failed", reason: "stopped" }), undefined);
});

test("an older sent run says its end was not recorded, and a silent run's reason is no error", () => {
  assert.equal(runNote({ outcome: "sent" }), "How it ended was not recorded.");
  assert.equal(runNote({ outcome: "sent", runId: "a" }), undefined);
  assert.equal(runNote({ outcome: "done", runId: "a" }), undefined);
  assert.equal(reasonClass({ outcome: "silent" }), undefined);
  assert.equal(reasonClass({ outcome: "failed" }), "error");
});

test("Pause all and Resume all say which bots they could not change or left paused", () => {
  const names: Record<string, string> = { a: "Ada", b: "Bo" };
  const name = (id: string) => names[id] ?? id;
  assert.equal(pauseReport({ paused: ["a"], failed: [] }, name), "");
  assert.equal(pauseReport({ paused: [], failed: [{ bot: "b", message: "it cannot be written" }] }, name), "Bo: it cannot be written");
  assert.equal(pauseReport({ resumed: ["a"], kept: ["b"], failed: [] }, name), "Still paused, because you paused it on its own: Bo.");
});

test("a device's frame has none of the fields the service refuses from it, and keeps the others", () => {
  const lan = readFileSync(new URL("../../../appd/src/lan.rs", import.meta.url), "utf8");
  const list = /cmd == "set_routine"\s*&& \(\[([^\]]*)\]/.exec(lan);
  assert.ok(list, "the list of refused fields was not found in lan.rs");
  const refused = [...list[1].matchAll(/"(\w+)"/g)].map((m) => m[1]);
  assert.ok(refused.includes("precheck"));
  const routine = { id: "a", name: "n", prompt: "p", enabled: true, webhook: false, chat: false, tokenLimit: 5, untilMs: 7 };
  const stored = { ...routine, ...Object.fromEntries(refused.map((field) => [field, "set"])) };
  assert.deepEqual(allowedRoutine(stored), routine);
});

test("a routine that runs once is saved with its moment, and keeps it when that is not changed", () => {
  const runAtMs = new Date(2026, 10, 21, 9, 30, 15).getTime();
  const old = { frequency: "once" as const, interval: 1, time: "09:30", timezone: "Europe/Paris", runAtMs };
  const form = { frequency: "once" as const, interval: 3, time: "09:30", at: localTime(runAtMs) };
  assert.deepEqual(scheduleOf(form, old), old);
  const moved = scheduleOf({ ...form, at: "2026-11-22T18:05" }, old);
  assert.equal(moved.runAtMs, new Date(2026, 10, 22, 18, 5).getTime());
  assert.equal(moved.interval, 1);
  assert.equal(moved.time, undefined);
  assert.throws(() => scheduleOf({ ...form, at: "" }, old), /Choose the day/);
  const daily = scheduleOf({ ...form, frequency: "daily" }, old);
  assert.equal(daily.runAtMs, undefined);
  assert.equal(daily.interval, 3);
  assert.equal(daily.time, "09:30");
});

test("the badge of a held routine has the count and the next run, if there is one", () => {
  const now = new Date(2026, 10, 21, 10, 0).getTime();
  const next = new Date(2026, 10, 22, 9, 0).getTime();
  assert.equal(heldText({ failures: 3, nextRunMs: next }, now), `3 failed in a row, next run ${dayTime(next, now)}`);
  assert.equal(heldText({ failures: 7 }, now), "7 failed in a row");
});

test("a routine that follows another bot says which bot and how its turn must end", () => {
  assert.equal(afterText({ bot: "b1", outcome: "done" }, "Ada"), "After Ada finishes a turn");
  assert.equal(afterText({ bot: "b1", outcome: "failed" }, "Ada"), "After Ada fails a turn");
  assert.equal(afterText({ bot: "b1", outcome: "any" }), "After b1 ends a turn");
});

test("a watch and its last check are said in words, an error in place of the verdict", () => {
  const now = new Date(2026, 10, 21, 10, 0).getTime();
  const watch = { connector: "issues", tool: "list", arguments: {}, every: 5 };
  assert.equal(watchText(watch), "Watches issues: list, every 5 minutes");
  assert.equal(watchText({ ...watch, every: 1 }), "Watches issues: list, every minute");
  const check = { atMs: now, changed: false, hash: "h", last: "x" };
  assert.equal(checkText(check, now), `Last check ${dayTime(now, now)}: no change`);
  assert.equal(checkText({ ...check, changed: true }, now), `Last check ${dayTime(now, now)}: the answer changed`);
  assert.equal(checkText({ ...check, error: "server down" }, now), `Last check ${dayTime(now, now)}: server down`);
});

test("the arguments of a watch are a JSON object, or empty for none", () => {
  assert.deepEqual(watchArguments(""), {});
  assert.deepEqual(watchArguments(' {"state": "open"} '), { state: "open" });
  assert.throws(() => watchArguments("{state"), /must be JSON/);
  assert.throws(() => watchArguments("[1]"), /must be a JSON object/);
  assert.throws(() => watchArguments("null"), /must be a JSON object/);
});

test("the tools to watch are the connector's own, each marked when the bot would not be let call it alone", () => {
  const issues = { name: "issues", enabled: true, transport: { type: "stdio" as const, command: "serve" }, toolNames: ["issues__list", "issues__close", "issues__get"], blocked: ["issues__close"] };
  const allow = (level: "always" | "read_only" | "ask" | "never", grants: { kind: "connector"; target: string; atMs: number }[] = []) => ({ levels: { connector: level } as never, grants });
  assert.deepEqual(watchTools(issues, "", allow("always"))?.map((t) => t.label), ["close (blocked)", "get", "list"]);
  assert.deepEqual(watchTools(issues, "", allow("ask", [{ kind: "connector", target: "issues__get", atMs: 1 }]))?.map((t) => t.label), ["close (blocked)", "get", "list (would ask)"]);
  assert.deepEqual(watchTools(issues, "", allow("never"))?.map((t) => t.label), ["close (blocked)", "get (not allowed)", "list (not allowed)"]);
  // At "read-only tools without asking" a tool runs alone when it is marked and confirmed; one still to confirm, or not marked, would ask.
  const marked = { ...issues, toolNames: [...issues.toolNames, "issues__peek"], readOnly: ["issues__get", "issues__peek"], toConfirm: ["issues__peek"] };
  assert.deepEqual(watchTools(marked, "", allow("read_only"))?.map((t) => t.label), ["close (blocked)", "get", "list (would ask)", "peek (would ask)"]);
  assert.equal(watchTools(issues, "")?.[2].label, "list");
  // A tool already set that the engine did not list stays in the list; a connector never loaded has no list.
  assert.equal(watchTools(issues, "gone", allow("always"))?.some((t) => t.own === "gone"), true);
  assert.equal(watchTools({ ...issues, toolNames: undefined }, "", allow("always")), undefined);
  assert.equal(watchTools(undefined, ""), undefined);
});
