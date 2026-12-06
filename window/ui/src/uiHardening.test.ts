import { test } from "node:test";
import assert from "node:assert/strict";
import { channelName, nextTickedAfterFailure, safeHomeUrl } from "./uiHardening.ts";

test("safeHomeUrl allows only http and https URLs", () => {
  assert.equal(safeHomeUrl("https://example.com/docs"), "https://example.com/docs");
  assert.equal(safeHomeUrl("http://127.0.0.1:8080/home"), "http://127.0.0.1:8080/home");
  assert.equal(safeHomeUrl("javascript:alert(1)"), undefined);
  assert.equal(safeHomeUrl("JAVASCRIPT:alert(1)"), undefined);
  assert.equal(safeHomeUrl("data:text/html,<script>alert(1)</script>"), undefined);
  assert.equal(safeHomeUrl("file:///etc/passwd"), undefined);
  assert.equal(safeHomeUrl("not a url"), undefined);
  assert.equal(safeHomeUrl(""), undefined);
});

test("nextTickedAfterFailure preserves selection on whole-operation failure and narrows on item failures", () => {
  const current = ["bot-1", "bot-2", "bot-3"];
  assert.deepEqual(nextTickedAfterFailure(current, [{ id: "" }]), current);
  assert.deepEqual(nextTickedAfterFailure(current, []), current);
  assert.deepEqual(nextTickedAfterFailure(current, [{ id: "bot-2" }]), ["bot-2"]);
  assert.deepEqual(nextTickedAfterFailure(current, [{ id: "" }, { id: "bot-1" }, { id: "bot-3" }]), ["bot-1", "bot-3"]);
});

test("channelName resolves known kinds and falls back safely for unknown or prototype keys", () => {
  assert.equal(channelName("telegram"), "Telegram");
  assert.equal(channelName("discord"), "Discord");
  assert.equal(channelName("matrix"), "matrix");
  assert.equal(channelName("toString"), "toString");
  assert.equal(channelName("constructor"), "constructor");
});
