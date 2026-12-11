import { test } from "node:test";
import assert from "node:assert/strict";
import { nextMenuIndex, reorderIds, safeBrowserUrl } from "./uiSafety.ts";

test("reorderIds moves an item down or up without mutating the input", () => {
  const ids = ["a", "b", "c", "d"];
  assert.deepEqual(reorderIds(ids, "a", "c"), ["b", "c", "a", "d"]);
  assert.deepEqual(reorderIds(ids, "c", "a"), ["c", "a", "b", "d"]);
  assert.deepEqual(reorderIds(ids, "b", "d"), ["a", "c", "d", "b"]);
  assert.deepEqual(ids, ["a", "b", "c", "d"]);
});

test("reorderIds returns undefined when either id is missing or identical", () => {
  assert.equal(reorderIds(["a", "b"], "a", "a"), undefined);
  assert.equal(reorderIds(["a", "b"], "missing", "a"), undefined);
  assert.equal(reorderIds(["a", "b"], "a", "missing"), undefined);
  assert.equal(reorderIds([], "a", "b"), undefined);
});

test("safeBrowserUrl allows only http and https URLs", () => {
  assert.equal(safeBrowserUrl("https://example.com/docs?q=1#top"), "https://example.com/docs?q=1#top");
  assert.equal(safeBrowserUrl("http://127.0.0.1:8080/health"), "http://127.0.0.1:8080/health");
  assert.equal(safeBrowserUrl("HTTPS://Example.COM/path"), "https://example.com/path");
  assert.equal(safeBrowserUrl("file:///etc/passwd"), undefined);
  assert.equal(safeBrowserUrl("javascript:alert(1)"), undefined);
  assert.equal(safeBrowserUrl("smb://files.local/share"), undefined);
  assert.equal(safeBrowserUrl("data:text/html,<h1>hi</h1>"), undefined);
  assert.equal(safeBrowserUrl("mailto:user@example.com"), undefined);
  assert.equal(safeBrowserUrl("ftp://example.com/file"), undefined);
  assert.equal(safeBrowserUrl("/relative/path"), undefined);
  assert.equal(safeBrowserUrl(""), undefined);
  assert.equal(safeBrowserUrl("not a url"), undefined);
});

test("nextMenuIndex handles empty menus, unsupported keys, and wrapping", () => {
  assert.equal(nextMenuIndex("ArrowDown", -1, 0), undefined);
  assert.equal(nextMenuIndex("ArrowUp", -1, 0), undefined);
  assert.equal(nextMenuIndex("Home", 0, 0), undefined);
  assert.equal(nextMenuIndex("End", 0, 0), undefined);
  assert.equal(nextMenuIndex("ArrowDown", 0, -2), undefined);
  assert.equal(nextMenuIndex("Enter", 0, 3), undefined);
  assert.equal(nextMenuIndex("Tab", 1, 3), undefined);

  assert.equal(nextMenuIndex("Home", 2, 3), 0);
  assert.equal(nextMenuIndex("End", 0, 3), 2);

  assert.equal(nextMenuIndex("ArrowDown", -1, 3), 0);
  assert.equal(nextMenuIndex("ArrowDown", 0, 3), 1);
  assert.equal(nextMenuIndex("ArrowDown", 2, 3), 0);

  assert.equal(nextMenuIndex("ArrowUp", -1, 3), 2);
  assert.equal(nextMenuIndex("ArrowUp", 0, 3), 2);
  assert.equal(nextMenuIndex("ArrowUp", 2, 3), 1);

  assert.equal(nextMenuIndex("ArrowDown", -1, 1), 0);
  assert.equal(nextMenuIndex("ArrowDown", 0, 1), 0);
  assert.equal(nextMenuIndex("ArrowUp", -1, 1), 0);
  assert.equal(nextMenuIndex("ArrowUp", 0, 1), 0);
});
