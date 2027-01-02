import { test } from "node:test";
import assert from "node:assert/strict";
import { afterSave, filterNotes, firstLine, forgetSummary, keep, kept, size, unsaved } from "./memory.ts";

test("sizes read in bytes, then KiB", () => {
  assert.equal(size(0), "0 B");
  assert.equal(size(1023), "1023 B");
  assert.equal(size(1536), "1.5 KiB");
});

test("a note is titled by its first line with words", () => {
  assert.equal(firstLine("# Build\n\nrun make"), "Build");
  assert.equal(firstLine("\n\n  Prefers tabs  \nmore"), "Prefers tabs");
  assert.equal(firstLine("#\n\n"), "");
  assert.equal(firstLine(""), "");
});

test("the editor holds unsaved text only when it differs from the service's", () => {
  assert.equal(unsaved({ open: null, name: "", text: "", saved: "" }), false);
  assert.equal(unsaved({ open: "a.md", name: "a.md", text: "x", saved: "x" }), false);
  assert.equal(unsaved({ open: "a.md", name: "a.md", text: "xy", saved: "x" }), true);
  assert.equal(unsaved({ open: "", name: "", text: "", saved: "" }), false);
  assert.equal(unsaved({ open: "", name: "a.md", text: "", saved: "" }), true);
});

test("unsaved text is kept for the screen that comes back, and let go when saved", () => {
  const dirty = { open: "a.md", name: "a.md", text: "xy", saved: "x" };
  keep("bot:b1", dirty);
  assert.deepEqual(kept("bot:b1"), dirty);
  assert.equal(kept("bot:b2"), undefined);
  keep("bot:b1", { ...dirty, saved: "xy" });
  assert.equal(kept("bot:b1"), undefined);
});

test("words typed while a note is saved stay, unsaved", () => {
  const sent = { open: "", name: "a.md", text: "one", saved: "" };
  const after = afterSave({ ...sent, text: "one two" }, sent);
  assert.deepEqual(after, { open: "a.md", name: "a.md", text: "one two", saved: "one" });
  assert.equal(unsaved(after), true);
  assert.equal(unsaved(afterSave(sent, sent)), false);
  const other = { open: "b.md", name: "b.md", text: "x", saved: "x" };
  assert.deepEqual(afterSave(other, sent), other);
});

test("filterNotes matches case-insensitively on file name or preview line", () => {
  const rows = [
    { name: "firmware-layout.md", first: "Layout" },
    { name: "update-check.md", first: "Update check" },
    { name: "blank.md", first: "" },
  ];
  assert.deepEqual(filterNotes(rows, ""), rows);
  assert.deepEqual(filterNotes(rows, "   "), rows);
  assert.deepEqual(filterNotes(rows, "FIRMWARE").map((r) => r.name), ["firmware-layout.md"]);
  assert.deepEqual(filterNotes(rows, "check").map((r) => r.name), ["update-check.md"]);
  assert.deepEqual(filterNotes(rows, "missing"), []);
});

test("forgetSummary formats singular and plural counts for preview and completion", () => {
  assert.equal(
    forgetSummary(["a.md"], 1, false),
    "Would remove 1 note and redact 1 transcript entry.",
  );
  assert.equal(
    forgetSummary(["a.md", "b.md"], 3, true),
    "Removed 2 notes and redacted 3 transcript entries.",
  );
});
