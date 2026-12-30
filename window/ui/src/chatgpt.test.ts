import assert from "node:assert/strict";
import { test } from "node:test";
import { chatgptActions, refusedLine, signInError } from "./chatgpt.ts";

const url = "https://auth.example.net/sign-in";

test("another account is offered only where a registration is saved", () => {
  assert.deepEqual(chatgptActions({ signedIn: false }), { sign: ["signIn"], waiting: [] });
  assert.deepEqual(chatgptActions({ signedIn: false, registered: true, signingIn: null }), { sign: ["signIn", "another"], waiting: [] });
  assert.deepEqual(chatgptActions({ signedIn: true, registered: true }), { sign: ["signOut", "another"], waiting: [] });
});

test("a waiting sign-in can be opened again, replaced or cancelled", () => {
  const waiting = ["reopen", "another", "cancel"];
  assert.deepEqual(chatgptActions({ signedIn: false, signingIn: url }), { sign: [], waiting });
  assert.deepEqual(chatgptActions({ signedIn: true, registered: true, signingIn: url }), { sign: ["signOut"], waiting });
});

test("what to do about a refusing page is said only while the saved registration is waited for", () => {
  assert.equal(refusedLine({ signedIn: false, signingIn: url, reusing: true }), "If the page shows an error, cancel and sign in again.");
  assert.equal(refusedLine({ signedIn: false, signingIn: url, reusing: false }), "");
  assert.equal(refusedLine({ signedIn: false, signingIn: null, reusing: true }), "");
});

test("only a failed sign-in has something to say", () => {
  assert.equal(signInError({ error: "the code was refused" }), "the code was refused");
  assert.equal(signInError({ error: null }), "");
  assert.equal(signInError({}), "");
});
