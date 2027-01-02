import assert from "node:assert/strict";
import { test } from "node:test";
import {
  allowWebPush,
  createNetworkTransport,
  openInBrowser,
  registerWebPush,
  request,
  runPump,
  safeExternalUrl,
  savedLook,
  setLook,
  type Frame,
} from "./service.ts";

function stubGlobal(name: string, value: unknown): () => void {
  const prev = Object.getOwnPropertyDescriptor(globalThis, name);
  Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  return () => {
    if (prev) Object.defineProperty(globalThis, name, prev);
    else Reflect.deleteProperty(globalThis, name);
  };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
}

test("safeExternalUrl allows only http, https, and mailto URLs", () => {
  assert.equal(safeExternalUrl("https://example.com/?from=page"), "https://example.com/?from=page");
  assert.equal(safeExternalUrl("http://localhost:8080/path"), "http://localhost:8080/path");
  assert.equal(safeExternalUrl("mailto:ada@example.com"), "mailto:ada@example.com");

  for (const bad of [
    "",
    "javascript:alert(1)",
    "  javascript:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "file:///etc/passwd",
    "botfile://localhost/b1/a.html",
    "vbscript:msgbox(1)",
    "/relative/path",
    "//example.com/protocol-relative",
  ]) {
    assert.equal(safeExternalUrl(bad), undefined, `expected blocked URL: ${JSON.stringify(bad)}`);
  }
});

test("openInBrowser validates scheme and opens with noopener,noreferrer", () => {
  const calls: Array<[unknown, unknown, unknown]> = [];
  const restore = stubGlobal("window", {
    open: (url: unknown, target: unknown, features: unknown) => {
      calls.push([url, target, features]);
      return null;
    },
  });
  try {
    openInBrowser("https://example.com/a");
    openInBrowser("javascript:alert(1)");
    openInBrowser("data:text/html,hi");
    assert.deepEqual(calls, [["https://example.com/a", "_blank", "noopener,noreferrer"]]);
  } finally {
    restore();
  }
});

test("openSession recovers cleanly after transient fetch failures without caching a rejected promise", async () => {
  let attempts = 0;
  let sleeps = 0;
  const transport = createNetworkTransport({
    fetch: async (input: RequestInfo | URL) => {
      assert.equal(String(input), "/api/session");
      attempts++;
      if (attempts === 1) throw new TypeError("Failed to fetch");
      if (attempts === 2) return new Response("<html>502 Bad Gateway</html>", { status: 502 });
      return jsonResponse({ session: "sess-recovered" });
    },
    open: () => null,
    locationHref: () => "https://bate.local/",
    tell: () => {},
    sleep: async () => {
      sleeps++;
    },
    retryMs: 0,
  });

  const id = await transport.openSession();
  assert.equal(id, "sess-recovered");
  assert.equal(attempts, 3);
  assert.equal(sleeps, 2);
});

test("concurrent openSession callers share one paired gate and both resolve after pairing", async () => {
  let sessionCalls = 0;
  let pairedOk = false;
  const events: Frame[] = [];

  const transport = createNetworkTransport({
    fetch: async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === "/api/session") {
        sessionCalls++;
        if (!pairedOk) return jsonResponse({ error: "unpaired" }, 401);
        return jsonResponse({ session: "sess-paired" });
      }
      if (url === "/api/pair") {
        pairedOk = true;
        return jsonResponse({ ok: true });
      }
      throw new Error(`unexpected fetch: ${url}`);
    },
    open: () => null,
    locationHref: () => "https://bate.local/",
    tell: (f) => events.push(f),
    sleep: async () => {},
    retryMs: 0,
  });

  const first = transport.openSession();
  const second = transport.openSession();
  // Let the initial /api/session 401 settle so openSession is awaiting the paired gate.
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(sessionCalls, 1);
  assert.equal(transport.isUnpaired(), true);
  assert.deepEqual(events, [{ type: "unpaired" }]);

  // Another concurrent caller while awaiting paired must still reuse the same in-flight promise.
  const third = transport.openSession();
  assert.equal(sessionCalls, 1);

  await transport.pair("123456", "iPhone");
  const results = await Promise.all([first, second, third]);
  assert.deepEqual(results, ["sess-paired", "sess-paired", "sess-paired"]);
  assert.equal(sessionCalls, 2);
});

