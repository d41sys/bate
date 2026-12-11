import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  PART,
  clampOffset,
  count,
  nextOffset,
  normalizeFrameSection,
  normalizeFrameSections,
  normalizeNoticeMetrics,
  normalizeNoticeSeverity,
  prevOffset,
  progressRatio,
  range,
  visibleNodes,
} from "./surface.ts";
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

test("notice and frame parts default optional paging safely", () => {
  const notice: SurfacePart = {
    kind: "notice",
    severity: "warn",
    title: "Check pending",
    body: "Two steps remain.",
    metrics: [{ label: "Steps", value: "2" }],
    actions: [{ tool: "retry", label: "Retry" }],
  };
  assert.equal(count(notice), 1);
  assert.equal(range(notice), "1 to 1 of 1");
  assert.equal(nextOffset(notice), undefined);
  assert.equal(prevOffset(notice), undefined);
  assert.equal(clampOffset(notice), 0);

  const frame: SurfacePart = {
    kind: "frame",
    title: "Release status",
    subtitle: "Build 14",
    status: "Running",
    sections: [
      { kind: "keyValue", title: "Target", items: [{ key: "Branch", value: "main" }] },
      { kind: "list", title: "Steps", items: ["Compile", "Verify"] },
      { kind: "progress", title: "Checks", label: "3 of 4", value: 3, max: 4 },
      { kind: "markdown", title: "Notes", text: "Plain text summary" },
    ],
  };
  assert.equal(count(frame), 4);
  assert.equal(range(frame), "1 to 4 of 4");
  assert.equal(nextOffset(frame), undefined);
  assert.equal(prevOffset(frame), undefined);
  assert.equal(clampOffset(frame), 0);

  const emptyFrame: SurfacePart = { kind: "frame", title: "Empty", sections: [] };
  assert.equal(count(emptyFrame), 0);
  assert.equal(range(emptyFrame), "Nothing here");
  assert.equal(clampOffset(emptyFrame), 0);

  const pagedFrame: SurfacePart = {
    kind: "frame",
    title: "Many sections",
    sections: Array.from({ length: 10 }, (_, i) => ({ kind: "list", items: [`item-${i}`] })),
    offset: 100,
    total: 250,
  };
  assert.equal(range(pagedFrame), "101 to 110 of 250");
  assert.equal(nextOffset(pagedFrame), 110);
  assert.equal(prevOffset(pagedFrame), 0);
  assert.equal(clampOffset({ kind: "frame", title: "Shrank", sections: [], offset: 200, total: 50 }), 0);
});

test("unknown frame section kinds return null instead of a raw object", () => {
  assert.equal(normalizeFrameSection({ kind: "future_chart", series: [1, 2, 3] }), null);
  assert.equal(normalizeFrameSection({ kind: "" }), null);
  assert.equal(normalizeFrameSection({}), null);
  assert.equal(normalizeFrameSection(null), null);
  assert.equal(normalizeFrameSection(undefined), null);
  assert.equal(normalizeFrameSection("plain-string"), null);
  assert.equal(normalizeFrameSection(42), null);

  const mixed = normalizeFrameSections([
    { kind: "unknown_widget", data: { nested: true } },
    null,
    { kind: "list", items: ["Keep me"] },
    { kind: "another_unknown" },
  ]);
  assert.deepEqual(mixed, [{ kind: "list", items: ["Keep me"] }]);
});

test("kv and key_value frame sections align with native schema aliases", () => {
  assert.deepEqual(
    normalizeFrameSection({
      kind: "kv",
      heading: "Target",
      entries: [
        { label: "Branch", value: "main" },
        ["Commit", "abc123"],
      ],
    }),
    {
      kind: "keyValue",
      title: "Target",
      items: [
        { key: "Branch", value: "main" },
        { key: "Commit", value: "abc123" },
      ],
    },
  );

  assert.deepEqual(
    normalizeFrameSection({
      kind: "key_value",
      title: "Build",
      entries: { Env: "prod", Retries: 3 },
    }),
    {
      kind: "keyValue",
      title: "Build",
      items: [
        { key: "Env", value: "prod" },
        { key: "Retries", value: "3" },
      ],
    },
  );

  assert.deepEqual(
    normalizeFrameSection({
      type: "keyValue",
      title: "Canonical",
      items: [{ key: "Host", value: "localhost" }],
    }),
    {
      kind: "keyValue",
      title: "Canonical",
      items: [{ key: "Host", value: "localhost" }],
    },
  );

  assert.deepEqual(
    normalizeFrameSection({ kind: "text", heading: "Summary", body: "Plain text body." }),
    { kind: "markdown", title: "Summary", text: "Plain text body." },
  );

  assert.deepEqual(
    normalizeFrameSection({ kind: "list", heading: "Steps", items: "not-an-array" }),
    { kind: "list", title: "Steps", items: [] },
  );
});

