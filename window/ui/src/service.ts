// The page's one connection to the service, through the shell's two calls (see PROTOCOL.md,
// "Window ⇄ service"), or, on another device, through the service's own HTTPS (`lan`). Replies
// are matched by id; everything else goes to the listeners.

type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;
const shell = (window as unknown as { __TAURI_INTERNALS__?: { invoke: Invoke } }).__TAURI_INTERNALS__;
/** In Bate's own window, not in a browser on another device. */
export const inShell = shell !== undefined;

// On another device: the same lines, by HTTPS to the service that served this page.
let session: Promise<string> | undefined;
let unpaired = false;
const lines: string[] = [];
let paired: () => void = () => {};
const api = (path: string, body?: string) =>
  fetch(path, { method: body === undefined ? "GET" : "POST", headers: { "x-bate": "1" }, body, cache: "no-store" });
const openSession = (): Promise<string> =>
  (session ??= api("/api/session", "").then(async (r) => {
    if (r.ok) return ((await r.json()) as { session: string }).session;
    session = undefined;
    if (r.status === 401) {
      // Asks to pair, then tries again once paired.
      unpaired = true;
      tell({ type: "unpaired" });
      await new Promise<void>((done) => (paired = done));
      return openSession();
    }
    await new Promise((wait) => setTimeout(wait, 2000));
    return openSession();
  }));
const overNetwork: Invoke = async (command, args) => {
  if (command === "new_window") return void window.open(location.href, "_blank");
  if (command === "send") {
    const r = await api(`/api/send?session=${await openSession()}`, String(args?.line));
    if (!r.ok) throw new Error(((await r.json()) as { error: string }).error);
    return;
  }
  // recv: the next line, asking for more when there is none.
  while (!lines.length) {
    const r = await api(`/api/recv?session=${await openSession()}`).catch(() => undefined);
    // Gone, dropped, or timed out: a new connection, a new hello.
    if (!r || r.status === 410 || r.status === 401) {
      session = undefined;
      await new Promise((wait) => setTimeout(wait, 2000));
    } else if (r.ok) {
      lines.push(...((await r.json()) as unknown[]).map((v) => JSON.stringify(v)));
    } else {
      await new Promise((wait) => setTimeout(wait, 2000));
    }
  }
  return lines.shift();
};
const invoke: Invoke = shell ? shell.invoke : overNetwork;

/** Pairs this device with the code shown in Bate's window. */
export async function pair(code: string, name: string) {
  const r = await api("/api/pair", JSON.stringify({ code, name }));
  if (!r.ok) throw new Error(((await r.json()) as { error: string }).error);
  paired();
  void registerWebPush();
}

function decodeBase64Url(s: string): Uint8Array<ArrayBuffer> {
  const pad = "=".repeat((4 - (s.length % 4)) % 4);
  const raw = atob((s + pad).replace(/-/g, "+").replace(/_/g, "/"));
  const out = new Uint8Array(new ArrayBuffer(raw.length));
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
}

/** Registers `/sw.js` and subscribes this paired device to Web Push when the browser already grants Notification permission. */
export async function registerWebPush(): Promise<boolean> {
  if (inShell || !("serviceWorker" in navigator) || !("PushManager" in window)) return false;
  try {
    const reg = await navigator.serviceWorker.register("/sw.js");
    if (typeof Notification === "undefined" || Notification.permission !== "granted") return false;
    let sub = await reg.pushManager.getSubscription();
    if (!sub) {
      const r = await api("/api/push/key");
      if (!r.ok) return false;
      const { publicKey } = (await r.json()) as { publicKey: string };
      sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: decodeBase64Url(publicKey) });
    }
    const resp = await api("/api/push/subscribe", JSON.stringify(sub.toJSON()));
    return resp.ok;
  } catch {
    return false;
  }
}

if (!inShell && typeof window !== "undefined") {
  void registerWebPush();
}

/** Opens one more window, a page of its own with its own connection. */
export const newWindow = () => invoke("new_window");

/** Starts the system's Dictation in the box that has focus (the shell's; not on another device). */
export const startDictation = () => invoke("start_dictation");

/** What the shell says of starting the service with the app, if macOS wants the user's approval (the shell's). */
export const serviceNote = () => invoke("service_note") as Promise<string | null>;

/** The version built into Bate's own window, or `null` outside the desktop shell. */
export const windowVersion = (): Promise<string | null> =>
  inShell
    ? (invoke("window_version") as Promise<string | null>).then(
        (v) => (typeof v === "string" ? v : null),
        () => null,
      )
    : Promise.resolve(null);

const botfileNonces = new Map<string, Promise<string>>();

/** Returns the per-bot session nonce for `botfile://` frames (the shell's). */
export const botfileNonce = (bot: string): Promise<string> => {
  if (!inShell) return Promise.reject(new Error("botfile nonces require the desktop shell"));
  const cached = botfileNonces.get(bot);
  if (cached) return cached;
  const req = (invoke("botfile_nonce", { bot }) as Promise<string>).then(
    (nonce) => {
      if (typeof nonce !== "string" || !nonce) {
        botfileNonces.delete(bot);
        throw new Error("missing botfile nonce");
      }
      return nonce;
    },
    (err) => {
      botfileNonces.delete(bot);
      throw err;
    },
  );
  botfileNonces.set(bot, req);
  return req;
};