test("overNetwork rejects unknown shell-only commands without calling /api/recv", async () => {
  const urls: string[] = [];
  const transport = createNetworkTransport({
    fetch: async (input: RequestInfo | URL) => {
      urls.push(String(input));
      return jsonResponse({ session: "s1" });
    },
    open: () => null,
    locationHref: () => "https://bate.local/",
    tell: () => {},
    sleep: async () => {},
    retryMs: 0,
  });

  for (const cmd of ["set_badge", "pick_path", "service_note", "start_dictation", "plugin:app|set_app_theme"]) {
    await assert.rejects(() => transport.invoke(cmd, {}), /not available over network/);
  }
  assert.deepEqual(urls, []);
});

test("overNetwork encodes session query param, handles non-JSON errors, clears session on 401/410, and passes noopener on new_window", async () => {
  const urls: string[] = [];
  const opened: Array<[unknown, unknown, unknown]> = [];
  let sessionCount = 0;
  let sendCount = 0;

  const transport = createNetworkTransport({
    fetch: async (input: RequestInfo | URL) => {
      const url = String(input);
      urls.push(url);
      if (url === "/api/session") {
        sessionCount++;
        return jsonResponse({ session: sessionCount === 1 ? "a+b/c=d&x=1" : "s2" });
      }
      if (url.startsWith("/api/send?")) {
        sendCount++;
        if (sendCount === 1) return new Response("<html>502 Bad Gateway</html>", { status: 502 });
        if (sendCount === 2) return new Response("expired", { status: 410 });
        return jsonResponse({ ok: true });
      }
      if (url.startsWith("/api/recv?")) {
        return jsonResponse([{ type: "ping" }]);
      }
      if (url === "/api/pair") {
        return new Response("<html>503</html>", { status: 503 });
      }
      throw new Error(`unexpected url: ${url}`);
    },
    open: (url, target, features) => {
      opened.push([url, target, features]);
      return null;
    },
    locationHref: () => "https://bate.local/app",
    tell: () => {},
    sleep: async () => {},
    retryMs: 0,
  });

  await transport.invoke("new_window");
  assert.deepEqual(opened, [["https://bate.local/app", "_blank", "noopener"]]);

  // Non-JSON 502 error falls back to "HTTP 502" without crashing JSON.parse.
  await assert.rejects(() => transport.invoke("send", { line: "{}" }), /HTTP 502/);
  assert.equal(urls[1], "/api/send?session=a%2Bb%2Fc%3Dd%26x%3D1");

  // 410 clears the cached session so the next send opens a fresh session.
  await assert.rejects(() => transport.invoke("send", { line: "{}" }), /HTTP 410/);
  await transport.invoke("send", { line: "{}" });
  assert.equal(sessionCount, 2);
  assert.equal(urls[urls.length - 1], "/api/send?session=s2");

  // recv encodes session query param too.
  const line = await transport.invoke("recv");
  assert.equal(line, JSON.stringify({ type: "ping" }));
  assert.equal(urls[urls.length - 1], "/api/recv?session=s2");

  // pair handles non-JSON error bodies cleanly.
  await assert.rejects(() => transport.pair("000000", "Phone"), /HTTP 503/);
});

/** A transport whose `recv` is answered by `answers`, one each; sessions are `s1`, `s2`, and so on. */
function receiving(answers: ((signal: AbortSignal) => Promise<Response>)[]) {
  const asked: string[] = [];
  let sessions = 0;
  const transport = createNetworkTransport({
    fetch: async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === "/api/session") return jsonResponse({ session: `s${++sessions}` });
      asked.push(url);
      const answer = answers.shift();
      assert.ok(answer, `unexpected fetch: ${url}`);
      assert.ok(init?.signal);
      return answer(init.signal);
    },
    open: () => null,
    locationHref: () => "https://bate.local/",
    tell: () => {},
    sleep: async () => {},
    retryMs: 0,
    deadlineMs: 1,
  });
  return { transport, asked };
}

test("lines that cannot be read are not skipped: the page starts a new session", async () => {
  for (const body of ["[{\"type\":\"transc", "{}"]) {
    const { transport, asked } = receiving([async () => new Response(body), async () => jsonResponse([{ type: "hello" }])]);
    assert.equal(await transport.invoke("recv"), JSON.stringify({ type: "hello" }));
    assert.deepEqual(asked, ["/api/recv?session=s1", "/api/recv?session=s2"]);
  }
});

