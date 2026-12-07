import type { NormalizedFrameSection, NoticeMetric, SurfacePart } from "./types.ts";

/** Items asked for at a time; the service never sends more than 500 whatever is asked. */
export const PART = 100;

const MAX_FIELD_CHARS = 4_000;
const MAX_ITEMS = 200;
const MAX_SECTIONS = 64;

export type NormalizedSeverity = {
  level: "info" | "warn" | "error" | "ok";
  label: "Notice" | "Warning" | "Error" | "Done";
  className: `surface-severity ${"info" | "warn" | "error" | "ok"}`;
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function bounded(text: string): string {
  if (text.length <= MAX_FIELD_CHARS) return text;
  const chars = Array.from(text);
  return chars.length > MAX_FIELD_CHARS ? `${chars.slice(0, MAX_FIELD_CHARS).join("")}…` : text;
}

function optText(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? bounded(value) : undefined;
}

function valueText(value: unknown): string {
  if (value === null || value === undefined) return "";
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  try {
    return JSON.stringify(value) ?? "";
  } catch {
    return "";
  }
}

function parsePairs(raw: unknown): [string, string][] {
  if (Array.isArray(raw)) {
    const pairs: [string, string][] = [];
    for (const item of raw.slice(0, MAX_ITEMS)) {
      if (isRecord(item)) {
        const key = typeof item.key === "string" ? item.key : typeof item.label === "string" ? item.label : "";
        const val = valueText(item.value);
        if (key.length > 0 || val.length > 0) pairs.push([bounded(key), bounded(val)]);
      } else if (Array.isArray(item) && item.length >= 2) {
        const key = valueText(item[0]);
        const val = valueText(item[1]);
        if (key.length > 0 || val.length > 0) pairs.push([bounded(key), bounded(val)]);
      }
    }
    return pairs;
  }
  if (isRecord(raw)) {
    return Object.entries(raw)
      .slice(0, MAX_ITEMS)
      .map(([k, v]) => [bounded(k), bounded(valueText(v))]);
  }
  return [];
}

/** Whitelists untrusted notice severity strings to a fixed level, display label, and CSS class. */
export function normalizeNoticeSeverity(severity: unknown): NormalizedSeverity {
  const key = typeof severity === "string" ? severity.trim().toLowerCase() : "";
  switch (key) {
    case "warn":
    case "warning":
      return { level: "warn", label: "Warning", className: "surface-severity warn" };
    case "error":
    case "danger":
    case "critical":
      return { level: "error", label: "Error", className: "surface-severity error" };
    case "ok":
    case "success":
      return { level: "ok", label: "Done", className: "surface-severity ok" };
    case "info":
    default:
      return { level: "info", label: "Notice", className: "surface-severity info" };
  }
}

/** Normalizes untrusted notice metrics into bounded `{ label, value }` rows. */
export function normalizeNoticeMetrics(raw: unknown): NoticeMetric[] {
  return parsePairs(raw).map(([label, value]) => ({ label, value }));
}

/** Normalizes one untrusted frame section into a canonical plain-text shape, or `null` when unknown. */
export function normalizeFrameSection(raw: unknown): NormalizedFrameSection | null {
  if (!isRecord(raw)) return null;
  const kind = typeof raw.kind === "string" ? raw.kind : typeof raw.type === "string" ? raw.type : "";
  const title = optText(raw.title) ?? optText(raw.heading);
  switch (kind) {
    case "keyValue":
    case "key_value":
    case "kv": {
      const source = raw.items !== undefined && raw.items !== null ? raw.items : raw.entries;
      const items = parsePairs(source).map(([key, value]) => ({ key, value }));
      return { kind: "keyValue", ...(title ? { title } : {}), items };
    }
    case "list": {
      const items = Array.isArray(raw.items)
        ? raw.items.slice(0, MAX_ITEMS).map((item) => bounded(valueText(item)))
        : [];
      return { kind: "list", ...(title ? { title } : {}), items };
    }
    case "progress": {
      const label = optText(raw.label);
      const value = typeof raw.value === "number" && Number.isFinite(raw.value) ? raw.value : 0;
      const max = typeof raw.max === "number" && Number.isFinite(raw.max) && raw.max > 0 ? raw.max : undefined;
      return {
        kind: "progress",
        ...(title ? { title } : {}),
        ...(label ? { label } : {}),
        value,
        ...(max !== undefined ? { max } : {}),
      };
    }
    case "markdown":
    case "text": {
      const text = typeof raw.text === "string" ? bounded(raw.text) : typeof raw.body === "string" ? bounded(raw.body) : "";
      return { kind: "markdown", ...(title ? { title } : {}), text };
    }
    default:
      return null;
  }
}

/** Normalizes a frame's `sections` field, guarding non-array payloads and dropping unknown kinds safely. */
export function normalizeFrameSections(raw: unknown): NormalizedFrameSection[] {
  if (!Array.isArray(raw)) return [];
  const sections: NormalizedFrameSection[] = [];
  for (const entry of raw.slice(0, MAX_SECTIONS)) {
    const normalized = normalizeFrameSection(entry);
    if (normalized) sections.push(normalized);
  }
  return sections;
}

export function progressRatio(value: number, max = 100): { value: number; max: number; percent: number } {
  const safeMax = Number.isFinite(max) && max > 0 ? max : 100;
  const safeVal = Number.isFinite(value) ? Math.min(safeMax, Math.max(0, value)) : 0;
  return { value: safeVal, max: safeMax, percent: Math.round((safeVal / safeMax) * 100) };
}

export function count(p: SurfacePart): number {
  switch (p.kind) {
    case "table":
      return Array.isArray(p.rows) ? p.rows.length : 0;
    case "tree":
      return Array.isArray(p.nodes) ? p.nodes.length : 0;
    case "code":
      return Array.isArray(p.lines) ? p.lines.length : 0;
    case "notice":
      return 1;
    case "frame":
      return normalizeFrameSections(p.sections).length;
    default: {
      const _exhaustive: never = p;
      void _exhaustive;
      return 0;
    }
  }
}

const offsetOf = (p: SurfacePart): number => p.offset ?? 0;
const totalOf = (p: SurfacePart): number => p.total ?? count(p);

/** "101 to 200 of 1200". */
export function range(p: SurfacePart): string {
  const n = count(p);
  const offset = offsetOf(p);
  const total = totalOf(p);
  return n === 0 ? "Nothing here" : `${offset + 1} to ${offset + n} of ${total}`;
}

/** Where the next part begins, if there is one. */
export const nextOffset = (p: SurfacePart): number | undefined => {
  const end = offsetOf(p) + count(p);
  return end < totalOf(p) ? end : undefined;
};

/** Where the part before begins, if there is one. */
export const prevOffset = (p: SurfacePart): number | undefined => {
  const offset = offsetOf(p);
  return offset > 0 ? Math.max(0, offset - PART) : undefined;
};

/** Where to look instead when the content shrank under the part that was open: its last part. */
export const clampOffset = (p: SurfacePart): number => {
  const offset = offsetOf(p);
  const total = totalOf(p);
  return count(p) === 0 && offset > 0 ? Math.max(0, Math.floor((total - 1) / PART) * PART) : offset;
};

/** The nodes that show: those not under a collapsed node (the next nodes that are deeper than it). */
export function visibleNodes(nodes: { id: string; depth: number }[], collapsed: ReadonlySet<string>) {
  const shown: { index: number; hasChildren: boolean }[] = [];
  let hiddenBelow = Infinity;
  nodes.forEach((n, index) => {
    if (n.depth > hiddenBelow) return;
    hiddenBelow = Infinity;
    shown.push({ index, hasChildren: (nodes[index + 1]?.depth ?? 0) > n.depth });
    if (collapsed.has(n.id)) hiddenBelow = n.depth;
  });
  return shown;
}
