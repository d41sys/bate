import assert from "node:assert/strict";
import { test } from "node:test";
import { SANDBOX, fileUrl } from "./frame.ts";

test("fileUrl encodes valid bot ids and relative paths identically", () => {
  assert.equal(SANDBOX, "allow-scripts");
  assert.equal(fileUrl("b1", "out/chart one.html"), "botfile://localhost/b1/out/chart%20one.html");
  assert.equal(fileUrl("Bot99", "attachments/report.v2.txt"), "botfile://localhost/Bot99/attachments/report.v2.txt");
  assert.equal(fileUrl("b1", "a/b/c#1?x=2.html"), "botfile://localhost/b1/a/b/c%231%3Fx%3D2.html");
});

test("fileUrl rejects invalid bot ids and fails closed to about:blank", () => {
  for (const bot of ["", "../b2", "b1/b2", "b1?x=1", "b-1", "b_1", "b 1", ".hidden", "b1\\x", "b1\0"]) {
    assert.equal(fileUrl(bot, "out/report.html"), "about:blank", `expected invalid bot rejected: ${JSON.stringify(bot)}`);
  }
});

test("fileUrl rejects traversal, hidden segments, empty segments, backslashes, and NUL bytes", () => {
  for (const path of [
    "",
    "../b2/report.html",
    "out/../../b2/report.html",
    "./report.html",
    "out/./report.html",
    ".agentcore/session.html",
    ".env",
    "out/.secret/file.html",
    "/leading/slash.html",
    "trailing/slash/",
    "double//slash.html",
    "back\\slash.html",
    "out/nul\0byte.html",
    "..",
    ".",
  ]) {
    assert.equal(fileUrl("b1", path), "about:blank", `expected invalid path rejected: ${JSON.stringify(path)}`);
  }
});
