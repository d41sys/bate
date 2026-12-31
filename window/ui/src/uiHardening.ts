const CHANNEL_NAMES: Record<string, string> = { telegram: "Telegram", discord: "Discord", slack: "Slack" };

/** Allows only http: and https: URLs from catalog metadata before rendering an external link. */
export function safeHomeUrl(home: string): string | undefined {
  try {
    const url = new URL(home);
    return url.protocol === "http:" || url.protocol === "https:" ? url.href : undefined;
  } catch {
    return undefined;
  }
}

/** Keeps the current ticked selection on whole-operation failure, or narrows to per-item failures. */
export function nextTickedAfterFailure(current: string[], failed: { id: string }[]): string[] {
  const failedIds = failed.map((f) => f.id).filter(Boolean);
  return failedIds.length > 0 ? failedIds : current;
}

/** Display name for a channel kind, falling back to the raw kind when unknown. */
export const channelName = (kind: string): string => (Object.hasOwn(CHANNEL_NAMES, kind) ? CHANNEL_NAMES[kind] : kind);
