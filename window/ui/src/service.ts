// The page's one connection to the service, through the shell's two calls (see PROTOCOL.md,
// "Window ⇄ service"), or, on another device, through the service's own HTTPS (`lan`). Replies
// are matched by id; everything else goes to the listeners.

type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;
const win = typeof window !== "undefined" ? window : undefined;
const shell = (win as unknown as { __TAURI_INTERNALS__?: { invoke: Invoke } } | undefined)?.__TAURI_INTERNALS__;
/** In Bate's own window, not in a browser on another device. */
export const inShell = shell !== undefined;

const RETRY_MS = 2000;
const sleep = (ms: number) => new Promise<void>((wait) => setTimeout(wait, ms));

const ALLOWED_EXTERNAL_PROTOCOLS = new Set(["http:", "https:", "mailto:"]);

/** Returns a normalized external URL if its scheme is `http:`, `https:`, or `mailto:`; otherwise `undefined`. */
export function safeExternalUrl(url: string): string | undefined {
  if (!url) return undefined;
  try {
    const parsed = new URL(url);
    if (!ALLOWED_EXTERNAL_PROTOCOLS.has(parsed.protocol)) return undefined;
    return parsed.href;
  } catch {
    return undefined;
  }
}

async function readError(r: Response): Promise<string> {
  try {
    const data = (await r.json()) as { error?: unknown };
    if (typeof data?.error === "string" && data.error.length > 0) return data.error;
  } catch {
    // Non-JSON error body (for example a proxy 502 HTML page).
  }
  return `HTTP ${r.status}`;
}

type FetchFn = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

const fetchApi = (fetchFn: FetchFn, path: string, body?: string) =>
  fetchFn(path, { method: body === undefined ? "GET" : "POST", headers: { "x-bate": "1" }, body, cache: "no-store" });

export type NetworkDeps = {
  fetch: FetchFn;
  open: (url?: string | URL, target?: string, features?: string) => unknown;
  locationHref: () => string;
  tell: (frame: Frame) => void;
  sleep: (ms: number) => Promise<void>;
  retryMs?: number;
};

/** Creates the LAN HTTPS transport used when running in a browser on another device. */
export function createNetworkTransport(deps: NetworkDeps) {
  const retryMs = deps.retryMs ?? RETRY_MS;
  let session: Promise<string> | undefined;
  let unpaired = false;
  const lines: string[] = [];
  let paired: () => void = () => {};

  const api = (path: string, body?: string) => fetchApi(deps.fetch, path, body);

  const openSession = (): Promise<string> => {
    if (session) return session;
    const current = (async (): Promise<string> => {
      for (;;) {
        let r: Response | undefined;
        try {
          r = await api("/api/session", "");
        } catch {
          r = undefined;
        }
        if (r?.ok) {
          try {
            const data = (await r.json()) as { session?: unknown };
            if (typeof data?.session === "string" && data.session.length > 0) return data.session;
          } catch {
            // Malformed JSON on 200: treat as transient failure and retry.
          }
        } else if (r?.status === 401) {
          // Asks to pair, then tries again once paired; keep `session` shared so only one gate exists.
          unpaired = true;
          deps.tell({ type: "unpaired" });
          await new Promise<void>((done) => {
            paired = done;
          });
          paired = () => {};
          continue;
        }
        await deps.sleep(retryMs);
      }
    })();
    session = current;
    current.catch(() => {
      if (session === current) session = undefined;
    });
    return current;
  };

  const invoke: Invoke = async (command, args) => {
    if (command === "new_window") {
      deps.open(deps.locationHref(), "_blank", "noopener");
      return;
    }
    if (command === "send") {
      const current = openSession();
      const id = await current;
      const r = await api(`/api/send?session=${encodeURIComponent(id)}`, String(args?.line));
      if (!r.ok) {
        if (r.status === 401 || r.status === 410) {
          if (session === current) session = undefined;
        }
        throw new Error(await readError(r));
      }
      return;
    }
    if (command === "recv") {
      // recv: the next line, asking for more when there is none.
      while (!lines.length) {
        let current: Promise<string> | undefined;
        let r: Response | undefined;
        try {
          current = openSession();
          const id = await current;
          r = await api(`/api/recv?session=${encodeURIComponent(id)}`);
        } catch {
          r = undefined;
        }
        // Gone, dropped, or timed out: a new connection, a new hello.
        if (!r || r.status === 410 || r.status === 401) {
          if (current !== undefined && session === current) session = undefined;
          await deps.sleep(retryMs);
        } else if (r.ok) {
          try {
            const batch = (await r.json()) as unknown;
            if (Array.isArray(batch)) lines.push(...batch.map((v) => JSON.stringify(v)));
            else await deps.sleep(retryMs);
          } catch {
            await deps.sleep(retryMs);
          }
        } else {
          await deps.sleep(retryMs);
        }
      }
      return lines.shift();
    }
    throw new Error(`command not available over network: ${command}`);
  };

  const pair = async (code: string, name: string) => {
    const r = await api("/api/pair", JSON.stringify({ code, name }));
    if (!r.ok) throw new Error(await readError(r));
    paired();
  };

  return {
    invoke,
    openSession,
    pair,
    isUnpaired: () => unpaired,
    clearUnpaired: () => {
      unpaired = false;
    },
  };
}

export type Frame = { type: string; bot?: string; [field: string]: unknown };

