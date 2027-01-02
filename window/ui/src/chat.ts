// A bot's transcript entries (PROTOCOL.md, "Transcript") turned into what the chat shows.
import { midnight } from "./times.ts";

export type Entry =
  | { type: "session"; session: string }
  // `mode` is left out for `act`.
  | { type: "prompt"; nonce: string; text: string; mode?: Mode }
  | { type: "turn_start"; nonce: string }
  | { type: "text" | "thinking"; delta: string }
  | { type: "tool_start"; call: string; tool: string; args: unknown }
  | { type: "tool_end"; call: string; output: string; isError: boolean; undo?: string }
  // The person undid the change the call `undo` names (`undo_change`).
  | { type: "undone"; undo: string }
  | ({ type: "question" } & Question)
  | { type: "retry"; attempt: number; of: number; waitMs: number; error: string }
  | { type: "fallback"; from: string; to: string; error: string }
  // `interrupted`: the service stopped in the middle of the turn, which ran in `mode`.
  | { type: "turn_end"; reason: string; error?: string; interrupted?: Interrupted }
  | { type: "steered"; text: string }
  // Something the service says of the conversation, such as why a waiting prompt was not run.
  | { type: "notice"; text: string }
  // What the check of the bot's answer said; `note` is the check's own words.
  | { type: "checked"; result: CheckResult; note: string; by?: string }
  // The pages the reply of a turn that used the web rests on.
  | { type: "sources"; sources: Source[] }
  | { type: "fork"; nonce: string }
  // How full the model is: `used` tokens of the `size` it holds.
  | { type: "context"; used: number; size: number }
  // The pictures a call's result held, for the Mac's window.
  | { type: "tool_pictures"; call: string; frames: string[] }
  // A picture the call made, kept at `path` in the bot's folder.
  | { type: "picture"; call: string; path: string; width: number; height: number }
  // A sub-agent at work: its calls' ids begin with `calls`, and `call` is the one that started it.
  | { type: "agent_start"; agent: string; parent?: string; call: string; calls: string; task: string; model?: string; readOnly?: boolean }
  | { type: "agent_end"; agent: string; state: "done" | "failed" | "stopped"; tokens: number; rounds: number; error?: string }
  // What only the Mac's window can act on: a brief's actions, a routine a bot proposed.
  | { type: "brief_card"; id: string; title: string }
  | { type: "routine_card"; id: string; status: string }
  // What was kept of the messages a rewind left behind.
  | { type: "rewind_lesson"; lesson: string }
  // What a routine's run says to the service and to the routines that wait on it.
  | { type: "silent" | "structured_output" };

export type Mode = "act" | "plan" | "read_only";
export type Interrupted = { mode: Mode };

/** Whether Continue is offered: a run that only read, since nobody started it, is not gone on with by a turn that may act. */
export const goesOn = (interrupted?: Interrupted) => !interrupted || interrupted.mode === "act" || interrupted.mode === "plan";

/** What Continue says to a bot whose turn was interrupted. */
export const GO_ON = "Continue. You were interrupted: look first at what you have already done, and do not repeat an action that may have been done.";

/** `failed`: the bot goes on with the notes; `not_passed`: the last check allowed found something; `not_checked`: it could not be made. */
export type CheckResult = "passed" | "failed" | "not_passed" | "not_checked";

/** A page a reply rests on; `title` is empty when the page gave none. */
export type Source = { title: string; url: string };