test("a wait for lines that nobody answers ends, and the page starts a new session", async () => {
  const { transport, asked } = receiving([
    (signal) => new Promise((_, reject) => signal.addEventListener("abort", () => reject(signal.reason))),
    async () => jsonResponse([{ type: "hello" }]),
  ]);
  assert.equal(await transport.invoke("recv"), JSON.stringify({ type: "hello" }));
  assert.deepEqual(asked, ["/api/recv?session=s1", "/api/recv?session=s2"]);
});

test("a command waits for the change asked before it, also when that one fails; a file's part holds up nothing", async () => {
  const sent: string[] = [];
  const answer = new Map<string, (r: Response) => void>();
  const transport = createNetworkTransport({
    fetch: async (input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input) === "/api/session") return jsonResponse({ session: "s1" });
      const line = String(init?.body);
      sent.push(line);
      return new Promise<Response>((done) => answer.set(line, done));
    },
    open: () => null,
    locationHref: () => "https://bate.local/",
    tell: () => {},
    sleep: async () => {},
    retryMs: 0,
  });
  const settled = () => new Promise<void>((done) => setImmediate(done));
  const send = (type: string) => transport.invoke("send", { type, line: type });

  const calls = [send("attach"), send("list_bots"), send("list_queue"), send("set_draft"), send("prompt"), send("get_draft")];
  const draft = assert.rejects(calls[3], /HTTP 500/);
  await settled();
  assert.deepEqual(sent.sort(), ["attach", "list_bots", "list_queue", "set_draft"]);
  answer.get("set_draft")!(new Response("", { status: 500 }));
  await draft;
  await settled();
  assert.deepEqual(sent.slice(4), ["prompt"]);
  answer.get("prompt")!(jsonResponse({}));
  await settled();
  assert.deepEqual(sent.slice(5), ["get_draft"]);
  for (const type of ["attach", "list_bots", "list_queue", "get_draft"]) answer.get(type)!(jsonResponse({}));
  await Promise.all(calls.filter((_, i) => i !== 3));
});

test("request places id and type after caller fields so they cannot be clobbered", async () => {
  let sentBody = "";
  const restoreFetch = stubGlobal("fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url === "/api/session") return jsonResponse({ session: "req-test" });
    if (url.startsWith("/api/send?")) {
      sentBody = String(init?.body ?? "");
      return jsonResponse({ error: "captured" }, 500);
    }
    throw new Error(`unexpected fetch: ${url}`);
  });
  try {
    await assert.rejects(() => request("list_bots", { id: 99999, type: "delete_bot", extra: "ok" }), /captured/);
    const parsed = JSON.parse(sentBody) as { id: unknown; type: unknown; extra: unknown };
    assert.equal(parsed.type, "list_bots");
    assert.equal(typeof parsed.id, "number");
    assert.notEqual(parsed.id, 99999);
    assert.equal(parsed.extra, "ok");
  } finally {
    restoreFetch();
  }
});

test("savedLook and setLook handle throwing localStorage safely", async () => {
  const restoreStorage = stubGlobal("localStorage", {
    getItem: () => {
      throw new Error("SecurityError");
    },
    setItem: () => {
      throw new Error("QuotaExceededError");
    },
  });
  try {
    assert.equal(savedLook(), "system");
    // Over network, setLook still attempts the shell command (which rejects over network) rather than throwing synchronously on storage.
    await assert.rejects(() => setLook("dark"), /not available over network/);
  } finally {
    restoreStorage();
  }
});