let next = 0;
const pending = new Map<number, { resolve: (data: unknown) => void; reject: (e: Error) => void }>();
const listeners = new Set<(frame: Frame) => void>();
let connected = false;

// One screen's mistake must not stop the others hearing the service.
const tell = (frame: Frame) =>
  listeners.forEach((listener) => {
    try {
      listener(frame);
    } catch (e) {
      console.error(e);
    }
  });

// On another device: the same lines, by HTTPS to the service that served this page.
const net = createNetworkTransport({
  fetch: (input, init) => fetch(input, init),
  open: (url, target, features) => window.open(url, target, features),
  locationHref: () => location.href,
  tell,
  sleep,
});

const invoke: Invoke = shell ? shell.invoke : net.invoke;

/** Pairs this device with the code shown in Bate's window. */
export async function pair(code: string, name: string) {
  await net.pair(code, name);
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
  if (inShell || typeof navigator === "undefined" || typeof window === "undefined" || !("serviceWorker" in navigator) || !("PushManager" in window)) return false;
  try {
    await navigator.serviceWorker.register("/sw.js");
    if (typeof Notification === "undefined" || Notification.permission !== "granted") return false;
    const reg = await navigator.serviceWorker.ready;
    let sub = await reg.pushManager.getSubscription();
    if (!sub) {
      const r = await fetchApi(fetch, "/api/push/key");
      if (!r.ok) return false;
      const { publicKey } = (await r.json()) as { publicKey: string };
      sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: decodeBase64Url(publicKey) });
    }
    const resp = await fetchApi(fetch, "/api/push/subscribe", JSON.stringify(sub.toJSON()));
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
const start = win as unknown as { __BATE_QUICK__?: boolean; __BATE_OPEN__?: string } | undefined;
export const inQuickPanel = start?.__BATE_QUICK__ === true;
export const openAtStart = start?.__BATE_OPEN__;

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
  try {
    const look = localStorage.getItem("bate.look");
    return look === "light" || look === "dark" ? look : "system";
  } catch {
    return "system";
  }
};
/** Sets the app's appearance: every window and its frame follow (the shell's; not on another device). */
export const setLook = (look: Look) => {
  try {
    localStorage.setItem("bate.look", look);
  } catch {
    // Storage may be unavailable or full; still apply the theme to the shell.
  }
  return invoke("plugin:app|set_app_theme", { theme: look === "system" ? null : look }) as Promise<void>;
};

/** What a command that failed rejects with: the service's `error`, and its `code` (PROTOCOL.md, "Requests and responses"). */
export type Failure = Error & { code?: string };

/** Sends a command; resolves with its `data`, rejects with the service's `error`. */
/** `T` is the command's `data` as PROTOCOL.md gives it; the service is not checked against it. */
export function request<T = unknown>(type: string, fields: Record<string, unknown> = {}): Promise<T> {
  const id = ++next;
  // Not `Promise.withResolvers`: the system web view of macOS 13 may not have it.
  return new Promise<T>((resolve, reject) => {
    pending.set(id, { resolve: (data) => resolve(data as T), reject });
    invoke("send", { line: JSON.stringify({ ...fields, id, type }) }).catch((e) => {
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
  else if (net.isUnpaired()) listener({ type: "unpaired" });
  return () => listeners.delete(listener);
}

function handleFrame(frame: Frame) {
  if (frame.type === "response") {
    if (typeof frame.id !== "number") return;
    const waiting = pending.get(frame.id);
    pending.delete(frame.id);
    if (frame.success) waiting?.resolve(frame.data);
    else {
      const message = typeof frame.error === "string" ? frame.error : "failed";
      const code = typeof frame.code === "string" ? frame.code : undefined;
      waiting?.reject(Object.assign(new Error(message), { code }));
    }
  } else if (frame.type === "hello") {
    // A new connection: what was asked on the old one gets no reply.
    connected = false;
    for (const waiting of pending.values()) waiting.reject(new Error("the service restarted"));
    pending.clear();
    // Not awaited: its reply comes through this loop.
    request("hello", { protocol: 1 }).then(
      () => {
        net.clearUnpaired();
        connected = true;
        tell({ type: "connected" });
      },
      (e) => tell({ type: "failed", error: String(e) }),
    );
  } else {
    tell(frame);
  }
}

/** Runs the frame receive loop, recovering from transient `recv` or JSON errors instead of terminating. */
export async function runPump(
  recv: () => Promise<unknown>,
  onFrame: (frame: Frame) => void,
  onError: (e: unknown) => void,
  wait: () => Promise<void>,
  signal?: AbortSignal,
): Promise<void> {
  while (!signal?.aborted) {
    try {
      const raw = await recv();
      if (signal?.aborted) break;
      onFrame(JSON.parse(String(raw)) as Frame);
    } catch (e) {
      if (signal?.aborted) break;
      onError(e);
      await wait();
    }
  }
}

if (typeof window !== "undefined") {
  void runPump(
    () => invoke("recv"),
    handleFrame,
    (e) => tell({ type: "failed", error: String(e) }),
    () => sleep(RETRY_MS),
  );
}

/** Opens an address in the user's browser: the shell turns the view's navigation into that. */
// A new window is the one way out of the page: the shell sends it to the user's browser.
export const openInBrowser = (url: string) => {
  const safe = safeExternalUrl(url);
  if (safe) window.open(safe, "_blank", "noopener,noreferrer");
};
