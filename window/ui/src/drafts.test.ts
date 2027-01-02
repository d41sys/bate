import assert from "node:assert/strict";
import { test } from "node:test";
import { createDrafts, isUncertain, MAX_DRAFT_BYTES, messageOf, taken } from "./drafts.ts";

const here = { bot: "b1", conversation: "c1" };
const there = { bot: "b1", conversation: "c2" };
const settled = () => new Promise<void>((done) => setImmediate(done));

/** A store whose pauses in typing end when the test says so, and the drafts it saved. */
function boxes() {
  const saves: [conversation: string, text: string][] = [];
  const waits = new Set<() => void>();
  const service = { down: false };
  const drafts = createDrafts(
    async (place, text) => {
      if (service.down) throw new Error("the service restarted");
      saves.push([place.conversation, text]);
    },
    (run) => {
      waits.add(run);
      return () => waits.delete(run);
    },
  );
  const pause = async () => {
    for (const run of [...waits]) (waits.delete(run), run());
    await settled();
  };
  return { drafts, saves, service, pause };
}

test("typed words stay when the screen goes away, and are saved as the draft of their conversation", async () => {
  const { drafts, saves, pause } = boxes();
  drafts.came(here, "", []);
  drafts.type(here, "a long");
  drafts.type(here, "a long message");
  await pause();
  assert.deepEqual(saves, [["c1", "a long message"]]);
  drafts.type(here, "a long message, more");
  drafts.leave(here);
  await settled();
  assert.deepEqual(saves.at(-1), ["c1", "a long message, more"]);
  assert.equal(drafts.get(here).text, "a long message, more");
  assert.equal(drafts.get(there).text, "");
});

test("a draft written on another device is in the box, and newer typed words are not replaced", async () => {
  const { drafts, saves, pause } = boxes();
  drafts.came(here, "from the phone", []);
  assert.equal(drafts.get(here).text, "from the phone");
  drafts.came(here, "from the phone, later", []);
  assert.equal(drafts.get(here).text, "from the phone, later");
  drafts.type(here, "typed here");
  drafts.came(here, "an older one", []);
  assert.equal(drafts.get(here).text, "typed here");
  await pause();
  assert.deepEqual(saves, [["c1", "typed here"]]);
});

test("nothing is saved over a draft that was not read yet: words typed before it came stand after it", async () => {
  const { drafts, saves, pause } = boxes();
  drafts.type(here, "typed at once");
  await pause();
  assert.deepEqual(saves, []);
  drafts.came(here, "written before", []);
  assert.equal(drafts.get(here).text, "written before\n\ntyped at once");
});

test("a save that failed is made again on the next connection", async () => {
  const { drafts, saves, service, pause } = boxes();
  drafts.came(here, "", []);
  service.down = true;
  drafts.type(here, "on the train");
  await pause();
  service.down = false;
  drafts.saveAll();
  await settled();
  assert.deepEqual(saves, [["c1", "on the train"]]);
});

test("a draft longer than the service keeps stays in the box and is not sent", async () => {
  const { drafts, saves, pause } = boxes();
  drafts.came(here, "", []);
  drafts.type(here, "é".repeat(MAX_DRAFT_BYTES / 2 + 1));
  await pause();
  assert.deepEqual(saves, []);
  assert.equal(drafts.get(here).text.length, MAX_DRAFT_BYTES / 2 + 1);
});

test("a taken message leaves the box, and no draft of it is saved after it", async () => {
  const { drafts, saves, pause } = boxes();
  drafts.came(here, "", []);
  drafts.type(here, "hello");
  const sent = drafts.begin(here, "hello");
  await pause();
  drafts.accepted(here, sent, true);
  await pause();
  assert.equal(drafts.get(here).text, "");
  assert.deepEqual(saves, []);
});

test("words typed and files added while a message goes out stay", async () => {
  const { drafts, saves } = boxes();
  drafts.came(here, "", []);
  drafts.type(here, "first");
  drafts.attached(here, drafts.attach(here, "a.txt"), "/a.txt");
  const sent = drafts.begin(here, messageOf(drafts.get(here)));
  drafts.type(here, "second");
  drafts.attach(here, "b.txt");
  drafts.accepted(here, sent, true);
  await settled();
  assert.equal(drafts.get(here).text, "second");
  assert.deepEqual(drafts.get(here).files.map((f) => f.name), ["b.txt"]);
  assert.deepEqual(saves, [["c1", "second"]]);
});

test("a steer leaves the draft at the service, so it is cleared there", async () => {
  const { drafts, saves } = boxes();
  drafts.came(here, "turn left", []);
  drafts.accepted(here, drafts.begin(here, "turn left"), false);
  await settled();
  assert.deepEqual(saves, [["c1", ""]]);
});

test("a message keeps its nonce until it is taken or edited", () => {
  const { drafts } = boxes();
  drafts.type(here, "pay the bill");
  const first = drafts.begin(here, "pay the bill");
  drafts.refused(here);
  const second = drafts.begin(here, "pay the bill");
  assert.equal(second.nonce, first.nonce);
  drafts.refused(here);
  assert.notEqual(drafts.begin(here, "pay the other bill").nonce, first.nonce);
  const third = drafts.begin(here, "pay the bill");
  drafts.accepted(here, third, true);
  assert.notEqual(drafts.begin(here, "pay the bill").nonce, third.nonce);
});

