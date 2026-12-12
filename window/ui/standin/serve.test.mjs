import assert from "node:assert/strict";
import { request } from "node:http";
import { test } from "node:test";
import { answers } from "./answers.mjs";
import { createStandinServer } from "./serve.mjs";
import { decodeScreenName, resolveStandinAnswer } from "./shell.mjs";

const httpGet = (port, path) =>
  new Promise((resolve, reject) => {
    const req = request({ hostname: "127.0.0.1", port, path, method: "GET" }, (res) => {
      let body = "";
      res.setEncoding("utf8");
      res.on("data", (chunk) => (body += chunk));
      res.on("end", () => resolve({ status: res.statusCode, body }));
    });
    req.on("error", reject);
    req.end();
  });

test("stand-in server returns 400 on malformed percent-encoding without crashing", async () => {
  const server = createStandinServer("<!doctype html><html><head></head><body>ok</body></html>");
  await new Promise((listening) => server.listen(0, "127.0.0.1", listening));
  try {
    const { port } = server.address();
    const bad = await httpGet(port, "/%E0%A4%A");
    assert.equal(bad.status, 400);

    // Server remains healthy and serves subsequent requests.
    const ok = await httpGet(port, "/");
    assert.equal(ok.status, 200);
    assert.match(ok.body, /ok/);
  } finally {
    server.close();
    server.closeAllConnections();
  }
});

test("stand-in shell rejects prototype-chain keys and guards malformed screen pathnames", () => {
  const table = answers(0);
  assert.throws(() => resolveStandinAnswer(table, "toString", {}), /not in the stand-in: toString/);
  assert.throws(() => resolveStandinAnswer(table, "constructor", {}), /not in the stand-in: constructor/);
  assert.throws(() => resolveStandinAnswer(table, "__proto__", {}), /not in the stand-in: __proto__/);
  assert.deepEqual(resolveStandinAnswer({ ping: (fields) => ({ pong: fields.n }) }, "ping", { n: 2 }), { pong: 2 });

  assert.equal(decodeScreenName("/chat"), "chat");
  assert.equal(decodeScreenName("/%E0%A4%A"), "");
});
