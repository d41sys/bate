import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

const SW_SOURCE = readFileSync(new URL("../public/sw.js", import.meta.url), "utf8");

interface NotificationCall {
  title: string;
  options: {
    body?: unknown;
    tag?: unknown;
    icon?: unknown;
  };
}

interface FetchCall {
  url: string;
  init: {
    method?: string;
    headers?: Record<string, string>;
    credentials?: string;
    body?: string;
  };
}

interface MockWindowClient {
  focus: () => Promise<void>;
}

interface MockSubscription {
  endpoint: string;
  options?: Record<string, unknown>;
  toJSON?: () => Record<string, unknown>;
}

interface SwHarness {
  dispatch: (type: string, event: Record<string, unknown>) => Promise<void>;
  notifications: NotificationCall[];
  openedUrls: string[];
  subscribeArgs: unknown[];
  fetchCalls: FetchCall[];
}

interface HarnessOptions {
  clients?: MockWindowClient[];
  subscribeResult?: MockSubscription | null;
  subscribeError?: Error;
}

function loadServiceWorker(opts: HarnessOptions = {}): SwHarness {
  const listeners = new Map<string, Array<(event: Record<string, unknown>) => void>>();
  const notifications: NotificationCall[] = [];
  const openedUrls: string[] = [];
  const subscribeArgs: unknown[] = [];
  const fetchCalls: FetchCall[] = [];

  const sandbox: Record<string, unknown> = {
    addEventListener(type: string, fn: (event: Record<string, unknown>) => void) {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    registration: {
      showNotification(title: string, options: NotificationCall["options"]) {
        notifications.push({ title, options });
        return Promise.resolve();
      },
      pushManager: {
        subscribe(options: unknown) {
          subscribeArgs.push(options);
          if (opts.subscribeError) return Promise.reject(opts.subscribeError);
          return Promise.resolve(opts.subscribeResult ?? null);
        },
      },
    },
    clients: {
      matchAll() {
        return Promise.resolve(opts.clients ?? []);
      },
      openWindow(url: string) {
        openedUrls.push(url);
        return Promise.resolve();
      },
    },
    fetch(url: string, init: FetchCall["init"]) {
      fetchCalls.push({ url, init });
      return Promise.resolve({ ok: true, status: 200 });
    },
  };
  sandbox.self = sandbox;

  vm.runInNewContext(SW_SOURCE, sandbox, { filename: "sw.js" });

  return {
    async dispatch(type: string, event: Record<string, unknown>) {
      const waits: Promise<unknown>[] = [];
      const fullEvent = {
        ...event,
        waitUntil(promise: Promise<unknown>) {
          waits.push(Promise.resolve(promise));
        },
      };
      for (const listener of listeners.get(type) ?? []) {
        listener(fullEvent);
      }
      await Promise.all(waits);
    },
    notifications,
    openedUrls,
    subscribeArgs,
    fetchCalls,
  };
}

test("push parses valid JSON object with string fields", async () => {
  const sw = loadServiceWorker();
  await sw.dispatch("push", {
    data: {
      json: () => ({ title: "Deploy bot", body: "Ready for approval", tag: "bot-1" }),
      text: () => "",
    },
  });

  assert.equal(sw.notifications.length, 1);
  assert.equal(sw.notifications[0].title, "Deploy bot");
  assert.equal(sw.notifications[0].options.body, "Ready for approval");
  assert.equal(sw.notifications[0].options.tag, "bot-1");
  assert.equal(sw.notifications[0].options.icon, "/icon.svg");
});

test("push treats a JSON string payload as the notification body", async () => {
  const sw = loadServiceWorker();
  await sw.dispatch("push", {
    data: {
      json: () => "Bot needs input",
      text: () => '"Bot needs input"',
    },
  });

  assert.equal(sw.notifications.length, 1);
  assert.equal(sw.notifications[0].title, "Bate");
  assert.equal(sw.notifications[0].options.body, "Bot needs input");
  assert.equal(sw.notifications[0].options.tag, "bate");
});

test("push falls back cleanly on JSON null, number, boolean, and array payloads", async () => {
  for (const payload of [null, 42, true, ["unexpected"]]) {
    const sw = loadServiceWorker();
    await sw.dispatch("push", {
      data: {
        json: () => payload,
        text: () => String(payload),
      },
    });

    assert.equal(sw.notifications.length, 1);
    assert.equal(sw.notifications[0].title, "Bate");
    assert.equal(sw.notifications[0].options.body, "");
    assert.equal(sw.notifications[0].options.tag, "bate");
  }
});

test("push ignores non-string fields such as objects with null toString", async () => {
  const sw = loadServiceWorker();
  await sw.dispatch("push", {
    data: {
      json: () => ({
        title: { toString: null },
        body: { toString: null },
        tag: 123,
      }),
      text: () => "ignored",
    },
  });

  assert.equal(sw.notifications.length, 1);
  assert.equal(sw.notifications[0].title, "Bate");
  assert.equal(sw.notifications[0].options.body, "");
  assert.equal(sw.notifications[0].options.tag, "bate");
});

test("push falls back to text when json throws, and to safe defaults when text also throws", async () => {
  const swText = loadServiceWorker();
  await swText.dispatch("push", {
    data: {
      json: () => {
        throw new SyntaxError("invalid json");
      },
      text: () => "Plain text alert",
    },
  });
  assert.equal(swText.notifications.length, 1);
  assert.equal(swText.notifications[0].title, "Bate");
  assert.equal(swText.notifications[0].options.body, "Plain text alert");
  assert.equal(swText.notifications[0].options.tag, "bate");

  const swBothThrow = loadServiceWorker();
  await swBothThrow.dispatch("push", {
    data: {
      json: () => {
        throw new SyntaxError("invalid json");
      },
      text: () => {
        throw new TypeError("unreadable payload");
      },
    },
  });
  assert.equal(swBothThrow.notifications.length, 1);
  assert.equal(swBothThrow.notifications[0].title, "Bate");
  assert.equal(swBothThrow.notifications[0].options.body, "");
  assert.equal(swBothThrow.notifications[0].options.tag, "bate");
});

test("push shows safe fallback notification when event.data is absent", async () => {
  const sw = loadServiceWorker();
  await sw.dispatch("push", { data: null });

  assert.equal(sw.notifications.length, 1);
  assert.equal(sw.notifications[0].title, "Bate");
  assert.equal(sw.notifications[0].options.body, "");
  assert.equal(sw.notifications[0].options.tag, "bate");
});

test("notificationclick focuses an existing window client when focus succeeds", async () => {
  let focused = false;
  let closed = false;
  const sw = loadServiceWorker({
    clients: [
      {
        focus() {
          focused = true;
          return Promise.resolve();
        },
      },
    ],
  });

  await sw.dispatch("notificationclick", {
    notification: {
      close() {
        closed = true;
      },
    },
  });

  assert.equal(closed, true);
  assert.equal(focused, true);
  assert.deepEqual(sw.openedUrls, []);
});

test("notificationclick falls back to openWindow('/') when focus() rejects or no client exists", async () => {
  const swReject = loadServiceWorker({
    clients: [
      {
        focus() {
          return Promise.reject(new Error("window cannot be focused"));
        },
      },
    ],
  });
  await swReject.dispatch("notificationclick", {
    notification: { close() {} },
  });
  assert.deepEqual(swReject.openedUrls, ["/"]);

  const swEmpty = loadServiceWorker({ clients: [] });
  await swEmpty.dispatch("notificationclick", {
    notification: { close() {} },
  });
  assert.deepEqual(swEmpty.openedUrls, ["/"]);
});

test("pushsubscriptionchange re-subscribes with oldSubscription options and POSTs to /api/push/subscribe", async () => {
  const rotatedJson = {
    endpoint: "https://push.example/sub-2",
    keys: { p256dh: "p256-key", auth: "auth-secret" },
  };
  const sw = loadServiceWorker({
    subscribeResult: {
      endpoint: rotatedJson.endpoint,
      toJSON: () => rotatedJson,
    },
  });

  const oldOptions = { userVisibleOnly: true, applicationServerKey: new Uint8Array([1, 2, 3]) };
  await sw.dispatch("pushsubscriptionchange", {
    oldSubscription: { endpoint: "https://push.example/sub-1", options: oldOptions },
  });

  assert.equal(sw.subscribeArgs.length, 1);
  assert.equal(sw.subscribeArgs[0], oldOptions);
  assert.equal(sw.fetchCalls.length, 1);
  assert.equal(sw.fetchCalls[0].url, "/api/push/subscribe");
  assert.equal(sw.fetchCalls[0].init.method, "POST");
  assert.equal(sw.fetchCalls[0].init.credentials, "same-origin");
  assert.equal(sw.fetchCalls[0].init.headers?.["content-type"], "application/json");
  assert.equal(sw.fetchCalls[0].init.headers?.["x-bate"], "1");
  assert.deepEqual(JSON.parse(sw.fetchCalls[0].init.body ?? ""), rotatedJson);
});

test("pushsubscriptionchange uses event.newSubscription directly when provided", async () => {
  const sw = loadServiceWorker();
  const newJson = {
    endpoint: "https://push.example/sub-new",
    keys: { p256dh: "new-p256", auth: "new-auth" },
  };

  await sw.dispatch("pushsubscriptionchange", {
    newSubscription: {
      endpoint: newJson.endpoint,
      toJSON: () => newJson,
    },
  });

  assert.equal(sw.subscribeArgs.length, 0);
  assert.equal(sw.fetchCalls.length, 1);
  assert.equal(sw.fetchCalls[0].url, "/api/push/subscribe");
  assert.equal(sw.fetchCalls[0].init.method, "POST");
  assert.equal(sw.fetchCalls[0].init.headers?.["x-bate"], "1");
  assert.deepEqual(JSON.parse(sw.fetchCalls[0].init.body ?? ""), newJson);
});

test("pushsubscriptionchange defaults to { userVisibleOnly: true } when oldSubscription is absent", async () => {
  const fallbackSub = {
    endpoint: "https://push.example/sub-3",
    keys: { p256dh: "k3", auth: "a3" },
  };
  const sw = loadServiceWorker({
    subscribeResult: {
      endpoint: fallbackSub.endpoint,
      toJSON: () => fallbackSub,
    },
  });

  await sw.dispatch("pushsubscriptionchange", {});

  assert.equal(sw.subscribeArgs.length, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(sw.subscribeArgs[0])), { userVisibleOnly: true });
  assert.equal(sw.fetchCalls.length, 1);
  assert.equal(sw.fetchCalls[0].url, "/api/push/subscribe");
});
