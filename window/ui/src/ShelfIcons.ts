import { createLucideIcon } from "lucide-react";

/**
 * The sidebar's own marks, drawn as one family on the 24px grid with rounded
 * joins and matched optical weight (mirroring `d41sys/ours`'s `ShelfIcons.ts`
 * and `ComposerIcons.ts`).
 *
 * Each shelf icon has a body (`bate-shelf-fill`) that picks up a 16% wash of
 * `currentColor` when its row is active, so selection shows in the glyph itself
 * as well as the row behind it. Action marks use `bate-duo` for a permanent
 * two-tone wash so they read as a shape at 16px.
 */
const fill = "bate-shelf-fill";
const duo = "bate-duo";

/** Activity: an inbox tray whose lower well fills when selected. */
export const ActivityShelfIcon = createLucideIcon("activity-shelf", [
  [
    "path",
    {
      d: "M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z",
      className: fill,
      key: "tray",
    },
  ],
  ["path", { d: "M22 12h-6l-2 3h-4l-2-3H2", key: "slot" }],
]);

/** Project: a folder with a front lip (same mark as `ours` ResourcesShelfIcon). */
export const ProjectShelfIcon = createLucideIcon("project-shelf", [
  [
    "path",
    {
      d: "M3.75 7.25a2 2 0 0 1 2-2h3.2a2 2 0 0 1 1.52.7l1.06 1.25a2 2 0 0 0 1.52.7h5.2a2 2 0 0 1 2 2v7.85a2 2 0 0 1-2 2H5.75a2 2 0 0 1-2-2z",
      className: fill,
      key: "folder",
    },
  ],
  ["path", { d: "M3.75 10.4h16.5", key: "lip" }],
]);

/** Add-ons: modular blocks whose upper block and base tint when selected. */
export const AddonsShelfIcon = createLucideIcon("addons-shelf", [
  [
    "path",
    {
      d: "M10 22V7a1 1 0 0 0-1-1H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5a1 1 0 0 0-1-1H2",
      className: fill,
      key: "base",
    },
  ],
  [
    "rect",
    {
      x: "14",
      y: "2",
      width: "8",
      height: "8",
      rx: "1.5",
      className: fill,
      key: "piece",
    },
  ],
]);

/** Settings: a gear whose outer ring fills when selected. */
export const SettingsShelfIcon = createLucideIcon("settings-shelf", [
  [
    "path",
    {
      d: "M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915",
      className: fill,
      key: "ring",
    },
  ],
  ["circle", { cx: "12", cy: "12", r: "3", key: "hub" }],
]);

/** New conversation: a washed compose sheet and pen stroke (two-tone `bate-duo`). */
export const NewTalkIcon = createLucideIcon("new-talk", [
  [
    "path",
    {
      d: "M12 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-6",
      className: duo,
      key: "sheet",
    },
  ],
  [
    "path",
    {
      d: "M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z",
      key: "pen",
    },
  ],
]);
