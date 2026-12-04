import {
  AGENT_ICON_SLUGS,
  BRAND_ICONS,
  type BrandIconData,
  CHANNEL_ICON_SLUGS,
  CONNECTOR_ICON_SLUGS,
} from "./brandIcons.generated.ts";

export type BrandNamespace = "connector" | "channel" | "agent";

const TABLES: Record<BrandNamespace, Readonly<Record<string, string>>> = {
  connector: CONNECTOR_ICON_SLUGS,
  channel: CHANNEL_ICON_SLUGS,
  agent: AGENT_ICON_SLUGS,
};

/**
 * Candidate lookup keys for `id`, exact form first.
 *
 * Mirrors `d41sys/ours`'s `web/lib/brand-icons.ts`: handles user-renamed MCP
 * installs and adapter labels (case, spaces/underscores/dots, `mcp-`/`-mcp`
 * or `-acp` affixes).
 */
function candidateKeys(id: string): string[] {
  const raw = String(id ?? "").trim();
  if (!raw) return [];
  const lowered = raw.toLowerCase();
  const dashed = lowered.replace(/[\s_.]+/g, "-");
  const stripped = dashed
    .replace(/^mcp-/, "")
    .replace(/-mcp$/, "")
    .replace(/-acp$/, "");
  return [...new Set([raw, lowered, dashed, stripped])];
}

/** Looks up the bundled CC0/custom brand mark for `(namespace, id)`, or `null` if unmapped. */
export function brandIconFor(namespace: BrandNamespace, id: string): BrandIconData | null {
  const table = TABLES[namespace];
  for (const key of candidateKeys(id)) {
    if (!Object.hasOwn(table, key)) continue;
    const slug = table[key];
    if (slug && Object.hasOwn(BRAND_ICONS, slug)) return BRAND_ICONS[slug];
  }
  return null;
}

/**
 * Up to two initials for the monogram fallback (`"Google Maps"` -> `"GM"`,
 * `"fetch"` -> `"FE"`).
 */
export function brandInitials(name: string): string {
  const cleaned = String(name ?? "").trim();
  if (!cleaned) return "?";
  const words = cleaned.split(/[\s\-_./]+/).filter(Boolean);
  if (words.length >= 2) {
    return (words[0][0] + words[1][0]).toUpperCase();
  }
  return cleaned.slice(0, 2).toUpperCase();
}

export type { BrandIconData };
