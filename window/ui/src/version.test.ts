import { test } from "node:test";
import assert from "node:assert/strict";
import { mismatchMessage, versionMismatch } from "./version.ts";

test("versionMismatch is false when versions match or either side is missing", () => {
  assert.equal(versionMismatch("0.1.0", "0.1.0"), false);
  assert.equal(versionMismatch(" 0.1.0 ", "0.1.0"), false);
  assert.equal(versionMismatch("0.1.0", "\t0.1.0\n"), false);
  assert.equal(versionMismatch("", "0.1.0"), false);
  assert.equal(versionMismatch("0.1.0", ""), false);
  assert.equal(versionMismatch("   ", "0.1.0"), false);
  assert.equal(versionMismatch("0.1.0", "   "), false);
  assert.equal(versionMismatch("", ""), false);
  assert.equal(versionMismatch(null, "0.1.0"), false);
  assert.equal(versionMismatch("0.1.0", null), false);
  assert.equal(versionMismatch(undefined, "0.1.0"), false);
  assert.equal(versionMismatch("0.1.0", undefined), false);
  assert.equal(versionMismatch(null, undefined), false);
});

test("versionMismatch is true only when both non-empty trimmed versions differ", () => {
  assert.equal(versionMismatch("0.1.0", "0.2.0"), true);
  assert.equal(versionMismatch(" 0.1.0 ", " 0.2.0 "), true);
  assert.equal(versionMismatch("0.1.0", "0.1.1"), true);
});

test("mismatchMessage names both trimmed versions in plain Bate terms", () => {
  const text = mismatchMessage(" 0.1.0 ", " 0.2.0 ");
  assert.ok(text.includes("0.1.0"), text);
  assert.ok(text.includes("0.2.0"), text);
  assert.ok(text.includes("window"), text);
  assert.ok(text.includes("service"), text);
  assert.ok(text.includes("Restart Bate"), text);
});