/** The site of an address, as a person says it. */
export const siteOf = (url: string) => url.replace(/^https?:\/\/(www\.)?/i, "").split(/[/?#\\]/)[0];

/** An entry as the service numbers it; `at` is when it was written, in milliseconds. */
export type Row = { seq: number; at?: number; entry: Entry };

/** `id` is the `seq` of the entry that began the item: it stays when older items come in front. */
export type Item = { id: number } & (
  // `past`: left behind by a fork. The bot no longer has it, so it is for reading only.
  // `at`: when it was sent; `began`: when the turn that answers it began; `took`: how long that turn took, once it ended.
  // `onlyReads`: a run nobody started, that only reads: it is not sent again, or gone on with, as a turn that may act.
  | { kind: "user"; text: string; nonce: string; onlyReads?: true; past?: boolean; at?: number; began?: number; took?: number }
  | { kind: "reply"; text: string }
  | { kind: "thinking"; text: string }
  // `undo`: the id of the copy a write or edit kept, which Undo names; `undone`: the person used it.
  | { kind: "tool"; call: string; tool: string; args: unknown; output?: string; isError?: boolean; undo?: string; undone?: boolean }
  | { kind: "picture"; path: string; width: number; height: number }
  | { kind: "ended"; reason: string; error?: string; interrupted?: Interrupted }
  // A message the user put into the running turn; the bot saw it at this point.
  | { kind: "steered"; text: string }
  | { kind: "notice"; text: string }
  | { kind: "checked"; result: CheckResult; note: string; by?: string }
  | { kind: "sources"; sources: Source[] }
  | { kind: "retrying"; attempt: number; of: number; waitMs: number; error: string }
  | { kind: "fallback"; from: string; to: string; error: string }
  | { kind: "forked" }
);

export type Question = {
  question: string;
  title: string;
  options: string[];
  kind?: string;
  target?: string;
  /** More of what would be done, to read before answering: a note's text. */
  detail?: string;
  /** Set when the bot asks the person to type a secret: the name it will use and the site's host (the service made it). */
  secret?: { name: string; site: string };
  /** Where a file or a command would act: the bot's folder, or its project's. */
  folder?: string;
  /** The bots that asked for the work the question is about, nearest first. Absent for the user's own. */
  askedBy?: string[];
};

type Said = Extract<Item, { kind: "user" }>;

/** Changes the newest message of the person's that `is` holds for. */
function mark(items: Item[], is: (said: Said) => boolean, change: (said: Said) => Partial<Said>) {
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i];
    if (item.kind === "user" && is(item)) {
      items[i] = { ...item, ...change(item) };
      return;
    }
  }
}

/** How full the model is, as the newest `context` entry says; none when the engine has not said. */
export type Fullness = { used: number; size: number };
export function fullness(rows: Row[]): Fullness | undefined {
  for (let i = rows.length - 1; i >= 0; i--) {
    const entry = rows[i].entry;
    if (entry.type === "context" && entry.size > 0) return { used: entry.used, size: entry.size };
  }
}

const thousands = (n: number) => (n >= 1_000_000 ? `${Math.round(n / 100_000) / 10}M` : n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));

/** The meter's share, 0 to 1, and its words. Bate's engine summarises the older messages past 80%; an installed `agent` makes room its own way. */
export function fullnessText({ used, size }: Fullness, agent = false): { part: number; text: string } {
  const part = Math.min(1, used / size);
  return { part, text: `Context ${Math.round(part * 100)}% full: ${thousands(used)} of ${thousands(size)} tokens.${agent ? "" : " Past 80% the bot summarises the older messages."}` };
}

/** The messages of the person's that are the first of their day: they say the day too. */
export function dayStarts(items: Item[]): Set<number> {
  const starts = new Set<number>();
  let last: number | undefined;
  for (const item of items) {
    if (item.kind !== "user" || item.at === undefined) continue;
    const day = midnight(item.at);
    if (day !== last) starts.add(item.id);
    last = day;
  }
  return starts;
}

