import { useState } from "react";
import type { Question } from "./chat.ts";
import { Revealed } from "./Reveal.tsx";
import { hasHidden, shortTarget } from "./reveal.ts";
import { inShell } from "./service.ts";

/** The service's choices, in the person's words. */
const CHOICES: Record<string, string> = { Approve: "Allow once", Conversation: "Allow in this conversation", Always: "Always", Deny: "Deny" };

/** What "Always" remembers: a grant is for this kind of action and exactly this target (PROTOCOL.md, Permissions). */
const COVERS: Record<string, string> = {
  read: "this exact path",
  write: "this exact file",
  run: "this exact command",
  connector: "this connector tool, whatever it is given",
};

/** The action of a click or a key on a web page; a page's own tool is named with its site. */
const PAGE_ACTION = /^browser_act:(?:submit:true:)?([^:]+)$/;
const DOING: Record<string, string> = { click: "clicks", click_at: "clicks", type: "typing", press: "key presses" };

/** The title as the person reads it: a number of the page's list says nothing, and `detail` says what it is. */
const titleWords = (q: Question) =>
  !q.detail ? q.title
  : /^Browser: click element \d+$/.test(q.title) ? "Click this on the page"
  : /^Browser: hover element \d+$/.test(q.title) ? "Point at this on the page"
  : q.title;

/** A permission's target as the person knows it: a site by its host, a folder by its path. */
export const named = (target: string) =>
  target
    .replace(PAGE_ACTION, (_, action: string) => `${DOING[action] ?? action} on any page`)
    .replace(/^(site:|folder:(read|write):|browser_act:call_page_tool:)/, "");

/**
 * What a bot asks, with the choices the service offered: no "Always" where it did not offer one. `keys`
 * says the first card of a chat, whose Esc and ⌘Enter do the same as Deny and Allow once. The title and
 * the target are all of what will run, and what a person cannot see in them is marked.
 */
export function QuestionCard({ q, keys, pending = false, answer }: { q: Question; keys: boolean; pending?: boolean; answer: (choice: string, secret?: string) => void }) {
  if (q.secret) return <SecretCard q={q} secret={q.secret} keys={keys} pending={pending} answer={answer} />;
  const site = q.target?.startsWith("site:") ?? false;
  const covers = site ? "any page of this site" : (COVERS[q.kind ?? ""] ?? "this exact action");
  const tip = (choice: string) =>
    choice === "Approve" ? (keys ? "Allow once (⌘Enter)" : undefined)
    : choice === "Deny" ? (keys ? "Deny (Esc)" : undefined)
    : choice === "Conversation" ? `Bate stops asking for ${covers} in this conversation only. Another conversation, a fork and a routine's run still ask. Remove it in Settings.`
    // The keys are tips; what Always covers is the tip of its button.
    : `Bate stops asking for ${covers}. The bot still asks again for anything else. Remove it in Settings.`;
  return (
    <div className="question" role="group" aria-label={titleWords(q)} aria-busy={pending || undefined}>
      <p><Revealed text={titleWords(q)} /></p>
      {q.target && !PAGE_ACTION.test(q.target) && <pre><Revealed text={named(q.target)} /></pre>}
      {q.detail && <pre><Revealed text={q.detail} /></pre>}
      {hasHidden(q.title, q.target, q.detail, q.folder, ...(q.askedBy ?? [])) && <p className="warning">Some characters here cannot be seen or change the order of the text. They are marked, like <mark className="hidden-char">U+200B</mark>. Check what you allow.</p>}
      {q.folder && <p className="note">In <code><Revealed text={q.folder} /></code></p>}
      {q.askedBy?.length ? <p className="note">Asked for by <Revealed text={q.askedBy.join(", who was asked by ")} /></p> : null}
      <div className="actions">
        {q.options.map((choice) => (
          <button
            key={choice}
            type="button"
            className={choice === "Approve" ? "primary" : choice === "Deny" ? "danger" : undefined}
            data-tip={tip(choice)}
            disabled={pending}
            onClick={() => answer(choice)}
          >
            {choice === "Always" ? <>Always allow <code>{q.target ? <Revealed text={shortTarget(named(q.target))} /> : "this action"}</code></> : CHOICES[choice] ?? choice}
          </button>
        ))}
      </div>
    </div>
  );
}

/**
 * A bot asks for a secret for one site. The value is typed here, hidden, and goes to the service in
 * `answer_secret`; it is not kept in the page after that. Only Bate's own window takes it: a device on the
 * network can refuse, not type.
 */
function SecretCard({ q, secret, keys, pending = false, answer }: { q: Question; secret: { name: string; site: string }; keys: boolean; pending?: boolean; answer: (choice: string, secret?: string) => void }) {
  const [value, setValue] = useState("");
  const save = () => {
    if (pending || !value) return;
    answer("", value);
    setValue("");
  };
  return (
    <div className="question" role="group" aria-label={q.title} aria-busy={pending || undefined}>
      <p><Revealed text={q.title} /></p>
      {hasHidden(q.title, secret.site, secret.name) && <p className="warning">Some characters here cannot be seen or change the order of the text. They are marked, like <mark className="hidden-char">U+200B</mark>.</p>}
      <p className="note">For <strong><Revealed text={secret.site} /></strong>, saved as <code><Revealed text={secret.name} /></code>. The bot never sees it: Bate types it only on that site.</p>
      {inShell ? (
        <input
          type="password"
          autoComplete="off"
          aria-label={`Secret for ${secret.site}`}
          disabled={pending}
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && save()}
        />
      ) : (
        <p className="note">Type it in Bate's own window on the Mac. Here you can only deny it.</p>
      )}
      <div className="actions">
        {inShell && <button type="button" className="primary" disabled={pending || !value} onClick={save}>Save</button>}
        <button type="button" className="danger" data-tip={keys ? "Deny (Esc)" : undefined} disabled={pending} onClick={() => answer("Deny")}>Deny</button>
      </div>
    </div>
  );
}