test("missing or non-array frame sections never throw", () => {
  assert.deepEqual(normalizeFrameSections(undefined), []);
  assert.deepEqual(normalizeFrameSections(null), []);
  assert.deepEqual(normalizeFrameSections("not-an-array"), []);
  assert.deepEqual(normalizeFrameSections({ kind: "kv" }), []);

  const missingSections: SurfacePart = { kind: "frame", title: "No sections" };
  assert.equal(count(missingSections), 0);
  assert.equal(range(missingSections), "Nothing here");
  assert.equal(nextOffset(missingSections), undefined);
  assert.equal(prevOffset(missingSections), undefined);
  assert.equal(clampOffset(missingSections), 0);

  const nonArraySections: SurfacePart = JSON.parse('{"kind":"frame","title":"Malformed","sections":"oops"}');
  assert.equal(count(nonArraySections), 0);
  assert.equal(range(nonArraySections), "Nothing here");
  assert.equal(clampOffset(nonArraySections), 0);
});

test("notice severity whitelists known values and normalizes untrusted strings safely", () => {
  assert.deepEqual(normalizeNoticeSeverity("info"), {
    level: "info",
    label: "Notice",
    className: "surface-severity info",
  });
  assert.deepEqual(normalizeNoticeSeverity("warn"), {
    level: "warn",
    label: "Warning",
    className: "surface-severity warn",
  });
  assert.deepEqual(normalizeNoticeSeverity(" WARNING "), {
    level: "warn",
    label: "Warning",
    className: "surface-severity warn",
  });
  assert.deepEqual(normalizeNoticeSeverity("error"), {
    level: "error",
    label: "Error",
    className: "surface-severity error",
  });
  assert.deepEqual(normalizeNoticeSeverity("Danger"), {
    level: "error",
    label: "Error",
    className: "surface-severity error",
  });
  assert.deepEqual(normalizeNoticeSeverity("success"), {
    level: "ok",
    label: "Done",
    className: "surface-severity ok",
  });
  assert.deepEqual(normalizeNoticeSeverity("ok"), {
    level: "ok",
    label: "Done",
    className: "surface-severity ok",
  });

  for (const untrusted of [undefined, null, "", "   ", "custom-spoofed", "<script>alert(1)</script>", 123, {}]) {
    assert.deepEqual(normalizeNoticeSeverity(untrusted), {
      level: "info",
      label: "Notice",
      className: "surface-severity info",
    });
  }

  assert.deepEqual(normalizeNoticeMetrics("bad"), []);
  assert.deepEqual(normalizeNoticeMetrics([{ key: "Steps", value: 2 }, { label: "Status", value: "ok" }]), [
    { label: "Steps", value: "2" },
    { label: "Status", value: "ok" },
  ]);
  assert.deepEqual(progressRatio(3, 4), { value: 3, max: 4, percent: 75 });
  assert.deepEqual(progressRatio(Number.NaN, 0), { value: 0, max: 100, percent: 0 });
  assert.deepEqual(progressRatio(150, 100), { value: 100, max: 100, percent: 100 });
});

test("the surface is drawn as text: nothing in it can run markup or script, and unknown sections never return raw objects", () => {
  const source = readFileSync(new URL("./Surfaces.tsx", import.meta.url), "utf8");
  for (const way of ["dangerouslySetInnerHTML", "innerHTML", "<iframe", "srcDoc", "Markdown", "eval(", "return _exhaustive"]) {
    assert.ok(!source.includes(way), way);
  }
  const css = readFileSync(new URL("./style.css", import.meta.url), "utf8");
  assert.ok(!/\.surface-metrics\b[^}]*\d+px/.test(css), ".surface-metrics uses a design token rather than a hardcoded px value");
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