test("a repeat the service has already is taken; one it is not sure of stays, as a new message", () => {
  assert.equal(taken({}), true);
  assert.equal(taken(null), true);
  assert.equal(taken({ duplicate: true }), false);
  let unsure: unknown;
  try {
    taken({ duplicate: true, uncertain: true });
  } catch (e) {
    unsure = e;
  }
  assert.ok(isUncertain(unsure));
  const { drafts } = boxes();
  drafts.type(here, "pay the bill");
  const first = drafts.begin(here, "pay the bill");
  drafts.refused(here, isUncertain(unsure));
  assert.equal(drafts.get(here).text, "pay the bill");
  assert.notEqual(drafts.begin(here, "pay the bill").nonce, first.nonce);
});

test("a message whose answer was lost leaves the box when the chat has it", () => {
  const { drafts } = boxes();
  drafts.came(here, "", []);
  drafts.type(here, "hello");
  const { nonce } = drafts.begin(here, "hello");
  drafts.refused(here);
  drafts.came(here, "", [{ nonce, text: "hello" }]);
  assert.equal(drafts.get(here).text, "");
});

test("a draft sent from another device leaves the box; one that only went away stays", () => {
  const { drafts } = boxes();
  drafts.came(here, "hello", []);
  drafts.came(here, "", []);
  assert.equal(drafts.get(here).text, "hello");
  drafts.said(here, { nonce: "n", text: "something else" });
  assert.equal(drafts.get(here).text, "hello");
  drafts.said(here, { nonce: "m", text: "hello\n\nAttached:\n- /a.txt" });
  assert.equal(drafts.get(here).text, "");
});

test("an edit puts the unsent message aside: Cancel and a sent edit both bring it back", async () => {
  const { drafts, saves, pause } = boxes();
  drafts.came(here, "", []);
  drafts.type(here, "not sent yet");
  drafts.attach(here, "a.txt");
  drafts.edit(here, { nonce: "n1", text: "old message" });
  assert.deepEqual(drafts.get(here).files, []);
  drafts.type(here, "old message, mended");
  await pause();
  // The draft is what waits, not the edit.
  assert.deepEqual(saves, [["c1", "not sent yet"]]);
  drafts.cancelEdit(here);
  assert.equal(drafts.get(here).text, "not sent yet");
  assert.equal(drafts.get(here).files.length, 1);
  assert.equal(drafts.get(here).editing, undefined);

  drafts.edit(here, { nonce: "n1", text: "old message" });
  const sent = drafts.begin(here, "old message");
  drafts.rewound(here);
  drafts.accepted(here, sent, true);
  assert.equal(drafts.get(here).text, "not sent yet");
  assert.equal(drafts.get(here).files.length, 1);
});

test("a retried message that was not taken stands before the unsent one, and keeps its nonce when alone", () => {
  const { drafts } = boxes();
  drafts.type(here, "not sent yet");
  drafts.offer(here, "again", "n1");
  assert.equal(drafts.get(here).text, "again\n\nnot sent yet");
  drafts.offer(there, "again", "n2");
  drafts.offer(there, "again", "n2");
  assert.equal(drafts.get(there).text, "again");
  assert.equal(drafts.begin(there, "again").nonce, "n2");
});

test("a forked message waits in the new conversation's box and is saved there", async () => {
  const { drafts, saves, pause } = boxes();
  drafts.came(here, "", []);
  drafts.offer(there, "the old words");
  drafts.came(there, "", []);
  await pause();
  assert.equal(drafts.get(here).text, "");
  assert.equal(drafts.get(there).text, "the old words");
  assert.deepEqual(saves, [["c2", "the old words"]]);
});

test("a message said before the draft was saved is not taken for the draft", async () => {
  const { drafts, pause } = boxes();
  const before = { nonce: "n1", text: "yes" };
  drafts.came(here, "", [before]);
  drafts.older(here, [{ nonce: "n0", text: "yes" }]);
  drafts.type(here, "yes");
  await pause();
  // Another message of the chat (Continue) made the service drop the draft.
  drafts.came(here, "", [{ nonce: "n0", text: "yes" }, before, { nonce: "n2", text: "Continue." }]);
  assert.equal(drafts.get(here).text, "yes");
  drafts.came(here, "", [before, { nonce: "n3", text: "yes" }]);
  assert.equal(drafts.get(here).text, "");
});

test("a message on its way is said to be, until it is answered, whatever screen asks", () => {
  const { drafts } = boxes();
  let told = 0;
  drafts.watch(() => told++);
  drafts.came(here, "", []);
  drafts.type(here, "turn left");
  const sent = drafts.begin(here, "turn left");
  assert.equal(drafts.sending(here), true);
  drafts.refused(here);
  assert.equal(drafts.sending(here), false);
  drafts.begin(here, "turn left");
  drafts.accepted(here, sent, true);
  assert.equal(drafts.sending(here), false);
  assert.ok(told >= 5);
});
