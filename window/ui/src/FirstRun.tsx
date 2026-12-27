import { useEffect, useRef, useState } from "react";
import { chatgptActions, type ChatGptSign, IF_REFUSED, signInError } from "./chatgpt.ts";
import { ChatGptActions } from "./ChatGptActions.tsx";
import { inShell, listen, request } from "./service.ts";
import { FIRST_BOT, needsProvider, type Provider } from "./firstRun.ts";
import type { Bot } from "./types.ts";

/**
 * Whether no model can be reached yet: neither ChatGPT nor a model server. `undefined` until the
 * service has said, and for good on another device, which may not read the sign-in. `refresh`
 * asks again (saving a model server sends no frame); `reload` does too, when it changes.
 */
export function useNeedsProvider(reload: string): [boolean | undefined, () => void] {
  const [needed, setNeeded] = useState<boolean>();
  const [again, setAgain] = useState(0);
  useEffect(() => {
    if (!inShell) return;
    let gone = false;
    let latest = 0;
    const load = () => {
      const mine = ++latest;
      return Promise.all([request<{ signedIn: boolean }>("get_chatgpt"), request<Provider>("get_provider")]).then(
        ([chatgpt, provider]) => {
          if (gone || mine !== latest) return;
          setNeeded(needsProvider(chatgpt.signedIn, provider));
        },
        () => {},
      );
    };
    void load();
    const stop = listen((frame) => frame.type === "chatgpt_changed" && void load());
    return () => {
      gone = true;
      stop();
    };
  }, [reload, again]);
  return [needed, () => setAgain((n) => n + 1)];
}

/**
 * The first screen of a new install: the sign-in, and "Set up later". It stays mounted while the
 * person signs in, so it sees `needed` end and makes the first bot (when there is none), then
 * says which to open.
 */
export function FirstRun({ needed, hasBots, refresh, later, opened }: {
  needed: boolean | undefined;
  hasBots: boolean;
  refresh: () => void;
  later: () => void;
  opened: (bot: string, message: string) => void;
}) {
  const [url, setUrl] = useState("");
  const [key, setKey] = useState("");
  const [model, setModel] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const wasNeeded = useRef(false);
  const creating = useRef(false);
  const busyRef = useRef(false);
  // The model of a model server, kept until the bot it is for exists.
  const chosen = useRef("");
  const gone = useRef(false);
  useEffect(() => {
    gone.current = false;
    return () => {
      gone.current = true;
    };
  }, []);
  const [sign, setSign] = useState<ChatGptSign>({ signedIn: false });
  useEffect(() => {
    const load = () => request<ChatGptSign>("get_chatgpt").then(setSign, () => {});
    if (needed) void load();
    return listen((frame) => {
      // `connected`: a service that restarted sends no news of the wait it lost.
      if (frame.type === "chatgpt_changed") setError(signInError(frame));
      else if (frame.type !== "connected") return;
      void load();
    });
  }, [needed]);
  useEffect(() => {
    const signedIn = wasNeeded.current && needed === false;
    wasNeeded.current = needed === true;
    if (!signedIn || hasBots || creating.current) return;
    creating.current = true;
    void (async () => {
      const { bot } = await request<{ bot: Bot }>("create_bot", { name: FIRST_BOT.name });
      await request("set_bot", { bot: bot.id, instructions: FIRST_BOT.purpose, avatar: FIRST_BOT.avatar });
      if (chosen.current) await request("set_model", { bot: bot.id, model: chosen.current });
      if (!gone.current) opened(bot.id, FIRST_BOT.message);
    })().catch((e: Error) => {
      creating.current = false;
      if (!gone.current) setError(e.message);
    });
  }, [needed]);
  // Signed in: the screen is gone, but a failure while making the bot is still said.
  if (!needed) {
    return error ? (
      <p className="banner error actions" role="alert">
        {error}
        <button type="button" className="small" onClick={() => setError("")}>Dismiss</button>
      </p>
    ) : null;
  }
  const run = (p: Promise<unknown>) =>
    p.then(
      () => {
        if (!gone.current) setError("");
      },
      (e: Error) => {
        if (!gone.current) setError(e.message);
      },
    );
  const actions = chatgptActions(sign);
  return (
    <section className="first-run" aria-label="First run">
      <h1>Welcome to Bate</h1>
      <p>Sign in, and Bate makes your first bot to talk to. The sign-in happens in your browser.</p>
      {actions.waiting.length > 0 && <p role="status">Waiting for your browser…</p>}
      {actions.waiting.length > 0 && sign.reusing && <p className="note">{IF_REFUSED}</p>}
      <div className="actions">
        <ChatGptActions actions={actions.waiting.length ? actions.waiting : actions.sign} url={sign.signingIn} short={actions.waiting.length > 0} run={run} />
      </div>
      <details>
        <summary>Use a model server instead</summary>
        <form
          className="fields stack"
          onSubmit={(e) => {
            e.preventDefault();
            if (busyRef.current) return;
            busyRef.current = true;
            setBusy(true);
            chosen.current = model.trim();
            void run(request("set_provider", { url: url.trim(), key: key.trim() }).then(refresh)).finally(() => {
              busyRef.current = false;
              if (!gone.current) setBusy(false);
            });
          }}
        >
          <label>URL <input required placeholder="http://127.0.0.1:1234/v1" value={url} onChange={(e) => setUrl(e.target.value)} /></label>
          <label>Model <input required placeholder="the model's name" value={model} onChange={(e) => setModel(e.target.value)} /></label>
          <label>API key <input type="password" placeholder="optional" value={key} onChange={(e) => setKey(e.target.value)} /></label>
          <button disabled={busy}>Use this server</button>
        </form>
      </details>
      <button className="ghost" onClick={later}>Set up later</button>
      {error && <p className="error" role="alert">{error}</p>}
    </section>
  );
}
