import type { SurfacePart } from "./types.ts";

/** Items asked for at a time; the service never sends more than 500 whatever is asked. */
export const PART = 100;

export function count(p: SurfacePart): number {
  switch (p.kind) {
    case "table":
      return p.rows.length;
    case "tree":
      return p.nodes.length;
    case "code":
      return p.lines.length;
    case "notice":
      return 1;
    case "frame":
      return p.sections.length;
    default: {
      const _exhaustive: never = p;
      return _exhaustive;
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
