import { createElement, type ComponentType, type SVGProps } from "react";

/**
 * The empty-conversation starter marks, drawn at 1:1 on a 16px grid (mirroring
 * `d41sys/ours`'s `StarterIcons.ts`).
 *
 * Scaling a 24px icon down to 16px puts straight strokes between pixels so the
 * row turns soft. Drawing on a 16x16 grid with half-pixel coordinates and a
 * 1.2px stroke keeps every mark crisp at 16px across any pixel ratio.
 */
export type StarterIcon = ComponentType<SVGProps<SVGSVGElement>>;

type Shape = readonly [tag: "path" | "circle" | "rect", attrs: Record<string, string>];

function mark(name: string, shapes: readonly Shape[]): StarterIcon {
  const Mark = (props: SVGProps<SVGSVGElement>) =>
    createElement(
      "svg",
      {
        width: 16,
        height: 16,
        viewBox: "0 0 16 16",
        fill: "none",
        stroke: "currentColor",
        strokeWidth: 1.2,
        strokeLinecap: "round",
        strokeLinejoin: "round",
        className: "starter-mark",
        "aria-hidden": true,
        ...props,
      },
      shapes.map(([tag, attrs], index) => createElement(tag, { key: index, ...attrs })),
    );
  Mark.displayName = name;
  return Mark;
}

/** Plan a task: a checklist with one step ticked and one open (matches `ours` PracticeMark). */
export const PlanTaskMark = mark("PlanTaskMark", [
  ["path", { d: "M2.25 4.25l1.5 1.5 2.75-3" }],
  ["rect", { x: "2.5", y: "9.5", width: "4", height: "4", rx: "1.25", className: "bate-duo" }],
  ["path", { d: "M9.5 4.5h4.5M9.5 11.5h4.5" }],
]);

/** Explain a file: a crisp page with a folded corner and lines of text. */
export const ExplainFileMark = mark("ExplainFileMark", [
  ["path", { d: "M4.5 1.5h5l3 3v9a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-11a1 1 0 0 1 1-1z", className: "bate-duo" }],
  ["path", { d: "M9.5 1.5v3h3" }],
  ["path", { d: "M5.5 7.5h5M5.5 10.5h3.5" }],
]);

/** Review my changes: a page inspected under a lens (matches `ours` ResearchMark). */
export const ReviewChangesMark = mark("ReviewChangesMark", [
  ["path", { d: "M6.5 14.5h-3a1 1 0 0 1-1-1v-11a1 1 0 0 1 1-1h7a1 1 0 0 1 1 1v4.5" }],
  ["path", { d: "M5 4.5h4M5 7.5h2.5" }],
  ["circle", { cx: "11", cy: "11", r: "2.5", className: "bate-duo" }],
  ["path", { d: "M12.85 12.85 14.5 14.5" }],
]);

/** Write a first draft: a nib writing onto a baseline. */
export const WriteDraftMark = mark("WriteDraftMark", [
  ["path", { d: "M8.5 13.5h5" }],
  [
    "path",
    {
      d: "M11.6 2.4a1.35 1.35 0 0 1 1.9 1.9l-7.2 7.2-2.8.8.8-2.8z",
      className: "bate-duo",
    },
  ],
]);