/** Puts one more entry into `items`, in place. Text and thinking deltas join the item they continue. */
function put(items: Item[], { seq: id, at, entry }: Row) {
  const last = items[items.length - 1];
  switch (entry.type) {
    case "prompt":
      items.push({ id, kind: "user", text: entry.text, nonce: entry.nonce, ...(entry.mode === "read_only" && { onlyReads: true }), ...(at !== undefined && { at }) });
      break;
    case "turn_start":
      if (at !== undefined) mark(items, (said) => said.nonce === entry.nonce, () => ({ began: at }));
      break;
    case "steered":
      items.push({ id, kind: "steered", text: entry.text });
      break;
    case "checked":
      items.push({ id, kind: "checked", result: entry.result, note: entry.note, by: entry.by });
      break;
    case "sources":
      items.push({ id, kind: "sources", sources: entry.sources });
      break;
    case "text":
    case "thinking": {
      const kind = entry.type === "text" ? "reply" : "thinking";
      if (last?.kind === kind) items[items.length - 1] = { id: last.id, kind, text: last.text + entry.delta };
      else items.push({ id, kind, text: entry.delta });
      break;
    }
    case "tool_start":
      // A newer plan takes the place of the same agent's older one in this turn: one checklist, kept current.
      if (entry.tool === "plan") {
        for (let i = items.length - 1; i >= 0 && items[i].kind !== "user"; i--) {
          const item = items[i];
          if (item.kind === "tool" && item.tool === "plan" && scope(item.call) === scope(entry.call)) {
            items.splice(i, 1);
            break;
          }
        }
      }
      items.push({ id, kind: "tool", call: entry.call, tool: entry.tool, args: entry.args });
      break;
    case "tool_end": {
      // Its start is near the end.
      for (let i = items.length - 1; i >= 0; i--) {
        const item = items[i];
        if (item.kind === "tool" && item.call === entry.call) {
          items[i] = { ...item, output: entry.output, isError: entry.isError, ...(entry.undo ? { undo: entry.undo } : {}) };
          break;
        }
      }
      break;
    }
    case "undone": {
      for (let i = items.length - 1; i >= 0; i--) {
        const item = items[i];
        if (item.kind === "tool" && item.undo === entry.undo) {
          items[i] = { ...item, undone: true };
          break;
        }
      }
      break;
    }
    case "retry":
      items.push({ id, kind: "retrying", attempt: entry.attempt, of: entry.of, waitMs: entry.waitMs, error: entry.error });
      break;
    case "notice":
      items.push({ id, kind: "notice", text: entry.text });
      break;
    case "fallback":
      items.push({ id, kind: "fallback", from: entry.from, to: entry.to, error: entry.error });
      break;
    case "turn_end":
      // The turn that ends is the newest one that began and has not ended.
      if (at !== undefined) mark(items, (said) => said.began !== undefined && said.took === undefined, (said) => ({ took: at - (said.began ?? at) }));
      // A turn that ended as it should needs no line of its own.
      if (entry.reason !== "done") items.push({ id, kind: "ended", reason: entry.reason, error: entry.error, ...(entry.interrupted && { interrupted: entry.interrupted }) });
      break;
    case "fork":
      // The bot went on from before the prompt `nonce`: that prompt and the later ones stay to read.
      for (let i = items.length - 1; i >= 0; i--) {
        const item = items[i];
        if (item.kind !== "user") continue;
        items[i] = { ...item, past: true };
        if (item.nonce === entry.nonce) break;
      }
      items.push({ id, kind: "forked" });
      break;
    case "brief_card":
      items.push({ id, kind: "notice", text: `A brief was made: ${entry.title}. Open it on the Mac.` });
      break;
    case "routine_card":
      items.push({ id, kind: "notice", text: entry.status === "pending" ? "A routine was proposed. Create it on the Mac." : "A routine was proposed." });
      break;
    case "picture":
      items.push({ id, kind: "picture", path: entry.path, width: entry.width, height: entry.height });
      break;
    case "rewind_lesson":
      items.push({ id, kind: "notice", text: `Lesson kept from the rewound messages: ${entry.lesson}` });
      break;
    // Not lines of their own: a question has its card, the rest belong to other parts of the page.
    case "session":
    case "question":
    case "context":
    case "tool_pictures":
    // The call that started a sub-agent has its line, and says what came of it.
    case "agent_start":
    case "agent_end":
    case "silent":
    case "structured_output":
      break;
    default:
      // A new kind does not compile until it has its case; one of a newer service is still said.
      entry satisfies never;
      items.push({ id, kind: "notice", text: "Something here can only be seen on the Mac." });
  }
}

/** The quiet line for what a check said; `by` is the model or the bot that checked. */
export function checkText(result: CheckResult, note: string, by = ""): string {
  const said = note ? ` ${note}` : "";
  const checked = by ? `Checked by ${by}` : "Checked";
  switch (result) {
    case "passed":
      return `${checked}: nothing to fix.${said}`;
    case "failed":
      return `${checked}: something to fix.${said} The bot is working on it.`;
    case "not_passed":
      return `${checked}: this did not pass, and the answer stands as it is.${said}`;
    case "not_checked":
      return `Not checked: ${note}`;
  }
}

