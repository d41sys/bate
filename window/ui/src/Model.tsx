import { useEffect, useRef, useState } from "react";
import { inShell, listen, request } from "./service.ts";
import { effortToSend } from "./chat.ts";
import { modelChoices } from "./models.ts";
import type { Bot, Conversation } from "./types.ts";
import { Check, ChevronDown } from "./icons.ts";

const EFFORTS = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/**
 * The model and thinking effort of the shown conversation, a chip in the composer with a popover: its
 * own (`own`), else the bot's. A pick is for this conversation and applies from the next turn; the
 * first one for a bot that has no model at all is the bot's. Without a way to reach a model there is no chip: the conversation says "Sign in".
 */
export function Model({ bot, bots, conversation, own }: {
  bot: Bot;
  bots: Bot[];
  conversation: string;
  own: Pick<Conversation, "model" | "effort"> | undefined;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [serverModels, setServerModels] = useState<string[]>([]);
  const [error, setError] = useState("");
  /** Why the model list could not be read. */
  const [listError, setListError] = useState("");
  const [onPlan, setOnPlan] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const chip = useRef<HTMLButtonElement>(null);
  const gone = useRef(false);
  const latestModels = useRef(0);
  const loadModels = () => {
    const mine = ++latestModels.current;
    void request<{ models: string[] }>("list_models").then(
      (d) => {
        if (gone.current || mine !== latestModels.current) return;
        setServerModels(d.models);
        setListError("");
      },
      (e: Error) => {
        if (gone.current || mine !== latestModels.current) return;
        setListError(e.message);
      },
    );
  };
  // Again when the sign-in changes: the list is the plan's then, or the model server's.
  useEffect(() => {
    gone.current = false;
    loadModels();
    const stop = listen((frame) => {
      if (frame.type === "chatgpt_changed") loadModels();
    });
    return () => {
      gone.current = true;
      stop();
    };
  }, []);
  // Only Bate's own window may read the sign-in, as in Settings.
  useEffect(() => {
    if (!inShell) return;
    let cancelled = false;
    let latest = 0;
    const load = () => {
      const mine = ++latest;
      request<{ signedIn: boolean }>("get_chatgpt").then(
        (c) => {
          if (cancelled || mine !== latest) return;
          setOnPlan(c.signedIn);
        },
        () => {},
      );
    };
    load();
    const stop = listen((frame) => {
      if (frame.type === "chatgpt_changed") load();
    });
    return () => {
      cancelled = true;
      stop();
    };
  }, []);
  // While open: a click outside, or Esc, closes it. Esc is taken here so that it does not also stop the bot.
  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => {
      if (!wrap.current?.contains(e.target as Node)) setOpen(false);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      setOpen(false);
      chip.current?.focus();
    };
    document.addEventListener("pointerdown", away);
    document.addEventListener("keydown", key);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("keydown", key);
    };
  }, [open]);

  // An installed agent takes the models it lists, by its own names, and no other.
  const offered = bot.agent ? bot.agentModels : undefined;
  const isOwn = !!own?.model;
  const botModel = bot.model ?? offered?.model ?? "";
  const model = own?.model ?? botModel;
  const chosenEffort = isOwn ? own?.effort : bot.effort;
  const effort = chosenEffort ?? (isOwn ? "" : offered?.effort) ?? "";
  const nameOf = (list: { value: string; name: string }[] | undefined, value: string) => list?.find((c) => c.value === value)?.name ?? value;
  const listed = modelChoices(serverModels, bots.flatMap((b) => (b.model ? [b.model] : [])), model, query);
  const wanted = query.trim().toLowerCase();
  const models = offered ? offered.models.filter((m) => m.name.toLowerCase().includes(wanted)).map((m) => m.value) : listed.models;
  const typed = offered ? undefined : listed.typed;
  const close = () => setOpen(false);
  const run = (work: Promise<unknown>, done?: () => void) =>
    work.then(
      () => { setError(""); done?.(); },
      (err: Error) => setError(err.message),
    );
  // For this conversation; an empty model: back to the bot's, effort with it.
  const ask = (m: string, e: string) => request("set_model", { bot: bot.id, conversation, model: m, ...(m && e && { effort: e }) });
  // For the bot; an empty model: back to the engine's default.
  const askBot = (m: string, e: string) => request("set_model", { bot: bot.id, model: m, ...(m && e && { effort: e }) });
  const save = (m: string, e: string, done?: () => void) => run(ask(m, e), done);
  // A bot without any model gets the first: else its routines and chat apps would go on failing.
  const pick = (m: string) => run((bot.needsModel && !isOwn && m ? askBot : ask)(m, effortToSend(chosenEffort, offered, effort)), close);

  const row = (m: string, label = nameOf(offered?.models, m)) => (
    <li key={m}>
      <button type="button" role="option" aria-selected={m === model} className="row plain" onClick={() => pick(m)}>
        <span className="label"><span>{label}</span></span>
        {m === model && <Check />}
      </button>
    </li>
  );
  const shown = nameOf(offered?.models, model);
  const level = nameOf(offered?.efforts, effort);
  const tip = model
    ? `This ${isOwn ? "conversation" : "bot"} uses ${shown}${level ? `, thinking ${level}` : ""}. ${isOwn ? "The bot's other conversations" : "Other bots"} keep their own.`
    : "App default: this bot has no model of its own";
  return (
    <div className="menu" ref={wrap}>
      <button
        ref={chip}
        type="button"
        className="small chip"
        data-tip={tip}
        aria-label={`Model: ${shown || "app default"}. ${model ? (isOwn ? "This conversation" : "This bot") : "App default"}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => {
          setQuery("");
          setOpen(!open);
        }}
      >
        <span>{shown || "App default"}</span> <ChevronDown />
      </button>
      {open && (
        <div className="popover" role="dialog" aria-label="Model and thinking for this conversation">
          <input
            autoFocus
            type="search"
            aria-label="Search models"
            placeholder={offered || serverModels.length ? "Search models" : "Search, or type a model's name"}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
              e.preventDefault();
              const first = typed ?? models[0];
              if (first) pick(first);
            }}
          />
          <small className="whose">{isOwn ? "This conversation's model" : "The bot's model"}</small>
          <ul role="listbox" aria-label="Models">
            {!offered && !model && !query.trim() && row("", "App default")}
            {models.map((m) => row(m))}
            {typed && row(typed, `Use “${typed}”`)}
          </ul>
          {query.trim() && !models.length && !typed && <p className="note">No model matches.</p>}
          {(!offered || offered.efforts.length > 0) && (
            <label>
              Thinking{" "}
              <select value={effort} disabled={!model} aria-describedby={model ? undefined : "effort-why"} onChange={(e) => void save(model, e.target.value)}>
                {offered ? (
                  offered.efforts.map((e) => <option key={e.value} value={e.value}>{e.name}</option>)
                ) : (
                  <>
                    <option value="">default</option>
                    {EFFORTS.map((e) => <option key={e}>{e}</option>)}
                  </>
                )}
              </select>
            </label>
          )}
          {!model && (!offered || offered.efforts.length > 0) && <small id="effort-why">Choose a model first: the thinking effort is set with it.</small>}
          {/* What is picked above is for this conversation; these are about the bot's. */}
          {isOwn && (
            <div className="foot">
              <button type="button" className="row plain" onClick={() => void save("", "", close)}>
                <span className="label"><span>Use the bot's model</span></span>
                <small>{nameOf(offered?.models, botModel) || "App default"}</small>
              </button>
              <button type="button" className="row plain" onClick={() => void run(askBot(model, effort).then(() => ask("", "")), close)}>
                <span className="label"><span>Make it the bot's model</span></span>
              </button>
            </div>
          )}
          {!isOwn && model && !offered && (
            <div className="foot">
              <button type="button" className="row plain" onClick={() => void run(askBot("", ""), close)}>
                <span className="label"><span>Back to the app default</span></span>
                <small>For the bot</small>
              </button>
            </div>
          )}
          {error && <span className="error" role="alert">{error}</span>}
          {listError && !offered && (
            <span className="error" role="alert">
              The model list could not be read: {listError}{" "}
              <button type="button" onClick={loadModels}>Try again</button>
            </span>
          )}
          {onPlan && !offered && (
            <small>
              Using ChatGPT plan. <a href="https://chatgpt.com/settings/usage" target="_blank" rel="noreferrer">Manage usage</a>
            </small>
          )}
        </div>
      )}
    </div>
  );
}
