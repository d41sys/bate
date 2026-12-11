// A bot's file in the page: its own origin (`botfile:`, no `allow-same-origin`), so it reaches
// neither the page nor the page's calls to the service; the shell's policy keeps it offline.
export const SANDBOX = "allow-scripts";

const BOT_ID = /^[A-Za-z0-9]+$/;

/** Safe `botfile://localhost/<bot>/<path>?nonce=<nonce>` URL, or `"about:blank"` when `bot` or `path` is invalid. */
export function fileUrl(bot: string, path: string, nonce: string): string {
  if (!BOT_ID.test(bot) || !path || path.includes("\\") || path.includes("\0")) return "about:blank";
  const segments = path.split("/");
  if (segments.some((s) => s.length === 0 || s.startsWith("."))) return "about:blank";
  return `botfile://localhost/${bot}/${segments.map(encodeURIComponent).join("/")}?nonce=${encodeURIComponent(nonce)}`;
}
