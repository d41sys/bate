import assert from "node:assert/strict";
import { test } from "node:test";
import { buildConnectorPayload, formatKvLines, maskedKvSummary, parseEnvLines, parseHeaderLines } from "./connectors.ts";

const synth = (...parts: string[]) => parts.join("-");

test("parseEnvLines parses valid lines, ignores blanks, and splits on the first equals sign", () => {
  const val = synth("cfg", "alpha", "9");
  const out = parseEnvLines(`\n  \nAPI_HOST=example.com\nQUERY=a=b=c\nEMPTY=\n_LOCAL_2=${val}\r\n`);
  assert.deepEqual(out, {
    ok: true,
    value: {
      API_HOST: "example.com",
      QUERY: "a=b=c",
      EMPTY: "",
      _LOCAL_2: val,
    },
  });
  assert.deepEqual(parseEnvLines("  \n\n "), { ok: true, value: {} });
});

test("parseEnvLines rejects malformed names, missing separators, control characters, and duplicates", () => {
  assert.equal(parseEnvLines("NO_SEP").ok, false);
  assert.equal(parseEnvLines("1BAD=value").ok, false);
  assert.equal(parseEnvLines("BAD-KEY=value").ok, false);
  assert.equal(parseEnvLines("=value").ok, false);
  assert.equal(parseEnvLines("A=1\nA=2").ok, false);
  assert.equal(parseEnvLines("A=ok\x00bad").ok, false);
  assert.equal(parseEnvLines("A=ok\x1fbad").ok, false);
  assert.equal(parseEnvLines("A=ok\x7fbad").ok, false);
  assert.equal(parseEnvLines("A=ok\rbad").ok, false);
  assert.equal(parseEnvLines("__proto__=polluted").ok, false);
  assert.equal(parseEnvLines("__PROTO__=polluted").ok, false);
  assert.equal(parseEnvLines("constructor=polluted").ok, false);
  assert.equal(parseEnvLines("prototype=polluted").ok, false);
});

test("parseHeaderLines accepts RFC 9110 token names with colon or equals separators", () => {
  const marker = synth("hdr", "demo", "42");
  const out = parseHeaderLines(`\nX-Region: eu-west\nX-Url=https://example.com/?a=1\nX-Pair: k=v:2\nX-Custom_1!#$%&'*+-.^_\`|~: ${marker}\r\n`);
  assert.deepEqual(out, {
    ok: true,
    value: {
      "X-Region": "eu-west",
      "X-Url": "https://example.com/?a=1",
      "X-Pair": "k=v:2",
      "X-Custom_1!#$%&'*+-.^_`|~": marker,
    },
  });
  assert.deepEqual(parseHeaderLines(" \n "), { ok: true, value: {} });
});

test("parseHeaderLines rejects invalid RFC 9110 names, empty values, control chars, and case-insensitive duplicates", () => {
  assert.equal(parseHeaderLines("NoSeparator").ok, false);
  assert.equal(parseHeaderLines("Bad Name: value").ok, false);
  assert.equal(parseHeaderLines("Bad(Name): value").ok, false);
  assert.equal(parseHeaderLines("Bad/Name: value").ok, false);
  assert.equal(parseHeaderLines(": value").ok, false);
  assert.equal(parseHeaderLines("X-Empty:   ").ok, false);
  assert.equal(parseHeaderLines("X-Empty=").ok, false);
  assert.equal(parseHeaderLines("X-Null: a\x00b").ok, false);
  assert.equal(parseHeaderLines("X-CR: a\rb").ok, false);
  assert.equal(parseHeaderLines("X-Del: a\x7fb").ok, false);
  assert.equal(parseHeaderLines("X-Region: one\nx-region: two").ok, false);
  assert.equal(parseHeaderLines("__proto__: polluted").ok, false);
  assert.equal(parseHeaderLines("__PROTO__: polluted").ok, false);
  assert.equal(parseHeaderLines("Constructor: polluted").ok, false);
  assert.equal(parseHeaderLines("prototype: polluted").ok, false);
});

