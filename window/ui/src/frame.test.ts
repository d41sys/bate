import { test } from "node:test";
import assert from "node:assert/strict";
import { fileUrl } from "./frame.ts";

test("fileUrl encodes path segments and includes the per-bot nonce", () => {
  assert.equal(
    fileUrl("b1", "out/chart one.html", "0123456789abcdef0123456789abcdef"),
    "botfile://localhost/b1/out/chart%20one.html?nonce=0123456789abcdef0123456789abcdef",
  );
});
