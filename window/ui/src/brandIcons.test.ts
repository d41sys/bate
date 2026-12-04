import { test } from "node:test";
import assert from "node:assert/strict";
import { brandIconFor, brandInitials } from "./brandIcons.ts";

test("catalog connectors resolve to bundled brand marks with no network call", () => {
  for (const name of ["git", "linear", "notion", "sentry", "stripe", "fetch", "filesystem", "time", "sequential-thinking"]) {
    const icon = brandIconFor("connector", name);
    assert.ok(icon, `expected a bundled mark for connector ${name}`);
    assert.ok(icon.path.length > 10, `expected non-empty SVG path for ${name}`);
  }
});

test("connector lookup normalizes case, separators, and mcp affixes", () => {
  assert.equal(brandIconFor("connector", "GitHub")?.title, "GitHub");
  assert.equal(brandIconFor("connector", "mcp-linear")?.title, "Linear");
  assert.equal(brandIconFor("connector", "notion_mcp")?.title, "Notion");
  assert.equal(brandIconFor("connector", "Google Maps")?.title, "Google Maps");
});

test("channels and known agents resolve to bundled marks", () => {
  assert.equal(brandIconFor("channel", "telegram")?.title, "Telegram");
  assert.equal(brandIconFor("channel", "discord")?.title, "Discord");
  assert.equal(brandIconFor("agent", "Claude Code")?.title, "Claude");
  assert.equal(brandIconFor("agent", "claude-agent-acp")?.title, "Claude");
  assert.equal(brandIconFor("agent", "Codex")?.title, "Codex");
  assert.equal(brandIconFor("agent", "codex-acp")?.title, "Codex");
  assert.equal(brandIconFor("agent", "opencode")?.title, "opencode");
  assert.equal(brandIconFor("agent", "Gemini CLI")?.title, "Google Gemini");
});

test("unknown names and Object.prototype keys return null and fall back to initials", () => {
  assert.equal(brandIconFor("connector", "constructor"), null);
  assert.equal(brandIconFor("connector", "toString"), null);
  assert.equal(brandIconFor("connector", "my-custom-server"), null);
  assert.equal(brandInitials("Google Maps"), "GM");
  assert.equal(brandInitials("my-custom-server"), "MC");
  assert.equal(brandInitials("fetch"), "FE");
  assert.equal(brandInitials(""), "?");
});
