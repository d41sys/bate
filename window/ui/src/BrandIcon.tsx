import { brandIconFor, brandInitials, type BrandNamespace } from "./brandIcons.ts";

/**
 * Square monochrome mark in front of a connector or catalog row: the product's
 * bundled vector path when known, or a two-letter monogram when unmapped.
 *
 * Rendered inline from `brandIcons.generated.ts` (CC0 Simple Icons paths +
 * custom agent marks) — zero network requests, monochrome `currentColor` so it
 * honours Bate's neutral palette in both light and dark themes.
 */
export function BrandIcon({
  namespace,
  id,
  name,
}: {
  namespace: BrandNamespace;
  id: string;
  name: string;
}) {
  const icon = brandIconFor(namespace, id);
  return (
    <span className="brand-mark" aria-hidden="true">
      {icon ? (
        <svg viewBox="0 0 24 24" className="brand-svg" fill="currentColor" role="presentation">
          <path d={icon.path} />
        </svg>
      ) : (
        brandInitials(name)
      )}
    </span>
  );
}

/**
 * Bare monochrome brand mark with no tile — for inline labels such as Channels
 * (Telegram, Discord) and Engine agents (Claude Code, Codex, opencode, Gemini).
 * Returns `null` when unmapped so callers keep plain text without a jarring box.
 */
export function BrandGlyph({
  namespace,
  id,
}: {
  namespace: BrandNamespace;
  id: string;
}) {
  const icon = brandIconFor(namespace, id);
  if (!icon) return null;
  return (
    <svg viewBox="0 0 24 24" className="brand-glyph" fill="currentColor" role="presentation" aria-hidden="true">
      <path d={icon.path} />
    </svg>
  );
}

/** Shown once per catalog that renders third-party brand marks (same notice as `ours`). */
export function TrademarkNote() {
  return (
    <p className="note trademark">
      Product names and logos are trademarks of their respective owners, shown for identification only.
    </p>
  );
}
