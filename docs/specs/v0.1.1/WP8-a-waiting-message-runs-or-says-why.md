# WP8: A waiting message runs, or says why not

**Result:** A message that waits for a bot never just sits there. It runs, or the conversation and the chat it came from say why it did not and what to press.

**Depends on:** #743 and `feat/no-silent-stops` merged
**Crates:** `appd`, `native`
**Independent review required:** No

## Problem Statement

A person writes to a busy bot, and the message waits. Two cases still end in silence:

- The bot's engine cannot start at all. The message stays in the queue and the only trace is a line in the log.
- The bot's queue is held after a refused message. The person writes in the project's room. The new message joins the queue, the room shows it as sent, and nothing runs, because writing in a room does not lift the hold. Writing in the bot's own conversation does.

Both were found in review and read again on `6f422b12`. The first ticket reproduces them.

## Solution

Every way a waiting message can fail ends the same way: a notice in the conversation with the reason, the hold on the queue shown, and an answer in the chat if the message came from there. A new message from the person lifts the hold wherever it was written.

## User Stories

1. As a person, I want to be told that a bot's engine could not start, so that I can sign in or repair it.
2. As a person on my phone, I want the same words in the chat, so that I do not wait for an answer that never comes.
3. As a person writing in a room, I want my message to run on a bot that was held, so that rooms work like conversations.
4. As a person, I want my waiting message kept after a failure, so that I need not type it again.
5. As a person, I want it to run once, so that nothing is sent twice.
6. As a person, I want to see in the room that a bot waits and why, so that I know which one to open.
7. As another bot waiting for an answer, I want to be told that the message was refused, so that my turn can end.

## Implementation Decisions

- **One ending.** Every failed send of a queued prompt goes through the helper that already holds a refused prompt. No place only logs.
- **An engine that cannot start** keeps the message and holds the queue. The notice names the cause and says "press Resume queue when this is solved".
- **A room message** from the person lifts the hold of each bot it goes to, as a message in that bot's conversation does. A message from another bot does not.
- **The chat it came from** gets the same text once, scrubbed of secrets.
- **Another bot** that asked gets the reason as its answer, as it does today for a refused message.
- No new command, no new field and no new table.

## Testing Decisions

- Through the socket with a stand-in engine that cannot start, and one that refuses a prompt.
- Assert the notice, the held queue, the message still waiting, and after Resume queue exactly one run.
- A room with one held and one free bot: both run after one room message.
- The same failure from a paired chat: one answer in the chat.
- Wait for stored state, not for a live frame.
- Prior art: the tests in `appd/tests/service.rs` on held queues.

## Tickets

1. An engine that cannot start: a notice, and the bot is put on hold.
2. The answer in the chat that says why.
3. A room message lifts the hold; the room shows a bot that waits.

## Out of Scope

- Trying again by itself when an engine cannot start.
- Changes to how many messages may wait.
