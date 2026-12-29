/**
 * Bate icon name -> `@iconify-json/solar` `*-linear` slug.
 *
 * Single source of truth for both `window/ui/src/solarIcons.generated.ts` and
 * `native/src/solar_icons_data.rs`, generated at build time by
 * `scripts/build-solar-icons.mjs` with `stroke-width="1.8"`.
 */

/** UI control, navigation, status, and starter icons (`Glyph` in `native/src/icons.rs`). */
export const SOLAR_UI_SLUGS: Readonly<Record<string, { rustName: string; slug: string }>> = {
  ArrowUp: { rustName: "arrow-up", slug: "arrow-up-linear" },
  ArrowDown: { rustName: "arrow-down", slug: "arrow-down-linear" },
  Square: { rustName: "stop", slug: "stop-linear" },
  Folder: { rustName: "folder", slug: "folder-linear" },
  SquarePen: { rustName: "new-conversation", slug: "pen-new-square-linear" },
  ChevronRight: { rustName: "chevron-right", slug: "alt-arrow-right-linear" },
  ChevronDown: { rustName: "chevron-down", slug: "alt-arrow-down-linear" },
  ChevronUp: { rustName: "chevron-up", slug: "alt-arrow-up-linear" },
  Circle: { rustName: "circle", slug: "record-linear" },
  CircleDot: { rustName: "circle-dot", slug: "circle-dot-linear" },
  CircleCheck: { rustName: "circle-check", slug: "check-circle-linear" },
  CircleAlert: { rustName: "circle-alert", slug: "danger-circle-linear" },
  Copy: { rustName: "copy", slug: "copy-linear" },
  Inbox: { rustName: "inbox", slug: "inbox-linear" },
  Clock: { rustName: "clock", slug: "clock-circle-linear" },
  X: { rustName: "x", slug: "close-linear" },
  RotateCcw: { rustName: "rotate-ccw", slug: "restart-linear" },
  Pencil: { rustName: "pencil", slug: "pen-linear" },
  GitFork: { rustName: "git-fork", slug: "git-fork-linear" },
  Volume2: { rustName: "volume-2", slug: "volume-loud-linear" },
  Plus: { rustName: "plus", slug: "add-linear" },
  Check: { rustName: "check", slug: "unread-linear" },
  Pin: { rustName: "pin", slug: "pin-linear" },
  Ellipsis: { rustName: "ellipsis", slug: "menu-dots-linear" },
  Eye: { rustName: "eye", slug: "eye-linear" },
  EyeOff: { rustName: "eye-off", slug: "eye-closed-linear" },
  Paperclip: { rustName: "paperclip", slug: "paperclip-linear" },
  Settings: { rustName: "settings", slug: "settings-linear" },
  Blocks: { rustName: "blocks", slug: "widget-2-linear" },
  CalendarClock: { rustName: "calendar-clock", slug: "alarm-linear" },
  FileText: { rustName: "file-text", slug: "document-text-linear" },
  ListChecks: { rustName: "list-checks", slug: "checklist-minimalistic-linear" },
  Search: { rustName: "search", slug: "magnifier-linear" },
  PenLine: { rustName: "pen-line", slug: "pen-2-linear" },
  Mic: { rustName: "mic", slug: "microphone-3-linear" },
  ExternalLink: { rustName: "external-link", slug: "square-arrow-right-up-linear" },
};

/** Bot avatar icons in picker order (`BOT_ICONS` in `icons.ts` & `native/src/avatars.rs`). */
export const SOLAR_AVATAR_SLUGS: ReadonlyArray<readonly [name: string, slug: string]> = [
  ["bot", "bot-linear"],
  ["search", "magnifier-linear"],
  ["pen", "pen-2-linear"],
  ["code", "code-2-linear"],
  ["terminal", "programming-linear"],
  ["folder", "folder-linear"],
  ["compass", "compass-linear"],
  ["brain", "brain-linear"],
  ["book", "book-2-linear"],
  ["bug", "bug-linear"],
  ["chart", "graph-up-linear"],
  ["data", "database-linear"],
  ["globe", "global-linear"],
  ["shield", "shield-linear"],
  ["wrench", "wrench-linear"],
  ["rocket", "rocket-linear"],
  ["flask", "flask-linear"],
  ["mail", "letter-linear"],
  ["calendar", "calendar-linear"],
  ["camera", "camera-linear"],
  ["music", "music-note-2-linear"],
  ["sprout", "sprout-linear"],
  ["leaf", "leaf-linear"],
  ["zap", "bolt-linear"],
  ["key", "key-linear"],
];
