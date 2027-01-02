import { connectorTools } from "./addons.ts";
import { dayTime } from "./times.ts";
import type { After, Backoff, Check, Connector, Folder, Permissions, RoutineRun, Watch } from "./types.ts";

const ENDS: Record<After["outcome"], string> = { done: "finishes a turn", failed: "fails a turn", any: "ends a turn" };

/** When a routine that follows another bot starts, in words; `name`: that bot's name, if it is known. */
export const afterText = ({ bot, outcome }: After, name?: string) => `After ${name ?? bot} ${ENDS[outcome]}`;

const WORDS: Record<Exclude<RoutineRun["outcome"], "sent">, string> = { done: "Done", failed: "Failed", missed: "Missed", limit: "Stopped", skipped: "Skipped", silent: "Nothing to report" };

/** How a run stands, in a word. A sent run with an id is under way; one without is from before the service recorded how runs end. */
export const runWord = ({ outcome, runId }: Pick<RoutineRun, "outcome" | "runId">) => (outcome === "sent" ? (runId ? "Running" : "Sent") : WORDS[outcome]);

/** What the word of a run leaves out: how an older sent run ended is not known. */
export const runNote = ({ outcome, runId }: Pick<RoutineRun, "outcome" | "runId">) => (outcome === "sent" && !runId ? "How it ended was not recorded." : undefined);

/** The class of a run's reason: an error, except from a run that had nothing to report. */
export const reasonClass = ({ outcome }: Pick<RoutineRun, "outcome">) => (outcome === "silent" ? undefined : "error");

/** What `set_paused` for every bot answers. */
export type PausedAll = { failed: { bot: string; message: string }[]; kept?: string[]; paused?: string[]; resumed?: string[] };

/** What the person should know of Pause all or Resume all: the bots it failed on or left paused; nothing otherwise. */
export function pauseReport({ failed, kept = [] }: PausedAll, name: (bot: string) => string): string {
  const lines = failed.map((f) => `${name(f.bot)}: ${f.message}`);
  if (kept.length) lines.push(`Still paused, because you paused ${kept.length === 1 ? "it on its own" : "them one by one"}: ${kept.map(name).join(", ")}.`);
  return lines.join(" ");
}

/** Why a run was skipped, in words; nothing for a run that was not skipped. */
export function skipWhy({ outcome, reason, detail }: Pick<RoutineRun, "outcome" | "reason" | "detail">): string | undefined {
  if (outcome !== "skipped") return undefined;
  const info = detail?.trim();
  switch (reason) {
    case undefined:
      return undefined;
    case "paused":
      return "The bot was paused.";
    case "signed_out":
      return info ? `The connector ${info} needs a sign-in.` : "A connector needs a sign-in.";
    case "backoff":
      return "Held back: the last runs failed.";
    case "limit":
    case "routine_limit":
      return info ? `The token limit stopped it: ${info}.` : "The token limit stopped it.";
    case "busy":
      return "The bot was busy.";
    case "rate":
      return "Held back: it already started 20 times in the last hour.";
    case "precheck":
      return info ? `The precheck stopped it: ${info}` : "The precheck stopped it.";
    default:
      return reason;
  }
}

/** The quiet badge of a routine that is held to fewer runs: how many failed in a row, and when it next runs. */
export const heldText = ({ failures, nextRunMs }: Backoff, now = Date.now()) => `${failures} failed in a row${nextRunMs === undefined ? "" : `, next run ${dayTime(nextRunMs, now)}`}`;

/** What a watch does, in words. */
export const watchText = ({ connector, tool, every }: Watch) =>
  `Watches ${connector}: ${tool}, ${every === 1 ? "every minute" : `every ${every} minutes`}`;

/** When a new file in a folder starts a routine, in words, the folder by its own name. */
export const folderText = ({ path, ending }: Folder) => `When a ${ending ? `.${ending} ` : ""}file is added to ${path.split("/").filter(Boolean).at(-1) ?? path}`;

/** The files that came while a routine worked; what to do with them is said in Bate's own window. */
export const heldFilesText = (count: number) => `${count === 1 ? "1 file" : `${count} files`} came while it worked.`;

/** The last check of a watch, in words. */
export const checkText = ({ atMs, changed, error }: Check, now = Date.now()) => `Last check ${dayTime(atMs, now)}: ${error ?? (changed ? "the answer changed" : "no change")}`;

/** The arguments the person typed for a watch's tool: a JSON object. */
export function watchArguments(text: string): Record<string, unknown> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text.trim() || "{}");
  } catch {
    throw new Error("The arguments must be JSON, like {\"state\": \"open\"}.");
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) throw new Error("The arguments must be a JSON object, like {\"state\": \"open\"}.");
  return parsed as Record<string, unknown>;
}

/**
 * The tools of a connector to choose from for a watch, as the connector names them, each marked when the bot may not call it
 * without asking (the service refuses such a watch when it is saved). Nothing when the bot's engine has not loaded the connector,
 * so its tools are not known; `current` (a tool already set) is kept in the list.
 */
export function watchTools(c: Connector | undefined, current: string, p?: Pick<Permissions, "levels" | "grants">): { own: string; label: string }[] | undefined {
  if (!c?.toolNames) return undefined;
  const tools = connectorTools(c);
  if (current && !tools.some((t) => t.own === current)) tools.push({ name: `${c.name}__${current}`, own: current, blocked: (c.blocked ?? []).includes(`${c.name}__${current}`), marked: false });
  return tools.map(({ name, own, blocked, marked }) => {
    const level = p?.levels.connector;
    const granted = p?.grants.some((g) => g.kind === "connector" && g.target === name);
    // At "read_only" a tool runs alone when it is marked and the person has confirmed it (`toConfirm` holds those not yet).
    const alone = granted || (level === "read_only" && marked && !(c.toConfirm ?? []).includes(name));
    const why = blocked ? "blocked" : level === "never" ? "not allowed" : (level === "ask" || level === "read_only") && !alone ? "would ask" : "";
    return { own, label: why ? `${own} (${why})` : own };
  });
}
