import { useEffect, useState } from "react";
import { BrandGlyph } from "./BrandIcon.tsx";
import { CodeBlock, Field, Problem, Saved, useSaves } from "./Form.tsx";
import { listen, request } from "./service.ts";
import { channelName } from "./uiHardening.ts";

export { channelName };

type Channel = { kind: string; hasToken: boolean; pairing: boolean; chats: { chat: string; name: string }[]; error: string | null; connected?: boolean; account?: string; allowGroups?: boolean };
type Code = { kind: string; code: string; expiresAt: number };

/** Writing to the bot from Telegram, Discord or Slack: each one's tokens, who may write, letting one more in, and groups. */
export function Channels({ bot }: { bot: string }) {
  const [channels, setChannels] = useState<Channel[]>([]);
  const [tokens, setTokens] = useState<Record<string, string>>({});
  const [code, setCode] = useState<Code>();
  const [now, setNow] = useState(Date.now());
  const [loaded, setLoaded] = useState(false);
  const { run, fail, edit, saved, error } = useSaves();
  const load = () =>
    request<{ channels: Channel[] }>("get_channels", { bot }).then((r) => (setLoaded(true), setChannels(r.channels)), (e: Error) => fail("load", e.message));
  useEffect(() => {
    void load();
    // Chats pair from their side, and a channel connects or fails on its own: the service says when.
    const stop = listen((frame) => {
      if (frame.type === "channels_changed" && frame.bot === bot) void load();
    });
    // Counts the code down.
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => (stop(), clearInterval(timer));
  }, [bot]);
  const act = (key: string, p: Promise<unknown>) => run(key, p).then(load);
  const left = code ? Math.max(0, Math.round((code.expiresAt - now) / 1000)) : 0;

  return (
    <>
      <h2>Channels</h2>
      <p>Write to this bot from a chat app. It answers when its turn ends; what it asks you is still answered here.</p>
      {!loaded && !error("load") && <p className="note">Loading…</p>}
      <Problem text={error("load")} />
      {channels.filter((c) => c.kind !== "imessage").map((c) => (
        <form
          key={c.kind}
          className="fields stack"
          onSubmit={(e) => {
            e.preventDefault();
            const app = tokens.slackApp;
            const token = tokens[c.kind];
            // Only what was typed is sent: an empty `token` would remove the channel.
            const fields = c.kind === "slack" ? { token: token || undefined, appToken: app || undefined } : { token: token ?? "" };
            act(`token-${c.kind}`, request("set_channel", { bot, kind: c.kind, ...fields }).then(() => setTokens({ ...tokens, [c.kind]: "", ...(c.kind === "slack" ? { slackApp: "" } : {}) })));
          }}
        >
          <Field id={`token-${c.kind}`} icon={<BrandGlyph namespace="channel" id={c.kind} />} label={`${channelName(c.kind)} bot token`} hint={c.hasToken ? "A saved token is never shown again; enter a new one to change it." : undefined} error={error(`token-${c.kind}`)}>
            <input type="password" autoComplete="off" value={tokens[c.kind] ?? ""} placeholder={c.hasToken ? "saved" : ""} onChange={(e) => (edit(`token-${c.kind}`), setTokens({ ...tokens, [c.kind]: e.target.value }))} />
          </Field>
          {c.kind === "slack" && (
            <Field id="token-slack-app" label="Slack app-level token">
              <input type="password" autoComplete="off" value={tokens.slackApp ?? ""} placeholder={c.hasToken ? "saved" : "xapp-…"} onChange={(e) => (edit("token-slack"), setTokens({ ...tokens, slackApp: e.target.value }))} />
            </Field>
          )}
          <div className="actions">
            <button type="submit" disabled={c.kind !== "slack" ? !tokens[c.kind]?.trim() : c.hasToken ? !tokens.slack?.trim() && !tokens.slackApp?.trim() : !tokens.slack?.trim() || !tokens.slackApp?.trim()}>Save</button>
            {c.hasToken && (
              <button type="button" aria-label={`Remove the ${channelName(c.kind)} token`} onClick={() => act(`token-${c.kind}`, request("set_channel", { bot, kind: c.kind, token: "" }))}>Remove</button>
            )}
            {c.hasToken && !(code?.kind === c.kind && c.pairing && left > 0) && (
              <button
                type="button"
                onClick={() =>
                  run(`pair-${c.kind}`, request<Omit<Code, "kind">>("pair_channel", { bot, kind: c.kind }).then((r) => (setCode({ ...r, kind: c.kind }), setNow(Date.now())))).then(load)
                }
              >
                Pair a chat
              </button>
            )}
            <Saved on={saved(`token-${c.kind}`)} />
          </div>
          <Problem text={error(`pair-${c.kind}`)} />
          {c.hasToken && code?.kind === c.kind && c.pairing && left > 0 && (
            <>
              <p>Send this code to the bot in {channelName(c.kind)} ({Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")} left):</p>
              <CodeBlock key={code.code} text={code.code} label="the pairing code" />
            </>
          )}
          <Problem text={c.error ? `${channelName(c.kind)} is not connected: ${c.error}` : undefined} />
          {c.hasToken && !c.error && <p className="note">{c.connected ? `Connected${c.account ? ` as ${c.account}` : ""}` : "Connecting…"}</p>}
          {c.hasToken && (
            <label>
              <input type="checkbox" role="switch" checked={!!c.allowGroups} onChange={(e) => act(`groups-${c.kind}`, request("set_channel", { bot, kind: c.kind, allowGroups: e.target.checked }))} /> Answers in groups when you mention it
            </label>
          )}
          <Problem text={error(`groups-${c.kind}`)} />
          {c.hasToken && !c.chats.length && <p className="note">No chat is paired yet. Choose Pair a chat, then send the code to the bot.</p>}
          {!!c.chats.length && (
            <ul className="rows">
              {c.chats.map((chat) => (
                <li key={chat.chat}>
                  <div className="what"><strong>{chat.name}</strong></div>
                  <div className="actions">
                    <button type="button" className="small" aria-label={`Remove ${chat.name}`} onClick={() => act(`chat-${c.kind}`, request("remove_chat", { bot, kind: c.kind, chat: chat.chat }))}>Remove</button>
                  </div>
                </li>
              ))}
            </ul>
          )}
          <Problem text={error(`chat-${c.kind}`)} />
        </form>
      ))}
    </>
  );
}
