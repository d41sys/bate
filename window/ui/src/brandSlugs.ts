/**
 * Catalog / connector / channel / agent id -> Simple Icons slug (or custom brand slug).
 *
 * The hand-curated half of the brand-icon pipeline (matching `d41sys/ours`'s
 * `web/lib/brand-slugs.ts`). `brandIcons.generated.ts` and
 * `native/src/brand_icons_data.rs` are produced from this file plus the
 * `simple-icons` devDependency by `scripts/build-brand-icons.mjs`, which fails
 * on any unknown slug so a typo is a build error instead of a silently missing mark.
 *
 * Bundled inline rather than fetched at render time: no third-party favicon or
 * CDN call leaks which services a user has installed. Simple Icons paths are CC0;
 * trademarks belong to their respective owners.
 */

/** MCP connector ids (`catalog/connectors.json` plus common MCP servers). */
export const CONNECTOR_BRAND_SLUGS: Readonly<Record<string, string>> = {
  airtable: "airtable",
  asana: "asana",
  atlassian: "atlassian",
  "brave-search": "brave",
  brave: "brave",
  chrome: "googlechrome",
  cloudflare: "cloudflare",
  "cloudflare-docs": "cloudflare",
  confluence: "confluence",
  datadog: "datadog",
  discord: "discord",
  docker: "docker",
  fetch: "modelcontextprotocol",
  figma: "figma",
  filesystem: "modelcontextprotocol",
  git: "git",
  github: "github",
  "google-maps": "googlemaps",
  grafana: "grafana",
  hubspot: "hubspot",
  huggingface: "huggingface",
  jira: "jira",
  kubernetes: "kubernetes",
  linear: "linear",
  mongodb: "mongodb",
  netlify: "netlify",
  notion: "notion",
  obsidian: "obsidian",
  postgres: "postgresql",
  postgresql: "postgresql",
  postman: "postman",
  redis: "redis",
  sentry: "sentry",
  "sequential-thinking": "modelcontextprotocol",
  shopify: "shopify",
  sqlite: "sqlite",
  stripe: "stripe",
  supabase: "supabase",
  telegram: "telegram",
  time: "modelcontextprotocol",
  todoist: "todoist",
  trello: "trello",
  vercel: "vercel",
  zapier: "zapier",
};

/** Messaging channel kinds (`get_channels`). */
export const CHANNEL_BRAND_SLUGS: Readonly<Record<string, string>> = {
  discord: "discord",
  matrix: "matrix",
  mattermost: "mattermost",
  slack: "slack",
  telegram: "telegram",
  whatsapp: "whatsapp",
  zulip: "zulip",
};

/** Installed ACP agent labels and adapter names (`list_agents` / `catalog/agents.json`). */
export const AGENT_BRAND_SLUGS: Readonly<Record<string, string>> = {
  anthropic: "anthropic",
  claude: "claude",
  "claude-agent-acp": "claude",
  "claude-code": "claude",
  "claude-code-acp": "claude",
  codex: "codex",
  "codex-acp": "codex",
  gemini: "googlegemini",
  "gemini-cli": "googlegemini",
  opencode: "opencode",
};

/** Unique slugs referenced across all namespaces, sorted deterministically. */
export function referencedSlugs(): string[] {
  return [
    ...new Set([
      ...Object.values(CONNECTOR_BRAND_SLUGS),
      ...Object.values(CHANNEL_BRAND_SLUGS),
      ...Object.values(AGENT_BRAND_SLUGS),
    ]),
  ].sort();
}