/** Whose call it is: empty for the conversation's own, `agent<n>/` for a sub-agent's. */
const scope = (call: string) => call.slice(0, call.lastIndexOf("/") + 1);

export type Step = { step: string; status: "pending" | "in_progress" | "done" };

/** The steps of a `plan` call; nothing when the arguments are not a plan (they are then shown as they are). */
export function planSteps(args: unknown): Step[] | undefined {
  const steps = (args as { steps?: unknown } | null)?.steps;
  if (!Array.isArray(steps) || steps.length === 0) return undefined;
  const ok = steps.every((s) => typeof s?.step === "string" && ["pending", "in_progress", "done"].includes(s?.status));
  return ok ? (steps as Step[]) : undefined;
}

/** The chat a run of entries makes; linear, for a history of any length. */
export function build(rows: Row[]): Item[] {
  const items: Item[] = [];
  for (const row of rows) put(items, row);
  return items;
}

/** The chat after one more entry, as a new array (for React state). */
export function add(items: Item[], row: Row): Item[] {
  const next = items.slice();
  put(next, row);
  return next;
}

/** A call, or a stretch of thinking: what a run is made of. */
export type Part = Extract<Item, { kind: "tool" | "thinking" }>;

/**
 * What the chat draws. Calls and thinking that follow each other are one `run` (a fold: one line that
 * opens to its parts); a plan is its checklist. Everything else is as the transcript made it, and `working`
 * is the mark under the last message while the bot works. `id` is the first item's, so it stays as a run grows.
 */
export type Shown =
  | Exclude<Item, { kind: "tool" | "thinking" }>
  | { id: number; kind: "run"; parts: Part[] }
  | { id: number; kind: "plan"; steps: Step[] }
  | { id: number; kind: "working" };

export const WORKING: Shown = { id: -1, kind: "working" };

/** The chat's items with each run of calls and thinking folded into one. */
export function fold(items: Item[]): Shown[] {
  const shown: Shown[] = [];
  for (const item of items) {
    const steps = item.kind === "tool" && item.tool === "plan" && !item.isError ? planSteps(item.args) : undefined;
    if (steps) {
      shown.push({ id: item.id, kind: "plan", steps });
    } else if (item.kind === "tool" || item.kind === "thinking") {
      const last = shown[shown.length - 1];
      if (last?.kind === "run") last.parts.push(item);
      else shown.push({ id: item.id, kind: "run", parts: [item] });
    } else {
      shown.push(item);
    }
  }
  return shown;
}

// How a kind of call reads: its verb in the past and as it goes, and its thing in the singular and the plural.
type Say = [past: string, now: string, one: string, many: string];
const FILES: [string, string] = ["file", "files"];
const SAY: Record<string, Say> = {
  run: ["ran", "running", "command", "commands"],
  read: ["read", "reading", ...FILES],
  write: ["wrote", "writing", ...FILES],
  edit: ["edited", "editing", ...FILES],
  change: ["changed", "changing", ...FILES],
  search: ["made", "making", "search", "searches"],
  fetch: ["opened", "opening", "page", "pages"],
  browser: ["made", "making", "browser action", "browser actions"],
  // The engine's, or the provider's own shown as a call of ours (PROTOCOL.md, Web search).
  web_search: ["made", "making", "web search", "web searches"],
  make_picture: ["made", "making", "picture", "pictures"],
  other: ["used", "using", "tool", "tools"],
};
// An installed agent names its kinds of tool its own way.
const ALIAS: Record<string, string> = { execute: "run", delete: "change", move: "change", write_document: "write" };

/** How a call is counted and said. A connector's tool is `<connector>__<tool>`: said by the connector's name. */
function say(tool: string): [key: string, say: Say] {
  const sep = tool.indexOf("__");
  if (sep > 0) {
    const name = tool.slice(0, sep);
    return [`connector ${name}`, ["used", "using", `${name} tool`, `${name} tools`]];
  }
  const key = Object.hasOwn(ALIAS, tool) ? ALIAS[tool] : Object.hasOwn(SAY, tool) ? tool : "other";
  return [key, SAY[key]];
}

/**
 * What a run did, in the person's words: "Ran 3 commands, read 1 file". `live`: the bot is still at it,
 * so a kind with a call not finished is said as it goes ("Running 2 commands") and `running` is true.
 * `failed` counts the calls that failed: the line must show it without the run being opened.
 */