/** The Dock icon's badge: how many bots wait for the person; 0 clears it (the shell's). */
export const setBadge = (count: number) => invoke("set_badge", { count }) as Promise<void>;

/** A system notification that `bot` waits; clicking it opens that bot in this window. `id` is the question's, in `conversation`, so a second window's copy replaces it; with `actions` it has the buttons "Allow once" and "Deny", which answer that question from the shell, window or none (the shell's). */
export const notifyWaiting = (bot: string, conversation: string, id: string, title: string, body: string, actions: boolean) =>
  invoke("notify_waiting", { bot, conversation, id, title, body, actions }) as Promise<void>;

/** What the shell's start script says of this page: it is Quick Ask's panel, or a window that opens on a bot. */
const start = window as unknown as { __BATE_QUICK__?: boolean; __BATE_OPEN__?: string };
export const inQuickPanel = start.__BATE_QUICK__ === true;
export const openAtStart = start.__BATE_OPEN__;

/** Registers the global shortcut that opens Quick Ask, or none (`null`); rejects with why the system refused (the shell's). */
export const setQuickShortcut = (shortcut: string | null) => invoke("set_quick_shortcut", { shortcut }) as Promise<void>;

/** Closes Quick Ask's panel (the shell's). */
export const hideQuick = () => invoke("hide_quick") as Promise<void>;

/** Closes Quick Ask's panel and opens `bot`, whose newest conversation is the question, in a window (the shell's). */
export const openInBate = (bot: string) => invoke("open_in_bate", { bot }) as Promise<void>;

/** The system's panel for a folder or a file: the path chosen, or null when the person cancels (the shell's; not on another device). */
export const pickPath = (folder: boolean) => invoke("pick_path", { folder }) as Promise<string | null>;

export type Look = "system" | "light" | "dark";
/** The appearance chosen in Settings, kept on this Mac (the page's storage). */
export const savedLook = (): Look => {
  const look = localStorage.getItem("bate.look");
  return look === "light" || look === "dark" ? look : "system";
};
/** Sets the app's appearance: every window and its frame follow (the shell's; not on another device). */
export const setLook = (look: Look) => {
  localStorage.setItem("bate.look", look);
  return invoke("plugin:app|set_app_theme", { theme: look === "system" ? null : look }) as Promise<void>;
};

export type Frame = { type: string; bot?: string; [field: string]: unknown };

let next = 0;
const pending = new Map<number, { resolve: (data: unknown) => void; reject: (e: Error) => void }>();
const listeners = new Set<(frame: Frame) => void>();
let connected = false;

/** What a command that failed rejects with: the service's `error`, and its `code` (PROTOCOL.md, "Requests and responses"). */
export type Failure = Error & { code?: string };

/** Sends a command; resolves with its `data`, rejects with the service's `error`. */
/** `T` is the command's `data` as PROTOCOL.md gives it; the service is not checked against it. */
export function request<T = unknown>(type: string, fields: Record<string, unknown> = {}): Promise<T> {
  const id = ++next;
  // Not `Promise.withResolvers`: the system web view of macOS 13 may not have it.
  return new Promise<T>((resolve, reject) => {
    pending.set(id, { resolve: (data) => resolve(data as T), reject });
    invoke("send", { line: JSON.stringify({ id, type, ...fields }) }).catch((e) => {
      pending.delete(id);
      reject(new Error(String(e)));
    });
  });
}

/** Every frame that is not a reply, plus `{type: "connected"}` once each connection said hello. */
export function listen(listener: (frame: Frame) => void): () => void {
  listeners.add(listener);
  // One that comes later still learns that the service is there or asks to pair.
  if (connected) listener({ type: "connected" });
  else if (unpaired) listener({ type: "unpaired" });
  return () => listeners.delete(listener);
}

// One screen's mistake must not stop the others hearing the service.
const tell = (frame: Frame) =>
  listeners.forEach((listener) => {
    try {
      listener(frame);
    } catch (e) {
      console.error(e);
    }
  });

async function pump() {
  for (;;) {
    const frame = JSON.parse(String(await invoke("recv")));
    if (frame.type === "response") {
      const waiting = pending.get(frame.id);
      pending.delete(frame.id);
      if (frame.success) waiting?.resolve(frame.data);
      else waiting?.reject(Object.assign(new Error(frame.error ?? "failed"), { code: frame.code as string | undefined }));
    } else if (frame.type === "hello") {
      // A new connection: what was asked on the old one gets no reply.
      connected = false;
      for (const waiting of pending.values()) waiting.reject(new Error("the service restarted"));
      pending.clear();
      // Not awaited: its reply comes through this loop.
      request("hello", { protocol: 1 }).then(
        () => {
          unpaired = false;
          connected = true;
          tell({ type: "connected" });
        },
        (e) => tell({ type: "failed", error: String(e) }),
      );
    } else {
      tell(frame);
    }
  }
}

pump().catch((e) => tell({ type: "failed", error: String(e) }));

/** Opens an address in the user's browser: the shell turns the view's navigation into that. */
// A new window is the one way out of the page: the shell sends it to the user's browser.
export const openInBrowser = (url: string) => void window.open(url, "_blank");
