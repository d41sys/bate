import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { channelName, nextTickedAfterFailure, safeHomeUrl } from "./uiHardening.ts";

const readSrc = (name: string) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");

test("safeHomeUrl allows only http and https URLs", () => {
  assert.equal(safeHomeUrl("https://example.com/docs"), "https://example.com/docs");
  assert.equal(safeHomeUrl("http://127.0.0.1:8080/home"), "http://127.0.0.1:8080/home");
  assert.equal(safeHomeUrl("javascript:alert(1)"), undefined);
  assert.equal(safeHomeUrl("JAVASCRIPT:alert(1)"), undefined);
  assert.equal(safeHomeUrl("data:text/html,<script>alert(1)</script>"), undefined);
  assert.equal(safeHomeUrl("file:///etc/passwd"), undefined);
  assert.equal(safeHomeUrl("not a url"), undefined);
  assert.equal(safeHomeUrl(""), undefined);
});

test("nextTickedAfterFailure preserves selection on whole-operation failure and narrows on item failures", () => {
  const current = ["bot-1", "bot-2", "bot-3"];
  assert.deepEqual(nextTickedAfterFailure(current, [{ id: "" }]), current);
  assert.deepEqual(nextTickedAfterFailure(current, []), current);
  assert.deepEqual(nextTickedAfterFailure(current, [{ id: "bot-2" }]), ["bot-2"]);
  assert.deepEqual(nextTickedAfterFailure(current, [{ id: "" }, { id: "bot-1" }, { id: "bot-3" }]), ["bot-1", "bot-3"]);
});

test("channelName resolves known kinds and falls back safely for unknown or prototype keys", () => {
  assert.equal(channelName("telegram"), "Telegram");
  assert.equal(channelName("discord"), "Discord");
  assert.equal(channelName("matrix"), "matrix");
  assert.equal(channelName("toString"), "toString");
  assert.equal(channelName("constructor"), "constructor");
});

test("Chat composer offers quiet Stop plus primary Queue/Send instead while busy with text, and primary Stop alone when empty", () => {
  const chat = readSrc("Chat.tsx");
  const endMatch = chat.match(/<span className="end">([\s\S]*?)<\/span>/);
  assert.ok(endMatch, "composer .end block not found in Chat.tsx");
  const end = endMatch[1];

  assert.match(end, /bot\.busy && message \?/);
  // Busy + message: Stop is secondary (no `primary` class), submit button is the sole primary action.
  assert.match(end, /<button type="button" className="round" aria-label="Stop the bot"[^>]*onClick=\{stop\}>/);
  assert.match(
    end,
    /<button type="submit" className="round" aria-label=\{asked \? "Send instead" : "Queue message"\} data-tip=\{asked \? "Send instead \(Enter\)" : "Queue message \(Enter\)"\} disabled=\{uploading \|\| sending \|\| !!signIn \|\| bot\.paused \|\| !!editing\}>/,
  );
  // Busy + empty: Stop stays primary alone so the chat-busy screen look and standin selector stay intact.
  assert.match(end, /<button type="button" className="round primary" aria-label="Stop the bot"[^>]*onClick=\{stop\}>/);
  // Idle: single submit Send button.
  assert.match(end, /<button type="submit" className="round" aria-label="Send" data-tip="Send \(Enter\)"/);
});

test("QuestionCard and SecretCard expose pending aria-busy state, explicit button types, and disabled controls", () => {
  const question = readSrc("Question.tsx");
  const buttons = [...question.matchAll(/<button\b[^>]*>/g)].map((m) => m[0]);
  assert.ok(buttons.length >= 3, "expected approval and secret card buttons in Question.tsx");
  for (const tag of buttons) {
    assert.match(tag, /\btype="button"/, `every button in Question.tsx needs type="button": ${tag}`);
    assert.match(tag, /\bdisabled=\{pending\b/, `every button in Question.tsx must disable while pending: ${tag}`);
  }
  assert.equal((question.match(/aria-busy=\{pending \|\| undefined\}/g) ?? []).length, 2, "both QuestionCard and SecretCard must set aria-busy while pending");
  assert.match(question, /<input[\s\S]*?type="password"[\s\S]*?disabled=\{pending\}/, "secret password input must disable while pending");

  const chat = readSrc("Chat.tsx");
  assert.match(chat, /pending=\{pendingQuestions\.has\(q\.question\)\}/);
  assert.match(chat, /mergeOpenQuestions\(/);
  assert.match(chat, /upsertQuestion\(/);
  assert.match(chat, /prunePending\(openQuestions\)/);
  assert.match(chat, /clearPending\(id\)/);
  assert.match(chat, /clearAllPending\(\)/);
});

test("error banners use an explicit keyboard-accessible Dismiss button and reconnect notices expose role=status", () => {
  for (const file of ["main.tsx", "FirstRun.tsx"]) {
    const src = readSrc(file);
    assert.doesNotMatch(src, /<p\b[^>]*banner error[^>]*onClick=/, `${file} must not make <p className="banner error"> clickable directly`);
    assert.match(
      src,
      /<p className="banner error actions" role="alert">[\s\S]*?<button type="button" className="small" onClick=\{\(\) => setError\(""\)\}>Dismiss<\/button>[\s\S]*?<\/p>/,
      `${file} must render a keyboard-accessible Dismiss button inside .banner.error.actions`,
    );
  }
  const main = readSrc("main.tsx");
  assert.match(main, /\{state && <p className="banner" role="status">\{state\}<\/p>\}/);
  assert.match(main, /\{note && <p className="note" role="status">\{note\}<\/p>\}/);

  const css = readSrc("style.css");
  const rule = css.match(/\.banner\.error\s*\{([^}]*)\}/);
  assert.ok(rule, ".banner.error rule not found in style.css");
  assert.doesNotMatch(rule[1], /cursor\s*:\s*pointer/, ".banner.error must not set cursor: pointer");
  assert.match(rule[1], /--fill:\s*color-mix\(in oklab,\s*var\(--fg\) 8%,\s*transparent\)/);
  assert.match(rule[1], /--fill-hover:\s*color-mix\(in oklab,\s*var\(--fg\) 14%,\s*transparent\)/);
});

test("Find bar handles Escape on its search container and restores focus to the composer box", () => {
  const chat = readSrc("Chat.tsx");
  assert.match(chat, /const closeFind = \(\) => \{\s*setFinding\(false\);\s*requestAnimationFrame\(\(\) => box\.current\?\.focus\(\)\);\s*\};/);
  assert.match(
    chat,
    /<div\s+className="find"\s+role="search"\s+onKeyDown=\{\(e\) => \{\s*if \(e\.key === "Escape"[\s\S]*?\) \{\s*e\.preventDefault\(\);\s*e\.stopPropagation\(\);\s*closeFind\(\);\s*\}\s*\}\}/,
  );
  assert.match(chat, /<button type="button" onClick=\{closeFind\}>Done<\/button>/);
});
