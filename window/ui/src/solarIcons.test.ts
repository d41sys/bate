import { test } from "node:test";
import assert from "node:assert/strict";
import { ArrowUp, BOT_ICONS, ChevronDown, Inbox, Settings } from "./icons.ts";
import { SOLAR_AVATAR_SLUGS, SOLAR_UI_SLUGS } from "./solarSlugs.ts";

test("all configured Solar icons use linear style and stroke width 1.8", () => {
  for (const [name, entry] of Object.entries(SOLAR_UI_SLUGS)) {
    assert.ok(entry.slug.endsWith("-linear"), `${name} must use -linear slug, got ${entry.slug}`);
  }
  for (const [name, slug] of SOLAR_AVATAR_SLUGS) {
    assert.ok(slug.endsWith("-linear"), `avatar ${name} must use -linear slug, got ${slug}`);
    assert.ok(BOT_ICONS.has(name), `BOT_ICONS missing ${name}`);
  }
  assert.equal(BOT_ICONS.size, 25);
  assert.equal(BOT_ICONS.get("constructor"), undefined);

  for (const Icon of [ArrowUp, ChevronDown, Inbox, Settings]) {
    const el = Icon({ className: "extra" }) as unknown as { props: Record<string, unknown> };
    assert.equal(el.props.strokeWidth, 1.8);
    assert.equal(el.props.className, "solar extra");
    assert.equal(el.props.fill, "none");
  }
});
