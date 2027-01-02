import { useEffect, useState } from "react";
import { listen, request } from "./service.ts";
import type { Bot } from "./types.ts";
import { useConnection } from "./useConnection.ts";

/** What each bot has of one kind (`list_skills` or `list_connectors`), read again when any bot's list changes. */
export function usePerBot<T>(bots: Bot[], command: string, key: string, changed: string) {
  const [lists, setLists] = useState<{ bot: string; items: T[] }[]>([]);
  const [error, setError] = useState("");
  const connection = useConnection();
  const ids = bots.map((b) => b.id).join();
  useEffect(() => {
    let gone = false;
    let seq = 0;
    const load = () => {
      const mine = ++seq;
      return Promise.all(bots.map((b) => request<Record<string, T[]>>(command, { bot: b.id }).then((d) => ({ bot: b.id, items: d[key] })))).then(
        (all) => {
          if (gone || mine !== seq) return;
          setLists(all);
          setError("");
        },
        (e: Error) => {
          if (gone || mine !== seq) return;
          setError(e.message);
        },
      );
    };
    void load();
    const stop = listen((frame) => {
      if (frame.type === changed) void load();
    });
    return () => {
      gone = true;
      stop();
    };
  }, [ids, command, key, changed, connection]);
  return { lists, error };
}