export function describe(parts: Part[], live: boolean): { text: string; running: boolean; failed: number } {
  const kinds = new Map<string, { say: Say; n: number; going: boolean }>();
  let failed = 0;
  for (const part of parts) {
    if (part.kind !== "tool") continue;
    const [key, words] = say(part.tool);
    const k = kinds.get(key) ?? { say: words, n: 0, going: false };
    k.n++;
    k.going ||= live && part.output === undefined;
    if (part.isError) failed++;
    kinds.set(key, k);
  }
  const running = live && (kinds.size === 0 || [...kinds.values()].some((k) => k.going));
  if (kinds.size === 0) return { text: running ? "Thinking…" : "Thought", running, failed };
  const text = [...kinds.values()].map(({ say: [past, now, one, many], n, going }) => `${going ? now : past} ${n} ${n === 1 ? one : many}`).join(", ");
  return { text: text[0].toUpperCase() + text.slice(1), running, failed };
}

/** What a call acted on, to name its row: the command, else the path, else what was searched for; the tool's name only when nothing else is known. */
export function aim(part: Extract<Part, { kind: "tool" }>): string {
  const a = (part.args && typeof part.args === "object" ? part.args : {}) as Record<string, unknown>;
  if (part.tool === "web_search") return typeof a.query === "string" && a.query ? `Searched the web: ${a.query}` : "Searched the web";
  const input = (a.rawInput && typeof a.rawInput === "object" ? a.rawInput : {}) as Record<string, unknown>;
  const first = (...values: unknown[]) => values.find((v): v is string => typeof v === "string" && v !== "");
  const acted = first(a.command, input.command, a.url, input.url);
  if (acted) return acted;
  const path = first(a.path, input.path, input.file_path, (a.locations as { path?: unknown }[] | undefined)?.[0]?.path);
  const pattern = first(a.pattern, input.pattern, input.query);
  if (pattern) return path ? `${pattern} in ${path}` : pattern;
  return first(path, a.title, a.action) ?? part.tool;
}

/** What a call was given, to read: the text itself when it was given one text (a command, a path), else all of it as JSON. */
export function given(args: unknown): string {
  const values = args && typeof args === "object" && !Array.isArray(args) ? Object.values(args) : [];
  return values.length === 1 && typeof values[0] === "string" ? values[0] : (JSON.stringify(args, null, 2) ?? "");
}

/**
 * Whether a keydown event may trigger the ⌘Enter / Ctrl+Enter approval chord.
 * Refused while composing text, with extra modifiers, while a modal dialog is open,
 * or for a secret prompt (which is typed and saved explicitly in its card).
 */
export function canApproveChord(
  e: { key: string; metaKey: boolean; ctrlKey: boolean; altKey: boolean; shiftKey: boolean; isComposing?: boolean },
  hasSecret: boolean,
  dialogOpen: boolean,
): boolean {
  if (hasSecret || dialogOpen || e.isComposing) return false;
  if (e.key !== "Enter" || !(e.metaKey || e.ctrlKey)) return false;
  if (e.altKey || e.shiftKey) return false;
  return true;
}

/** Whether a message of the person's is cut until asked for: a pasted log would push the bot's answer out of sight. */
export const isLong = (text: string) => text.length > 600 || text.split("\n").length > 8;

/** Adds a live question or updates the matching one in place, keeping question ids unique. */
export function upsertQuestion(qs: readonly Question[], next: Question): Question[] {
  const index = qs.findIndex((q) => q.question === next.question);
  if (index < 0) return [...qs, next];
  const copy = qs.slice();
  copy[index] = next;
  return copy;
}

/** Reconciles open questions from `open_bot` with live question and close events received while it was in flight. */
export function mergeOpenQuestions(
  initial: readonly Question[],
  live: readonly Question[],
  closed: ReadonlySet<string>,
): Question[] {
  let merged: Question[] = [];
  for (const q of initial) {
    if (!closed.has(q.question)) merged = upsertQuestion(merged, q);
  }
  for (const q of live) {
    if (!closed.has(q.question)) merged = upsertQuestion(merged, q);
  }
  return merged;
}

