import { useEffect, useRef, useState } from "react";
import { chatgptActions, type ChatGptSign, refusedLine, signInError } from "./chatgpt.ts";
import { ChatGptActions } from "./ChatGptActions.tsx";
import { Devices } from "./Devices.tsx";
import { Group, Problem, Saved, Setting, useSaves } from "./Form.tsx";
import { Helper } from "./Helper.tsx";
import { KeychainNotice } from "./Keychain.tsx";
import {
  isNotificationLevel,
  isSnoozed,
  type NotificationPolicy,
  ONE_HOUR_MS,
  quietBoxes,
  type QuietHours,
  snoozeSummary,
  untilTomorrowMs,
} from "./notifications.ts";
import { QuickSettings } from "./QuickSettings.tsx";
import { Updates } from "./Updates.tsx";
import { allowWebPush, inShell, listen, type Look, openInBrowser, pushPermission, registerWebPush, request, savedLook, setLook } from "./service.ts";
import { useConnection } from "./useConnection.ts";

/** The app's own settings, in one scroll. `settings-<key>` is the id of a section's heading, which the list and the palette focus. */
const SECTIONS = { appearance: "Appearance", chatgpt: "ChatGPT", model: "Model server", devices: "Other devices", helper: "Bate Helper", quick: "Quick Ask", updates: "Updates", notifications: "Notifications", report: "Bug report" };
export type SettingsSection = keyof typeof SECTIONS;
const PAGES: Record<SettingsSection, () => React.JSX.Element> = { appearance: Appearance, chatgpt: ChatGpt, model: ModelServer, devices: Devices, helper: Helper, quick: QuickSettings, updates: Updates, notifications: Notifications, report: Report };
/** Another device on the network may not read the sign-in, the model server, the devices, the helper or Quick Ask; its browser has its own appearance. */
const SHELL_ONLY: SettingsSection[] = ["appearance", "chatgpt", "model", "devices", "helper", "quick"];
export const settingsSections = (Object.keys(SECTIONS) as SettingsSection[]).filter((s) => inShell || !SHELL_ONLY.includes(s));

/** What belongs to the app, not to a bot: the appearance, the sign-in, the model server, devices, the helper, updates and the bug report. */
export function AppSettings({ section, choose }: { section?: SettingsSection; choose: (s: SettingsSection) => void }) {
  const connection = useConnection();
  const at = section && settingsSections.includes(section) ? section : settingsSections[0];
  return (
    <div className="settings">
      <nav aria-label="Settings sections">
        <ul>
          {settingsSections.map((s) => (
            <li key={s}>
              <button
                className={`row plain${s === at ? " current" : ""}`}
                aria-current={s === at ? "page" : undefined}
                onClick={() => {
                  choose(s);
                  // The heading is on the page already: the focus takes the scroll there.
                  document.getElementById(`settings-${s}`)?.focus();
                }}
              >
                {SECTIONS[s]}
              </button>
            </li>
          ))}
        </ul>
      </nav>
      <div>
        {settingsSections.map((s) => {
          const Page = PAGES[s];
          // Every section loads again on a new connection; this one does it itself, as it has boxes to type in.
          return <Page key={s === "notifications" ? s : `${s}-${connection}`} />;
        })}
      </div>
    </div>
  );
}

function Appearance() {
  const [look, setChosen] = useState<Look>(savedLook);
  const { run, error, saved } = useSaves();
  return (
    <Group id="settings-appearance" title="Appearance">
      <Setting id="look" title="Colours" hint="Light or dark, or the same as macOS. Every Bate window changes at once." error={error("look")} saved={saved("look")}>
        <select
          value={look}
          onChange={(e) => {
            const next = e.target.value as Look;
            setChosen(next);
            void run("look", setLook(next));
          }}
        >
          <option value="system">Same as macOS</option>
          <option value="light">Light</option>
          <option value="dark">Dark</option>
        </select>
      </Setting>
    </Group>
  );
}

