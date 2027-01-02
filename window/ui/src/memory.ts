/** A note's size as the panel shows it: bytes, then KiB. */
export function size(bytes: number): string {
  return bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} KiB`;
}

/** What a note's row is titled with: its first line that has words, without the `#` of a heading. Empty: the row shows the file name. */
export function firstLine(text: string): string {
  const line = text.split("\n").find((l) => l.replace(/^[#\s]+/, "").trim());
  return line ? line.replace(/^[#\s]+/, "").trim() : "";
}

/** The editor: `open` is the note's file name, `""` for a new note, `null` for none; `saved` is the text the service has. */
export type Editor = { open: string | null; name: string; text: string; saved: string };

/** Whether the editor holds what the service does not have. */
export const unsaved = (e: Editor): boolean => (e.open === "" ? e.name !== "" || e.text !== "" : e.open !== null && e.text !== e.saved);

/** The editor once the service has `sent`: words typed while it was on its way stay, unsaved. */
export const afterSave = (now: Editor, sent: Editor): Editor => (now.open === sent.open ? { open: sent.name, name: sent.name, text: now.text, saved: sent.text } : now);

// Typed text outlives the screen: a tab or a bot chosen meanwhile takes the screen away, not the text.
const drafts = new Map<string, Editor>();

/** Keeps the editor of one bot's or project's notes while it holds unsaved text, and lets go of it when it does not. */
export function keep(key: string, e: Editor): void {
  if (unsaved(e)) drafts.set(key, e);
  else drafts.delete(key);
}

/** The unsaved editor kept for `key`, if any. */
export const kept = (key: string): Editor | undefined => drafts.get(key);

/** Filters notes case-insensitively on file name or first preview line. */
export function filterNotes<T extends { name: string; first: string }>(notes: readonly T[], query: string): T[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...notes];
  return notes.filter((n) => n.name.toLowerCase().includes(q) || n.first.toLowerCase().includes(q));
}

/** Formats a concise summary of a forget_memory dry-run preview or completed run. */
export function forgetSummary(removedNotes: readonly string[], redactedTranscripts: number, applied: boolean): string {
  const notes = `${removedNotes.length} ${removedNotes.length === 1 ? "note" : "notes"}`;
  const entries = `${redactedTranscripts} ${redactedTranscripts === 1 ? "transcript entry" : "transcript entries"}`;
  return applied ? `Removed ${notes} and redacted ${entries}.` : `Would remove ${notes} and redact ${entries}.`;
}
