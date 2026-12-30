import { useEffect, useState } from "react";
import { carriedCard, type Carried } from "./chat.ts";
import { when } from "./conversations.ts";
import { Revealed } from "./Reveal.tsx";
import { listen, request } from "./service.ts";
import type { Bot } from "./types.ts";

/** The acceptance command of a hand-off: `state` is none until the worker has done. `note`: how it failed, or why it was not run. */
type Check = { command: string; state: "asking" | "running" | "retry" | "passed" | "failed" | "not_run" | null; note: string; output: string };
type Mail = { seq: number; from: string; to: string; text: string; state: "waiting" | "working" | "answered"; answer?: string; error?: string; atMs: number; check?: Check };
const STATE = { waiting: "Waiting", working: "In progress", answered: "Answered" };
/** Answered with a reason instead of an answer: the other bot failed, or the message was cancelled. */
const failed = (m: Mail) => m.state === "answered" && !!m.error;
const CHECK = { asking: "Waiting for you", running: "Running", retry: "Failed, the bot tries again", passed: "Passed", failed: "Failed", not_run: "Not run" };

/** The command that tests the work, shown in both bots' lists: its state in the summary, the whole command and what it printed once opened. */
function CheckLine({ c }: { c: Check }) {
  const state = c.state ? CHECK[c.state] : "Not run yet";
  const line = c.command.split("\n")[0];
  return (
    <details className="check">
      <summary className={c.state === "failed" ? "error" : undefined}>Check: <code>{line.length > 60 ? `${line.slice(0, 59)}…` : line}</code>, {state}</summary>
      <pre><Revealed text={c.command} /></pre>
      {c.note && <small>{c.note}</small>}
      {c.output.trim() && <pre>{c.output}</pre>}
    </details>
  );
}

/** The messages the prompts of an open conversation carry, by number, however old. */
export function useCarried(bot: string, seqs: number[]): ReadonlyMap<number, Carried> {
  const [mail, setMail] = useState<ReadonlyMap<number, Carried>>(new Map());
  const asked = seqs.join();
  useEffect(() => {
    if (!asked) return;
    let gone = false;
    let latest = 0;
    const load = () => {
      const mine = ++latest;
      // A list that cannot be read leaves the cards quiet; the line above the chat says why.
      request<{ mail: Carried[] }>("list_mail", { bot, seqs: asked.split(",").map(Number) }).then(
        (d) => {
          if (!gone && mine === latest) setMail(new Map(d.mail.map((m) => [m.seq, m])));
        },
        () => {},
      );
    };
    load();
    const stop = listen((frame) => {
      if (frame.type === "mail_changed" || frame.type === "bots_changed") load();
    });
    return () => {
      gone = true;
      stop();
    };
  }, [bot, asked]);
  return mail;
}

/** Where a prompt another bot caused stands in the chat: who asked or answered, never the text the engine reads. */
export function CarriedPrompt({ answer, mail, bots, go }: { answer: boolean; mail?: Carried; bots: Bot[]; go: (bot: string, conversation: string) => void }) {
  const card = carriedCard(answer, mail, (id) => bots.find((b) => b.id === id)?.name ?? "(deleted bot)");
  if (!mail) return <div className="carried note" role="group" aria-label={card.title}>{card.title}</div>;
  const { open } = card;
  return (
    <div className="carried" role="group" aria-label={card.title}>
      <div className="carried-head">
        <strong>{card.title}</strong>
        {card.state && <span className={card.bad ? "badge" : "badge quiet"}>{card.state}</span>}
        {card.atMs !== undefined && <time className="note" dateTime={new Date(card.atMs).toISOString()}>{when(card.atMs)}</time>}
      </div>
      {card.words !== undefined && <div className="words">{card.words}</div>}
      {card.rest && <small className="note">What was still open was cancelled.</small>}
      {card.back !== undefined && (
        <details>
          <summary>What came back</summary>
          <div className="words">{card.back}</div>
        </details>
      )}
      {open && <button type="button" className="small" onClick={() => go(open.bot, open.conversation)}>{open.label}</button>}
    </div>
  );
}

/** Messages between this bot and other bots: what waits, what is in progress, what was answered or got no answer. */
export function Mail({ bot, bots }: { bot: string; bots: Bot[] }) {
  const [mail, setMail] = useState<Mail[]>([]);
  // `seq` is the message whose Cancel failed; none, for the list itself.
  const [error, setError] = useState<{ seq?: number; text: string }>();

  useEffect(() => {
    let gone = false;
    let latest = 0;
    const load = () => {
      const mine = ++latest;
      return request<{ mail: Mail[] }>("list_mail", { bot }).then(
        (d) => {
          if (gone || mine !== latest) return;
          setMail(d.mail);
          setError((cur) => (cur?.seq === undefined ? undefined : cur));
        },
        (e: Error) => {
          if (gone || mine !== latest) return;
          setError({ text: e.message });
        },
      );
    };
    void load();
    const stop = listen((frame) => {
      if (frame.type === "mail_changed") void load();
    });
    return () => {
      gone = true;
      stop();
    };
  }, [bot]);

  // No messages, no line: most bots never write to another.
  if (!mail.length && !error) return null;
  const name = (id: string) => bots.find((b) => b.id === id)?.name ?? "(deleted bot)";
  const cancel = (seq: number) => request("cancel_mail", { seq }).then(() => setError(undefined), (e: Error) => setError({ seq, text: e.message }));
  const open = mail.filter((m) => m.state !== "answered").length;

  return (
    <details className="banner mail">
      <summary>Messages with other bots, {open ? `${open} open` : "none open"}</summary>
      <ul className="rows">
        {mail.map((m) => {
          const title = m.from === bot ? `To ${name(m.to)}` : `From ${name(m.from)}`;
          return (
            <li key={m.seq}>
              <div className="what">
                <strong>{title}</strong>
                <span className="note">, {when(m.atMs)}</span>
                <div>{m.text.slice(0, 200)}</div>
                {m.check && <CheckLine c={m.check} />}
                {m.state === "answered" && (failed(m) ? <small className="error">No answer: {m.error}</small> : <small>Answer: {(m.answer ?? "").slice(0, 200)}</small>)}
                {error?.seq === m.seq && <small className="error" role="alert">{error.text}</small>}
              </div>
              <div className="actions">
                <span className={failed(m) ? "badge" : "badge quiet"}>{failed(m) ? "No answer" : STATE[m.state]}</span>
                {m.state === "waiting" && <button type="button" className="small" aria-label={`Cancel: ${title}`} onClick={() => cancel(m.seq)}>Cancel</button>}
              </div>
            </li>
          );
        })}
      </ul>
      {error && error.seq === undefined && <p className="error" role="alert">{error.text}</p>}
    </details>
  );
}