test("registerWebPush awaits navigator.serviceWorker.ready before calling pushManager.subscribe", async () => {
  const order: string[] = [];
  let resolveReady!: (reg: unknown) => void;
  const ready = new Promise((resolve) => {
    resolveReady = resolve;
  });

  const activeReg = {
    pushManager: {
      getSubscription: async () => {
        order.push("getSubscription");
        return null;
      },
      subscribe: async () => {
        order.push("subscribe");
        return { toJSON: () => ({ endpoint: "https://push.example/1" }) };
      },
    },
  };

  const restores = [
    stubGlobal("window", { PushManager: function PushManager() {} }),
    stubGlobal("Notification", { permission: "granted" }),
    stubGlobal("navigator", {
      serviceWorker: {
        register: async (script: string) => {
          order.push(`register:${script}`);
          return {
            pushManager: {
              getSubscription: async () => {
                throw new Error("should not use unready registration");
              },
              subscribe: async () => {
                throw new Error("should not use unready registration");
              },
            },
          };
        },
        ready,
      },
    }),
    stubGlobal("fetch", async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === "/api/push/key") return jsonResponse({ publicKey: "AQID" });
      if (url === "/api/push/subscribe") {
        order.push("post-subscribe");
        return jsonResponse({ ok: true });
      }
      throw new Error(`unexpected fetch: ${url}`);
    }),
  ];

  try {
    const pendingPush = registerWebPush();
    await new Promise((r) => setTimeout(r, 0));
    assert.deepEqual(order, ["register:/sw.js"]);
    order.push("ready-resolved");
    resolveReady(activeReg);
    assert.equal(await pendingPush, true);
    assert.deepEqual(order, ["register:/sw.js", "ready-resolved", "getSubscription", "subscribe", "post-subscribe"]);
  } finally {
    for (const restore of restores.reverse()) restore();
  }
});

/** A browser with a subscription made with the key `used`, if given, and a service whose key is `AQID` (1, 2, 3). */
function pushBrowser(used?: number[], permission = "granted") {
  const did: string[] = [];
  const subscription = (endpoint: string, key?: number[]) => ({
    options: { applicationServerKey: key ? new Uint8Array(key).buffer : null },
    unsubscribe: async () => did.push("unsubscribe"),
    toJSON: () => ({ endpoint }),
  });
  const pushManager = {
    getSubscription: async () => (used ? subscription("old", used) : null),
    subscribe: async () => (did.push("subscribe"), subscription("new")),
  };
  const Notification = {
    permission: "default",
    requestPermission: async () => (did.push("ask"), (Notification.permission = permission)),
  };
  const restores = [
    stubGlobal("window", { PushManager: function PushManager() {} }),
    stubGlobal("Notification", Notification),
    stubGlobal("navigator", { serviceWorker: { register: async () => {}, ready: Promise.resolve({ pushManager }) } }),
    stubGlobal("fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input) === "/api/push/key") return jsonResponse({ publicKey: "AQID" });
      did.push(`post ${(JSON.parse(String(init?.body)) as { endpoint: string }).endpoint}`);
      return jsonResponse({ ok: true });
    }),
  ];
  return { did, Notification, restore: () => restores.reverse().forEach((put) => put()) };
}

test("a subscription made with another key is made anew, one with the service's key is kept", async () => {
  for (const [used, expected] of [
    [[1, 2, 3], ["post old"]],
    [[9, 9, 9], ["unsubscribe", "subscribe", "post new"]],
  ] as const) {
    const browser = pushBrowser([...used]);
    browser.Notification.permission = "granted";
    try {
      assert.equal(await registerWebPush(), true);
      assert.deepEqual(browser.did, expected);
    } finally {
      browser.restore();
    }
  }
});

test("notifications are asked for, and the device subscribed once they are allowed", async () => {
  for (const [permission, expected] of [
    ["granted", ["ask", "subscribe", "post new"]],
    ["denied", ["ask"]],
  ] as const) {
    const browser = pushBrowser(undefined, permission);
    try {
      assert.equal(await registerWebPush(), false);
      assert.equal(await allowWebPush(), permission);
      assert.deepEqual(browser.did, expected);
    } finally {
      browser.restore();
    }
  }
});

test("runPump recovers from recv errors instead of terminating permanently", async () => {
  const controller = new AbortController();
  const frames: Frame[] = [];
  const errors: string[] = [];
  let calls = 0;

  await runPump(
    async () => {
      calls++;
      if (calls === 1) throw new Error("transient recv failure");
      if (calls === 2) return JSON.stringify({ type: "recovered" });
      controller.abort();
      return JSON.stringify({ type: "ignored" });
    },
    (f) => frames.push(f),
    (e) => errors.push(String(e)),
    async () => {},
    controller.signal,
  );

  assert.equal(errors.length, 1);
  assert.match(errors[0], /transient recv failure/);
  assert.deepEqual(frames, [{ type: "recovered" }]);
});