function ChatGpt() {
  const [sign, setSign] = useState<ChatGptSign>();
  const { run, fail, clear, error } = useSaves();
  useEffect(() => {
    // `run`: a failure shows, and a read that works after it takes the failure away (macOS answered).
    const load = () => void run("load", request<ChatGptSign>("get_chatgpt").then(setSign));
    load();
    return listen((frame) => {
      if (frame.type !== "chatgpt_changed" && frame.type !== "keychain_changed") return;
      if (frame.type === "chatgpt_changed") {
        const why = signInError(frame);
        if (why) fail("chatgpt", why);
        else clear("chatgpt");
      }
      load();
    });
  }, []);
  const actions = sign && chatgptActions(sign);
  const ran = (p: Promise<unknown>) => void run("chatgpt", p);
  return (
    <Group id="settings-chatgpt" title="ChatGPT">
      {sign === undefined && !error("load") && <p className="note">Loading…</p>}
      <Problem text={error("load")} />
      <KeychainNotice />
      {actions && actions.sign.length > 0 && (
        <Setting
          title={sign?.signedIn ? "Signed in" : "Not signed in"}
          hint={sign?.signedIn ? "Every bot runs on your ChatGPT plan, not on the model server." : "Bots then run on your ChatGPT plan. The sign-in happens in your browser."}
          wide
        >
          <div className="actions">
            <ChatGptActions actions={actions.sign} run={ran} />
          </div>
        </Setting>
      )}
      {actions && actions.waiting.length > 0 && (
        <>
          <p role="status">Waiting for your browser…</p>
          {sign && refusedLine(sign) && <p className="note">{refusedLine(sign)}</p>}
          <div className="actions">
            <ChatGptActions actions={actions.waiting} url={sign?.signingIn} short run={ran} />
          </div>
        </>
      )}
      <Problem text={error("chatgpt")} />
    </Group>
  );
}

type Provider = { url: string | null; hasKey: boolean; fromEnv: boolean };

function ModelServer() {
  const [provider, setProvider] = useState<Provider>();
  const [url, setUrl] = useState("");
  const [key, setKey] = useState("");
  const { run, fail, edit, saved, error } = useSaves();
  // What the service has, after every change: the field shows the saved server.
  const load = () =>
    request<Provider>("get_provider").then((p) => {
      setUrl(p.url ?? "");
      setKey("");
      setProvider(p);
    }, (e: Error) => fail("load", e.message));
  useEffect(() => void load(), []);
  return (
    <Group id="settings-model" title="Model server">
      {!provider && !error("load") && <p className="note">Loading…</p>}
      <Problem text={error("load")} />
      {provider && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            run("save", request("set_provider", { url: url.trim(), key: key.trim() }).then(load));
          }}
        >
          <Setting id="provider-url" title="URL" hint="For when you are not signed in to ChatGPT. http:// or https:// with a host, and no user name, password or query." error={error("save")}>
            <input placeholder="http://127.0.0.1:1234/v1" value={url} onChange={(e) => (edit("save"), edit("remove"), setUrl(e.target.value))} />
          </Setting>
          <Setting id="provider-key" title="API key" hint="Optional. A saved key is never shown again; enter a new one to change it.">
            <input type="password" autoComplete="off" placeholder={provider.hasKey ? (provider.fromEnv ? "(key from the environment)" : "(key saved; enter new to change)") : "optional"} value={key} onChange={(e) => (edit("save"), edit("remove"), setKey(e.target.value))} />
          </Setting>
          <div className="actions">
            <button>Save</button>
            {provider.hasKey && !provider.fromEnv && (
              <button type="button" onClick={() => run("remove", request("set_provider", { url: provider.url, key: null }).then(load))}>Remove key</button>
            )}
            <Saved on={saved("save") || saved("remove")} />
            <Problem text={error("remove")} />
          </div>
        </form>
      )}
    </Group>
  );
}

/** Whether this phone or browser is told too. A browser asks the person only on a click. */
function ThisDevice() {
  const [permission, setPermission] = useState(pushPermission);
  const [on, setOn] = useState(false);
  const { run, error } = useSaves();
  const connection = useConnection();
  useEffect(() => {
    let gone = false;
    void registerWebPush().then((done) => gone || setOn(done));
    return () => {
      gone = true;
    };
  }, [connection]);
  const turnOn = () =>
    void run(
      "push",
      allowWebPush().then((said) => {
        setPermission(said);
        setOn(said === "granted");
      }),
    );
  const hint =
    permission === "none"
      ? "This browser cannot show them. On an iPhone or iPad, add this page to the Home Screen and open it from there."
      : permission === "denied"
        ? "Blocked for this page: allow them in the browser's settings."
        : on
          ? "This device is told too, also when the page is closed."
          : "The browser asks you to allow them.";
  return (
    <Setting title="On this device" hint={hint} error={error("push")}>
      {on ? <span>On</span> : <button type="button" disabled={permission === "none" || permission === "denied"} onClick={turnOn}>Turn on</button>}
    </Setting>
  );
}

