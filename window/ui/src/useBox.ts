import { useSyncExternalStore } from "react";
import { type Box, createDrafts, type Place } from "./drafts.ts";
import { listen, request } from "./service.ts";
import { upload } from "./upload.ts";

/** The message boxes of this page, each kept while the page is open. */
export const drafts = createDrafts((place, text) => request("set_draft", { ...place, text }));

listen((frame) => {
  if (frame.type === "connected") drafts.saveAll();
});
// The last word a phone's browser gives before it stops the page.
document.addEventListener("visibilitychange", () => {
  if (document.hidden) drafts.saveAll();
});

/** What the box of `place` holds now. */
export const useBox = (place: Place): Box => useSyncExternalStore(drafts.watch, () => drafts.get(place));
export const useSending = (place: Place): boolean => useSyncExternalStore(drafts.watch, () => drafts.sending(place));

// One file at a time: the service takes only a few at once from a window.
let queue: Promise<unknown> = Promise.resolve();

/** Puts the files in the box and sends them to the bot's folder, also when another screen is shown meanwhile. */
export function attachFiles(place: Place, files: Iterable<File>): void {
  for (const file of files) {
    const id = drafts.attach(place, file.name);
    queue = queue.then(() => upload(place.bot, file)).then(
      (path) => drafts.attached(place, id, path),
      (e: Error) => drafts.failed(place, id, e.message),
    );
  }
}
