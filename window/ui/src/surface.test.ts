import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";
import { PART, clampOffset, nextOffset, prevOffset, range, visibleNodes } from "./surface.ts";
import type { SurfacePart } from "./types.ts";

const code = (offset: number, n: number, total: number): SurfacePart => ({
  kind: "code",
  language: "",
  lines: Array(n).fill("x"),
  offset,
  total,
  actions: [],
});

test("a part says where it is in the whole and where the others are", () => {
  const p = code(100, 100, 250);
  assert.equal(range(p), "101 to 200 of 250");
  assert.equal(nextOffset(p), 200);
  assert.equal(prevOffset(p), 0);
  assert.equal(nextOffset(code(200, 50, 250)), undefined);
  assert.equal(prevOffset(code(0, 100, 250)), undefined);
  assert.equal(range(code(0, 0, 0)), "Nothing here");
});

test("content that shrank under the open part opens at its last part", () => {
  assert.equal(clampOffset(code(300, 0, 120)), PART);
  assert.equal(clampOffset(code(300, 0, 0)), 0);
  assert.equal(clampOffset(code(300, 5, 305)), 300);
});

test("the nodes under a collapsed node are hidden, and only they", () => {
  const nodes = [
    { id: "a", depth: 0 },
    { id: "a1", depth: 1 },
    { id: "a1x", depth: 2 },
    { id: "a2", depth: 1 },
    { id: "b", depth: 0 },
  ];
  const shown = (collapsed: string[]) => visibleNodes(nodes, new Set(collapsed)).map((n) => nodes[n.index].id);
  assert.deepEqual(shown([]), ["a", "a1", "a1x", "a2", "b"]);
  assert.deepEqual(shown(["a"]), ["a", "b"]);
  assert.deepEqual(shown(["a1"]), ["a", "a1", "a2", "b"]);
  assert.deepEqual(visibleNodes(nodes, new Set()).map((n) => n.hasChildren), [true, true, false, false, false]);
});

test("the surface is drawn as text: nothing in it can run markup or script", () => {
  const source = readFileSync(new URL("./Surfaces.tsx", import.meta.url), "utf8");
  for (const way of ["dangerouslySetInnerHTML", "innerHTML", "<iframe", "srcDoc", "Markdown", "eval("]) {
    assert.ok(!source.includes(way), way);
  }
});

test("Surfaces attaches keyboard handlers whenever pickable, blocks tree toggle bubbling, guards unmounted act updates, and clamps depth", () => {
  const source = readFileSync(new URL("./Surfaces.tsx", import.meta.url), "utf8");
  // Keyboard handler attached for any pickable item (not only when part.open is set).
  assert.match(source, /\.\.\.\(pickable\s*\?\s*\{\s*onKeyDown:/s);
  assert.match(source, /e\.target !== e\.currentTarget/);
  assert.match(source, /if \(key === " "\) return "select";/);
  assert.match(source, /if \(key === "Enter"\) return canOpen \? "open" : "select";/);
  // Tree expand/collapse toggle stops keydown propagation so Space/Enter does not activate the parent treeitem.
  assert.match(source, /onKeyDown=\{\(e\) => e\.stopPropagation\(\)\}/);
  // act() guards state updates against unmounted components.
  assert.match(source, /const mounted = useRef\(true\);/);
  assert.match(source, /if \(!mounted\.current\) return;/);
  // Tree depth is clamped to 0..20.
  assert.match(source, /export const MAX_DEPTH = 20;/);
  assert.match(source, /Math\.max\(0, Math\.min\(MAX_DEPTH, Math\.trunc\(Number\.isFinite\(depth\) \? depth : 0\)\)\)/);
  assert.match(source, /const depth = clampDepth\(n\.depth\);/);
  assert.match(source, /style=\{\{ "--depth": depth \} as CSSProperties\}/);
});