function Notifications() {
  const [policy, setPolicy] = useState<NotificationPolicy>();
  const [quiet, setQuiet] = useState<QuietHours>({ quietStart: "", quietEnd: "" });
  const { quietStart, quietEnd } = quiet;
  const connection = useConnection();
  const [now, setNow] = useState(() => Date.now());
  const { run, fail, clear, edit, saved, error } = useSaves();
  const gone = useRef(false);
  const latest = useRef(0);

  // What the service was last known to have: the boxes that still show it take what comes.
  const known = useRef<QuietHours>({ quietStart: "", quietEnd: "" });
  /** `saved`: what was in the boxes when they were saved. */
  const apply = (next: NotificationPolicy, saved?: QuietHours) => {
    const had = saved ?? known.current;
    known.current = next;
    setPolicy(next);
    setQuiet((typed) => quietBoxes(typed, had, next));
    setNow(Date.now());
  };

  useEffect(() => {
    gone.current = false;
    const load = () => {
      const mine = ++latest.current;
      void request<NotificationPolicy>("get_notifications").then(
        (next) => {
          if (gone.current || mine !== latest.current) return;
          apply(next);
          clear("load");
        },
        (e: Error) => {
          if (gone.current || mine !== latest.current) return;
          fail("load", e.message);
        },
      );
    };
    load();
    const stop = listen((frame) => {
      if (frame.type === "notifications_changed") load();
    });
    return () => {
      gone.current = true;
      stop();
    };
  }, [connection]);

  const snoozed = policy ? isSnoozed(policy.snoozeUntilMs, now) : false;

  useEffect(() => {
    if (!snoozed) return;
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, [snoozed]);

  return (
    <Group id="settings-notifications" title="Notifications">
      {!inShell && <ThisDevice />}
      {!policy && !error("load") && <p className="note">Loading…</p>}
      <Problem text={error("load")} />
      {policy && (
        <>
          <Setting id="notifications-level" title="Level" hint="When Bate alerts you while the window is not in front. A problem is a routine that failed or did not run. Everything adds finished work." error={error("level")} saved={saved("level")}>
            <select
              value={policy.level}
              onChange={(e) => {
                const level = e.target.value;
                if (!isNotificationLevel(level)) return;
                void run("level", request<NotificationPolicy>("set_notifications", { level }).then((next) => apply(next)));
              }}
            >
              <option value="approvals_only">Approvals and problems</option>
              <option value="briefs_and_approvals">Everything</option>
              <option value="silent">Silent</option>
            </select>
          </Setting>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void run(
                "quiet",
                request<NotificationPolicy>("set_notifications", { quietStart: quietStart.trim(), quietEnd: quietEnd.trim() }).then((next) => apply(next, quiet)),
              );
            }}
          >
            <Setting id="notifications-quiet-start" title="Quiet hours start" hint="Local 24-hour HH:MM (empty turns quiet hours off). What still waits is told when they end." error={error("quiet")}>
              <input
                className="short"
                placeholder="22:00"
                value={quietStart}
                onChange={(e) => (edit("quiet"), setQuiet({ ...quiet, quietStart: e.target.value }))}
              />
            </Setting>
            <Setting id="notifications-quiet-end" title="Quiet hours end" hint="Local 24-hour HH:MM.">
              <input
                className="short"
                placeholder="08:00"
                value={quietEnd}
                onChange={(e) => (edit("quiet"), setQuiet({ ...quiet, quietEnd: e.target.value }))}
              />
            </Setting>
            <div className="actions">
              <button>Save</button>
              {(policy.quietStart || policy.quietEnd || quietStart || quietEnd) && (
                <button
                  type="button"
                  onClick={() =>
                    void run("quiet", request<NotificationPolicy>("set_notifications", { quietStart: "", quietEnd: "" }).then((next) => apply(next, quiet)))
                  }
                >
                  Clear
                </button>
              )}
              <Saved on={saved("quiet")} />
            </div>
          </form>
          <Setting title="Snooze" hint={snoozeSummary(policy.snoozeUntilMs, now)} error={error("snooze")} saved={saved("snooze")}>
            <>
              <button
                type="button"
                onClick={() =>
                  void run("snooze", request<NotificationPolicy>("set_notifications", { snoozeUntilMs: Date.now() + ONE_HOUR_MS }).then((next) => apply(next)))
                }
              >
                1 hour
              </button>
              <button
                type="button"
                onClick={() =>
                  void run("snooze", request<NotificationPolicy>("set_notifications", { snoozeUntilMs: untilTomorrowMs(Date.now()) }).then((next) => apply(next)))
                }
              >
                Until tomorrow
              </button>
              <button
                type="button"
                disabled={!snoozed}
                onClick={() =>
                  void run("snooze", request<NotificationPolicy>("set_notifications", { snoozeUntilMs: 0 }).then((next) => apply(next)))
                }
              >
                Clear
              </button>
            </>
          </Setting>
        </>
      )}
    </Group>
  );
}

function Report() {
  const [path, setPath] = useState("");
  const { run, error } = useSaves();
  return (
    <Group id="settings-report" title="Bug report">
      <Setting title="Logs and a summary of the settings" hint="Conversations are not included.">
        <button onClick={() => run("report", request<{ path: string }>("export_report").then((d) => setPath(d.path)))}>Export a bug report</button>
      </Setting>
      {path && <p>Saved to <code>{path}</code></p>}
      <Problem text={error("report")} />
    </Group>
  );
}
