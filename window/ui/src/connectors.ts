import type { Connector } from "./types.ts";

export type KvParseResult =
  | { ok: true; value: Record<string, string> }
  | { ok: false; error: string };

export type ConnectorDraft = {
  name: string;
  type: "http" | "stdio";
  url: string;
  command: string;
  args: string;
  oauth: boolean;
  clientId?: string;
  headers?: string;
  env?: string;
};

export type ConnectorPayloadResult =
  | { ok: true; connector: Connector }
  | { ok: false; error: string };

const ENV_KEY = /^[A-Za-z_][A-Za-z0-9_]*$/;
// RFC 9110 Section 5.6.2 HTTP token characters (`tchar`).
const HEADER_NAME = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const CONTROL_CHAR = /[\x00-\x1f\x7f]/;
const FORBIDDEN_KEYS = new Set(["__proto__", "constructor", "prototype"]);

/** Parses `KEY=VALUE` lines for a stdio connector's environment. */
export function parseEnvLines(text: string): KvParseResult {
  const entries: [string, string][] = [];
  const seen = new Set<string>();
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.trim() === "") continue;
    if (CONTROL_CHAR.test(line)) {
      return { ok: false, error: `Line ${i + 1}: control characters are not allowed.` };
    }
    const eq = line.indexOf("=");
    if (eq === -1) {
      return { ok: false, error: `Line ${i + 1}: use KEY=VALUE.` };
    }
    const key = line.slice(0, eq).trim();
    if (!ENV_KEY.test(key) || FORBIDDEN_KEYS.has(key.toLowerCase())) {
      return { ok: false, error: `Line ${i + 1}: invalid environment variable name "${key}".` };
    }
    if (seen.has(key)) {
      return { ok: false, error: `Line ${i + 1}: duplicate environment variable "${key}".` };
    }
    seen.add(key);
    entries.push([key, line.slice(eq + 1)]);
  }
  return { ok: true, value: Object.fromEntries(entries) };
}

/** Parses `Header-Name: value` (or `Header-Name=value`) lines for an HTTP connector. */
export function parseHeaderLines(text: string): KvParseResult {
  const entries: [string, string][] = [];
  const seen = new Set<string>();
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.trim() === "") continue;
    if (CONTROL_CHAR.test(line)) {
      return { ok: false, error: `Line ${i + 1}: control characters are not allowed.` };
    }
    const sep = line.search(/[:=]/);
    if (sep === -1) {
      return { ok: false, error: `Line ${i + 1}: use Header-Name: value.` };
    }
    const name = line.slice(0, sep).trim();
    if (!HEADER_NAME.test(name) || FORBIDDEN_KEYS.has(name.toLowerCase())) {
      return { ok: false, error: `Line ${i + 1}: invalid header name "${name}".` };
    }
    const value = line.slice(sep + 1).trim();
    if (!value) {
      return { ok: false, error: `Line ${i + 1}: header "${name}" needs a value.` };
    }
    const lower = name.toLowerCase();
    if (seen.has(lower)) {
      return { ok: false, error: `Line ${i + 1}: duplicate header "${name}".` };
    }
    seen.add(lower);
    entries.push([name, value]);
  }
  return { ok: true, value: Object.fromEntries(entries) };
}

/** Formats a key-value map as sorted lines for editing. */
export function formatKvLines(record: Record<string, string | null> | undefined, sep: "=" | ": "): string {
  if (!record) return "";
  return Object.keys(record)
    .sort()
    .map((key) => `${key}${sep}${record[key] ?? ""}`)
    .join("\n");
}

/** Returns only sorted key names (never values) for display in summaries. */
export function maskedKvSummary(record: Record<string, string | null> | undefined): string {
  if (!record) return "";
  return Object.keys(record).sort().join(", ");
}

/** Builds a validated `set_connector` payload, omitting empty `headers`, `env`, and `clientId`. */
export function buildConnectorPayload(draft: ConnectorDraft): ConnectorPayloadResult {
  const name = draft.name.trim();
  if (draft.type === "http") {
    const parsed = parseHeaderLines(draft.headers ?? "");
    if (!parsed.ok) return parsed;
    if (draft.oauth && Object.keys(parsed.value).some((k) => k.toLowerCase() === "authorization")) {
      return { ok: false, error: "With sign-in enabled, leave out the Authorization header: signing in sets it." };
    }
    const hasHeaders = Object.keys(parsed.value).length > 0;
    const clientId = (draft.clientId ?? "").trim();
    const transport: Connector["transport"] = hasHeaders
      ? { type: "http", url: draft.url.trim(), headers: parsed.value }
      : { type: "http", url: draft.url.trim() };
    return {
      ok: true,
      connector: {
        name,
        enabled: true,
        transport,
        oauth: draft.oauth,
        ...(draft.oauth && clientId ? { clientId } : {}),
      },
    };
  }

  const parsed = parseEnvLines(draft.env ?? "");
  if (!parsed.ok) return parsed;
  const hasEnv = Object.keys(parsed.value).length > 0;
  const args = draft.args.split("\n").filter(Boolean);
  const transport: Connector["transport"] = hasEnv
    ? { type: "stdio", command: draft.command.trim(), args, env: parsed.value }
    : { type: "stdio", command: draft.command.trim(), args };
  return {
    ok: true,
    connector: {
      name,
      enabled: true,
      transport,
      oauth: false,
    },
  };
}
