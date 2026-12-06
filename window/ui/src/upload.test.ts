import assert from "node:assert/strict";
import { test } from "node:test";

type SendHandler = (msg: { id: number; type: string; [k: string]: unknown }) =>
  | { success: true; data: unknown }
  | { success: false; error: string };

const queue: string[] = [];
let wake: (() => void) | undefined;
let onSend: SendHandler = () => ({ success: false, error: "unexpected send" });

const fakeInvoke = async (command: string, args?: Record<string, unknown>) => {
  if (command === "recv") {
    while (queue.length === 0) {
      await new Promise<void>((resolve) => {
        wake = resolve;
      });
    }
    return queue.shift();
  }
  if (command === "send") {
    const msg = JSON.parse(String(args?.line)) as { id: number; type: string; [k: string]: unknown };
    const res = onSend(msg);
    queue.push(JSON.stringify({ id: msg.id, type: "response", ...res }));
    const resolve = wake;
    wake = undefined;
    resolve?.();
    return;
  }
  throw new Error(`unexpected shell command: ${command}`);
};

Object.defineProperty(globalThis, "window", {
  value: { __TAURI_INTERNALS__: { invoke: fakeInvoke } },
  configurable: true,
  writable: true,
});

const { MAX, PART, upload } = await import("./upload.ts");

test("upload rejects files whose declared size exceeds 25 MiB before reading", async () => {
  let readCalled = false;
  const fakeFile = {
    name: "huge.bin",
    size: MAX + 1,
    arrayBuffer: async () => {
      readCalled = true;
      return new ArrayBuffer(0);
    },
  } as unknown as File;

  await assert.rejects(() => upload("b1", fakeFile), /at most 25 MiB/);
  assert.equal(readCalled, false);
});

test("upload re-checks actual byteLength after arrayBuffer() and rejects oversized buffers", async () => {
  let sent = 0;
  onSend = () => {
    sent++;
    return { success: true, data: { path: "attachments/x" } };
  };
  const spoofed = new File(["x"], "spoofed.bin");
  Object.defineProperty(spoofed, "arrayBuffer", {
    value: async () => new ArrayBuffer(MAX + 1),
  });

  await assert.rejects(() => upload("b1", spoofed), /at most 25 MiB/);
  assert.equal(sent, 0);
});

test("upload rejects when a non-final chunk reply is missing or empty upload id instead of restarting", async () => {
  let calls = 0;
  onSend = (msg) => {
    calls++;
    assert.equal(msg.type, "attach");
    assert.equal(msg.last, false);
    return { success: true, data: {} };
  };
  const multiChunk = new File([new Uint8Array(PART + 10)], "big.bin");
  await assert.rejects(() => upload("b1", multiChunk), /missing upload id/);
  assert.equal(calls, 1);

  calls = 0;
  onSend = () => {
    calls++;
    return { success: true, data: { upload: "" } };
  };
  await assert.rejects(() => upload("b1", multiChunk), /missing upload id/);
  assert.equal(calls, 1);
});

test("upload rejects when the final chunk reply is missing or empty path", async () => {
  onSend = () => ({ success: true, data: {} });
  await assert.rejects(() => upload("b1", new File(["hello"], "note.txt")), /missing path/);

  onSend = () => ({ success: true, data: { path: "" } });
  await assert.rejects(() => upload("b1", new File(["hello"], "note.txt")), /missing path/);
});

test("upload sends multi-chunk files with name first, then upload id, and returns the final path", async () => {
  const seen: Array<Record<string, unknown>> = [];
  onSend = (msg) => {
    seen.push(msg);
    if (msg.last) return { success: true, data: { path: "attachments/doc.bin" } };
    return { success: true, data: { upload: "up-42" } };
  };
  const file = new File([new Uint8Array(PART + 3)], "doc.bin");
  const path = await upload("b1", file);
  assert.equal(path, "attachments/doc.bin");
  assert.equal(seen.length, 2);
  assert.equal(seen[0].name, "doc.bin");
  assert.equal(seen[0].upload, undefined);
  assert.equal(seen[0].last, false);
  assert.equal(seen[1].name, undefined);
  assert.equal(seen[1].upload, "up-42");
  assert.equal(seen[1].last, true);
});