test("formatKvLines sorts keys and joins with the requested separator", () => {
  assert.equal(formatKvLines(undefined, "="), "");
  assert.equal(formatKvLines({}, ": "), "");
  assert.equal(formatKvLines({ REGION: "eu", API_HOST: "example.com" }, "="), "API_HOST=example.com\nREGION=eu");
  assert.equal(formatKvLines({ "X-Zone": "1", "X-App": "bate" }, ": "), "X-App: bate\nX-Zone: 1");
});

test("maskedKvSummary returns only sorted key names and never exposes values", () => {
  const hiddenA = synth("opaque", "first", "991");
  const hiddenB = synth("opaque", "second", "442");
  const summary = maskedKvSummary({ REGION: hiddenA, API_HOST: hiddenB });
  assert.equal(summary, "API_HOST, REGION");
  assert.ok(!summary.includes(hiddenA));
  assert.ok(!summary.includes(hiddenB));
  assert.equal(maskedKvSummary(undefined), "");
  assert.equal(maskedKvSummary({}), "");
  assert.equal(maskedKvSummary({ "X-Key": null }), "X-Key");
});

test("buildConnectorPayload includes env, headers, and clientId only when non-empty", () => {
  const plainHttp = buildConnectorPayload({
    name: " docs ",
    type: "http",
    url: " https://example.com/mcp ",
    command: "",
    args: "",
    oauth: false,
    headers: "  \n ",
    clientId: "   ",
  });
  assert.ok(plainHttp.ok);
  assert.deepEqual(plainHttp, {
    ok: true,
    connector: {
      name: "docs",
      enabled: true,
      transport: { type: "http", url: "https://example.com/mcp" },
      oauth: false,
    },
  });
  assert.equal("headers" in plainHttp.connector.transport, false);
  assert.equal("clientId" in plainHttp.connector, false);

  const authHttp = buildConnectorPayload({
    name: "tracker",
    type: "http",
    url: "https://example.com/mcp",
    command: "",
    args: "",
    oauth: true,
    clientId: " app-id-42 ",
    headers: "X-Region: eu-west",
  });
  assert.deepEqual(authHttp, {
    ok: true,
    connector: {
      name: "tracker",
      enabled: true,
      transport: { type: "http", url: "https://example.com/mcp", headers: { "X-Region": "eu-west" } },
      oauth: true,
      clientId: "app-id-42",
    },
  });

  const conflict = buildConnectorPayload({
    name: "tracker",
    type: "http",
    url: "https://example.com/mcp",
    command: "",
    args: "",
    oauth: true,
    headers: `Authorization: ${synth("scheme", "demo")}`,
  });
  assert.equal(conflict.ok, false);

  const plainStdio = buildConnectorPayload({
    name: "local",
    type: "stdio",
    url: "",
    command: " npx ",
    args: "-y\n@acme/tool\n",
    oauth: true,
    clientId: "ignored-on-stdio",
    env: "",
  });
  assert.ok(plainStdio.ok);
  assert.deepEqual(plainStdio, {
    ok: true,
    connector: {
      name: "local",
      enabled: true,
      transport: { type: "stdio", command: "npx", args: ["-y", "@acme/tool"] },
      oauth: false,
    },
  });
  assert.equal("env" in plainStdio.connector.transport, false);
  assert.equal("clientId" in plainStdio.connector, false);

  const envVal = synth("mode", "strict");
  const envStdio = buildConnectorPayload({
    name: "local",
    type: "stdio",
    url: "",
    command: "node",
    args: "server.js",
    oauth: false,
    env: `APP_MODE=${envVal}`,
  });
  assert.deepEqual(envStdio, {
    ok: true,
    connector: {
      name: "local",
      enabled: true,
      transport: { type: "stdio", command: "node", args: ["server.js"], env: { APP_MODE: envVal } },
      oauth: false,
    },
  });
});