/** The files that the calls of a run changed (`write`, `edit`, an installed agent's changes that worked), each once. */
export function changedFiles(parts: Part[]): string[] {
  const files = new Set<string>();
  for (const part of parts) {
    if (part.kind === "tool" && !part.isError && part.output !== undefined && ["write", "edit", "change"].includes(say(part.tool)[0])) files.add(aim(part));
  }
  return [...files];
}

/** The thinking level sent with a change of model: an installed agent's only when one was chosen and it still offers it. */
export function effortToSend(chosen: string | undefined, offered: { efforts: { value: string }[] } | undefined, shown: string): string {
  if (!offered) return shown;
  return offered.efforts.some((e) => e.value === chosen) ? chosen! : "";
}

/** The message a prompt carries (`mail-<seq>`) or whose answer it is (`answer-<seq>`): another bot caused it, not the person. */
export function caused(nonce: string): { answer: boolean; seq: number } | undefined {
  const found = /^(mail|answer)-(\d+)$/.exec(nonce);
  if (found) return { answer: found[1] === "answer", seq: Number(found[2]) };
}

/** What is said of such a prompt while its message is not loaded, or is gone: never its text, which is what the engine reads. */
export const unnamed = (answer: boolean) => (answer ? "An answer from another bot" : "A message from another bot");

/** The words of a prompt that waits to be sent. */
export function queuedWords({ nonce, text }: { nonce: string; text: string }): string {
  const by = caused(nonce);
  return by ? unnamed(by.answer) : text;
}

function newestSaid(items: Item[]): Said | undefined {
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i];
    if (item.kind === "user") return item;
  }
}

/** Whether the newest turn is a run that only reads: no turn that may act goes on with it. */
export const lastOnlyRead = (items: Item[]) => newestSaid(items)?.onlyReads === true;

/** The newest message of the person's that the bot still has, to send again; none when another bot caused the newest prompt, or it is a run that only reads. */
export function lastOwn(items: Item[]): Said | undefined {
  const said = newestSaid(items);
  return !said || said.past || said.onlyReads || caused(said.nonce) ? undefined : said;
}

/** A message between two bots, as `list_mail` gives it. */
export type Carried = {
  seq: number; from: string; to: string; text: string; state: "waiting" | "working" | "answered"; atMs: number;
  answer?: string; error?: string; cancelled?: boolean; restCancelled?: boolean; needs?: unknown; still?: string; fromConversation?: string;
};

export type CarriedCard = {
  title: string;
  /** How it stands, on the card of a message. */
  state?: string;
  bad?: boolean;
  atMs?: number;
  words?: string;
  /** What came back, shut until asked for. */
  back?: string;
  rest?: boolean;
  /** Where it was asked, when the person can go there. */
  open?: { label: string; bot: string; conversation: string };
};

/** The card that stands where a prompt another bot caused would, as the Mac's window draws it. */
export function carriedCard(answer: boolean, m: Carried | undefined, name: (bot: string) => string): CarriedCard {
  if (!m) return { title: unnamed(answer) };
  const failed = m.state === "answered" && !!m.error;
  const rest = m.restCancelled;
  if (answer) {
    const who = name(m.to);
    const title = m.cancelled ? `You cancelled what ${who} was asked` : failed ? `${who} did not answer` : `${who} answered`;
    return { title, back: m.answer ?? m.error ?? "", rest };
  }
  // Never "Done": the bot's next turns here would stand below it.
  const state = m.cancelled ? "Cancelled" : failed ? "Failed" : m.state === "waiting" ? "Queued" : m.state === "answered" ? "Answered" : m.needs ? "Waiting for your approval" : "Working";
  const from = name(m.from);
  return {
    title: `Asked by ${from}`, state, bad: failed && !m.cancelled, atMs: m.atMs, words: m.text, rest,
    ...(m.fromConversation && { open: { label: `Open ${from}\u2019s conversation`, bot: m.from, conversation: m.fromConversation } }),
  };
}

/** Who wrote what a search found, as its line says it. */
export const hitBy = ({ kind, byBot }: { kind: "user" | "reply"; byBot?: boolean }) => (byBot ? "another bot" : kind === "user" ? "you" : "reply");
