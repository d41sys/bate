import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";

const repoDir = path.resolve(import.meta.dirname, "..", "..", "..");
const tokensCss = readFileSync(path.join(import.meta.dirname, "tokens.css"), "utf8");
const designSystemDoc = readFileSync(path.join(repoDir, "docs", "design-system.md"), "utf8");
const rolesDoc = readFileSync(path.join(repoDir, "docs", "roles.md"), "utf8");
const workplacesDoc = readFileSync(path.join(repoDir, "docs", "workplaces.md"), "utf8");

type TokenMap = Readonly<Record<string, string>>;
type Colour = { readonly rgb: readonly [number, number, number]; readonly alpha: number };

const [lightBlock, restBlock = ""] = tokensCss.split("@media (prefers-color-scheme: dark)");
const readTokens = (block: string): Record<string, string> =>
  Object.fromEntries([...block.matchAll(/(--[a-z0-9-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));

const lightTokens: TokenMap = readTokens(lightBlock);
const darkTokens: TokenMap = {
  ...lightTokens,
  ...readTokens(restBlock.split("@media (prefers-reduced-motion")[0] ?? ""),
};

/** Same OKLCH -> linear sRGB conversion as `tokens.test.ts`. */
function parseColour(tokens: TokenMap, name: string): Colour {
  let value: string | undefined = tokens[name];
  while (value?.startsWith("var(")) value = tokens[value.slice(4, -1)];
  const match = value?.match(/^oklch\(([\d.]+)%\s+([\d.]+)\s+([\d.]+)(?:\s*\/\s*([\d.]+))?\)$/);
  assert.ok(match, `${name} must resolve to an oklch() colour, got ${value}`);
  const L = Number(match[1]) / 100;
  const C = Number(match[2]);
  const h = (Number(match[3]) * Math.PI) / 180;
  const a = C * Math.cos(h);
  const b = C * Math.sin(h);
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const s = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const t = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const clamp = (x: number) => Math.min(1, Math.max(0, x));
  return {
    rgb: [
      clamp(4.0767416621 * l - 3.3077115913 * s + 0.2309699292 * t),
      clamp(-1.2684380046 * l + 2.6097574011 * s - 0.3413193965 * t),
      clamp(-0.0041960863 * l - 0.7034186147 * s + 1.707614701 * t),
    ],
    alpha: match[4] === undefined ? 1 : Number(match[4]),
  };
}

function contrastRatio(tokens: TokenMap, over: string, under: string): number {
  const ground = parseColour(tokens, under).rgb;
  const top = parseColour(tokens, over);
  const seen: readonly [number, number, number] = [
    top.rgb[0] * top.alpha + ground[0] * (1 - top.alpha),
    top.rgb[1] * top.alpha + ground[1] * (1 - top.alpha),
    top.rgb[2] * top.alpha + ground[2] * (1 - top.alpha),
  ];
  const lum = (c: readonly [number, number, number]) => 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
  const l1 = lum(seen);
  const l2 = lum(ground);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

const CONTRAST_ROWS: ReadonlyMap<string, readonly [over: string, under: string]> = new Map([
  ["Text on the page", ["--fg", "--bg"]],
  ["Text on a tile or a well", ["--fg", "--bg-soft"]],
  ["Secondary text on the page", ["--fg-muted", "--bg"]],
  ["Secondary text on the ground (the sidebar)", ["--fg-muted", "--bg-side"]],
  ["Secondary text on a tile or a well", ["--fg-muted", "--bg-soft"]],
  ["Secondary text on a control's fill on a tile", ["--fg-muted", "--bg-soft-2"]],
  ["Secondary text on the chosen row", ["--fg-muted", "--bg-current"]],
  ["Text on the main button", ["--on-ink", "--ink"]],
  ["Link on the page", ["--accent", "--bg"]],
  ["Link on a tile or a well", ["--accent", "--bg-soft"]],
  ["Error text on the page", ["--danger", "--bg"]],
  ["Error text on a tile or a well", ["--danger", "--bg-soft"]],
  ["Warning text on its fill", ["--warn", "--warn-soft"]],
  ["Text on the person's message", ["--on-bubble-user", "--bubble-user"]],
  ["Text in a field", ["--fg", "--bg-field"]],
  ["Placeholder in a field", ["--fg-muted", "--bg-field"]],
  ["Track of a switch that is off, on the page", ["--border-field", "--bg"]],
  ["Track of a switch that is off, on a tile or a well", ["--border-field", "--bg-soft"]],
]);

test("docs/design-system.md contrast table matches live tokens.css ratios", () => {
  const tableMatch = designSystemDoc.match(/\|\s*Pair\s*\|\s*Light\s*\|\s*Dark\s*\|\n\s*\|---\|---\|---\|\n((?:\s*\|[^\n]+\|\n)+)/);
  assert.ok(tableMatch, "contrast table not found in docs/design-system.md");

  const lines = tableMatch[1].trim().split("\n");
  assert.equal(lines.length, CONTRAST_ROWS.size, `expected ${CONTRAST_ROWS.size} contrast rows, found ${lines.length}`);

  const seenLabels = new Set<string>();
  for (const line of lines) {
    const cells = line.trim().split("|").slice(1, -1).map((cell) => cell.trim());
    assert.equal(cells.length, 3, `malformed contrast row: ${line}`);
    const [label, lightText, darkText] = cells;
    const pair = CONTRAST_ROWS.get(label);
    assert.ok(pair, `unmapped contrast row label: ${label}`);
    seenLabels.add(label);

    const documentedLight = Number(lightText);
    const documentedDark = Number(darkText);
    assert.ok(Number.isFinite(documentedLight), `invalid light ratio for "${label}": ${lightText}`);
    assert.ok(Number.isFinite(documentedDark), `invalid dark ratio for "${label}": ${darkText}`);

    const actualLight = contrastRatio(lightTokens, pair[0], pair[1]);
    const actualDark = contrastRatio(darkTokens, pair[0], pair[1]);
    assert.ok(
      Math.abs(documentedLight - actualLight) <= 0.1,
      `light ratio drift for "${label}" (${pair[0]} on ${pair[1]}): doc=${documentedLight}, actual=${actualLight.toFixed(2)}`,
    );
    assert.ok(
      Math.abs(documentedDark - actualDark) <= 0.1,
      `dark ratio drift for "${label}" (${pair[0]} on ${pair[1]}): doc=${documentedDark}, actual=${actualDark.toFixed(2)}`,
    );
  }
  assert.equal(seenLabels.size, CONTRAST_ROWS.size, "contrast table must not duplicate rows");
});

test("docs/design-system.md documents --qr-fg and has no stale Lucide references", () => {
  assert.match(designSystemDoc, /`--qr-fg`/, "docs/design-system.md must document --qr-fg");
  assert.doesNotMatch(designSystemDoc, /lucide-react/i, "docs/design-system.md must not reference removed lucide-react");
  assert.doesNotMatch(designSystemDoc, /svg\.lucide/i, "docs/design-system.md must not reference removed svg.lucide");
});

test("docs/roles.md lists all 7 EFFORTS and docs/workplaces.md uses Add-ons, Workplaces", () => {
  const effortRow = rolesDoc.split("\n").find((line) => line.startsWith("| `effort` |"));
  assert.ok(effortRow, "effort row not found in docs/roles.md");
  for (const effort of ["off", "minimal", "low", "medium", "high", "xhigh", "max"]) {
    assert.match(effortRow, new RegExp(`\`${effort}\``), `docs/roles.md effort row missing \`${effort}\``);
  }
  assert.doesNotMatch(
    workplacesDoc,
    /Workplaces in the sidebar/i,
    "docs/workplaces.md must refer to Add-ons, Workplaces rather than Workplaces in the sidebar",
  );
  assert.match(workplacesDoc, /Add-ons, Workplaces/, "docs/workplaces.md must mention Add-ons, Workplaces");
});
