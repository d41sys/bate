// The page's one connection to the service, through the shell's two calls (see PROTOCOL.md,
// "Window ⇄ service"), or, on another device, through the service's own HTTPS (`lan`). Replies
// are matched by id; everything else goes to the listeners.

type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;
const win = typeof window !== "undefined" ? window : undefined;
const shell = (win as unknown as { __TAURI_INTERNALS__?: { invoke: Invoke } } | undefined)?.__TAURI_INTERNALS__;
/** In Bate's own window, not in a browser on another device. */
export const inShell = shell !== undefined;

const RETRY_MS = 2000;
/** How long an answer may take: the service holds `recv` for 25 s when there is no line. A network that went away says nothing, so the page stops waiting by itself. */
const DEADLINE_MS = 60_000;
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

const fetchApi = (fetchFn: FetchFn, path: string, body?: string, signal?: AbortSignal) =>
  fetchFn(path, { method: body === undefined ? "GET" : "POST", headers: { "x-bate": "1" }, body, cache: "no-store", signal });

export type NetworkDeps = {
  fetch: FetchFn;
  open: (url?: string | URL, target?: string, features?: string) => unknown;
  locationHref: () => string;
  tell: (frame: Frame) => void;
  sleep: (ms: number) => Promise<void>;
  retryMs?: number;
  deadlineMs?: number;
};

/** The commands that change nothing: they need not wait for each other. */
const READS = /^(list|get|read|open|search|preview)(_|$)/;

/** Creates the LAN HTTPS transport used when running in a browser on another device. */
export function createNetworkTransport(deps: NetworkDeps) {
  const retryMs = deps.retryMs ?? RETRY_MS;
  let session: Promise<string> | undefined;
  let unpaired = false;
  const lines: string[] = [];
  let paired: () => void = () => {};

  // The session whose commands wait for each other, and the last of them that changes something.
  let ordered: Promise<string> | undefined;
  let change: Promise<unknown> = Promise.resolve();

  /** Calls the service and reads its answer with `read`, body and all, before the deadline. */
  const api = async <T>(path: string, body: string | undefined, read: (r: Response) => T | Promise<T>): Promise<T> => {
    // Not `AbortSignal.timeout`: an older phone may not have it.
    const late = new AbortController();
    const timer = setTimeout(() => late.abort(), deps.deadlineMs ?? DEADLINE_MS);
    try {
      return await read(await fetchApi(deps.fetch, path, body, late.signal));
    } finally {
      clearTimeout(timer);
    }
  };

  const openSession = (): Promise<string> => {
    if (session) return session;
    const current = (async (): Promise<string> => {
      for (;;) {
        let status: number | undefined;
        try {
          const answer = await api("/api/session", "", async (r) => ({ status: r.status, data: r.ok ? ((await r.json()) as { session?: unknown } | null) : undefined }));
          status = answer.status;
          const id = answer.data?.session;
          if (typeof id === "string" && id.length > 0) return id;
        } catch {
          // No answer, or one that cannot be read: tried again.
        }
        if (status === 401) {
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
      if (ordered !== current) {
        ordered = current;
        change = Promise.resolve();
      }
      const post = async () => {
        const id = await current;
        // The page has already said that this one failed: it must not be done later.
        if (session !== current) throw new Error("the service restarted");
        await api(`/api/send?session=${encodeURIComponent(id)}`, String(args?.line), async (r) => {
          if (r.ok) return;
          if ((r.status === 401 || r.status === 410) && session === current) session = undefined;
          throw new Error(await readError(r));
        });
      };
      const type = String(args?.type);
      // A part of a file is long on its way, and only its next part waits for it.
      if (type === "attach") return post();
      // Each call is a request of its own, and the network may swap two: what comes after a change waits for it.
      const sent = change.then(post);
      if (!READS.test(type)) change = sent.catch(() => {});
      return sent;
    }
    if (command === "recv") {
      // recv: the next line, asking for more when there is none.
      while (!lines.length) {
        const current = openSession();
        let batch: unknown;
        // Its lines are lost, or it has none to give: another session starts anew, with a new hello.
        let over = false;
        try {
          const id = await current;
          await api(`/api/recv?session=${encodeURIComponent(id)}`, undefined, async (r) => {
            over = r.ok || r.status === 401 || r.status === 410;
            if (r.ok) batch = await r.json();
          });
        } catch {
          over = true;
        }
        if (Array.isArray(batch)) {
          lines.push(...batch.map((v) => JSON.stringify(v)));
        } else {
          if (over && session === current) session = undefined;
          await deps.sleep(retryMs);
        }
      }
      return lines.shift();
    }
    throw new Error(`command not available over network: ${command}`);
  };

  const pair = async (code: string, name: string) => {
    await api("/api/pair", JSON.stringify({ code, name }), async (r) => {
      if (!r.ok) throw new Error(await readError(r));
    });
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
let connections = 0;
/** How many connections have said hello. */
export const connectionCount = () => connections;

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

const canPush = () =>
  !inShell && typeof navigator !== "undefined" && typeof window !== "undefined" && typeof Notification !== "undefined" && "serviceWorker" in navigator && "PushManager" in window;

/** Whether this browser can show what Bate has to tell: `none` when it cannot at all, else what the person has said of it. */
export const pushPermission = (): NotificationPermission | "none" => (canPush() ? Notification.permission : "none");

/** Subscribes this device with the key the service has now: a subscription made with another one gets nothing. */
async function subscribePush() {
  const reg = await navigator.serviceWorker.ready;
  let sub = await reg.pushManager.getSubscription();
  const r = await fetchApi(fetch, "/api/push/key");
  if (!r.ok) throw new Error(await readError(r));
  const { publicKey } = (await r.json()) as { publicKey: string };
  const key = decodeBase64Url(publicKey);
  const used = sub?.options?.applicationServerKey;
  if (sub && used && !sameBytes(new Uint8Array(used), key)) {
    await sub.unsubscribe();
    sub = null;
  }
  sub ??= await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
  const saved = await fetchApi(fetch, "/api/push/subscribe", JSON.stringify(sub.toJSON()));
  if (!saved.ok) throw new Error(await readError(saved));
}
const sameBytes = (a: Uint8Array, b: Uint8Array) => a.length === b.length && a.every((byte, i) => byte === b[i]);

/** Registers `/sw.js` and subscribes this paired device to Web Push when the browser already grants Notification permission. */
export async function registerWebPush(): Promise<boolean> {
  if (!canPush()) return false;
  try {
    await navigator.serviceWorker.register("/sw.js");
    if (Notification.permission !== "granted") return false;
    await subscribePush();
    return true;
  } catch {
    return false;
  }
}

/** Asks the person to allow notifications on this device, then subscribes it. To be called from a click itself: a browser asks at no other time. */
export async function allowWebPush(): Promise<NotificationPermission> {
  const permission = await Notification.requestPermission();
  if (permission === "granted") {
    await navigator.serviceWorker.register("/sw.js");
    await subscribePush();
  }
  return permission;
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
    invoke("send", { type, line: JSON.stringify({ ...fields, id, type }) }).catch((e) => {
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
        connections += 1;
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
