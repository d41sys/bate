import { useSyncExternalStore } from "react";
import { connectionCount, listen } from "./service.ts";

const watch = (changed: () => void) =>
  listen((frame) => {
    if (frame.type === "connected") changed();
  });

/** Counts the connections to the service. An effect that loads something has it among what it depends on: it loads again on a new one, and what is typed on the screen stays. */
export const useConnection = (): number => useSyncExternalStore(watch, connectionCount);
