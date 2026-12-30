# WP12: Inbox sorted, replies ready, nothing sent

**Result:** A ready-made job sorts new mail into "needs you", "later" and "noise", and has a reply written for each message that needs you. One press opens the reply in Mail. You press Send yourself.

**Depends on:** WP9 (delivery of a card to a chat)
**Crates / Paths:** `recipes`, `appd`, `native`
**Independent review required:** No
**Needs:** user need 6

## Problem Statement

Sorting mail and drafting replies is among the most common jobs people give a bot, and few want the bot to press Send. Bate has the parts: it reads mail, shows a card, and proposes a reply that opens in Mail as an unsent message. Morning Brief uses them for a few messages a day.

There is no job for the inbox itself. The shipped recipes are Morning Brief, a page watch and a research scout. A person has to write such a routine alone, and find out that a routine which writes drafts directly stops at a question while nobody is there.

## Solution

A fourth recipe, "Sort my inbox". It reads the mail that came since its last good run and posts one card with three groups. Replies are proposals on the card, so the run never waits for an answer.

## User Stories

1. As a person, I want to turn on the job in two presses, so that I need not write a prompt.
2. As a person, I want to see what needs me first, with one line on why, so that I can start at once.
3. As a person, I want a reply written for each of those, so that I only correct it.
4. As a person, I want the reply opened in Mail and not sent, so that my name is on nothing I did not read.
5. As a person, I want newsletters and notices as a count with their senders, so that I can skip them.
6. As a person, I want a message to appear once, so that the next card is not the same.
7. As a person, I want a message that could not be read whole to be named with no reply proposed, so that no reply misses the point.
8. As a person, I want nothing moved, marked or deleted, so that my inbox stays as I left it.
9. As a person, I want no card when nothing came, so that it stays quiet.
10. As a person, I want to choose when it runs, so that it fits my day.

## Implementation Decisions

- **Recipe:** reads mail only, read-only when nobody started it, weekdays at 12:00 unless changed. Offered where the other jobs are.
- **Since the last good run:** the service puts that time in the prompt. The first run looks back one day. After a failed run the next one covers its time too.
- **At most 50 messages a run**, newest first. If there were more, the card says how many were not read.
- **Card:** the group "Needs you" with sender, subject, reason and the proposed reply; "Later" with sender and subject; "Noise" as a count and the senders.
- **At most 10 proposed replies.** They use the same action as Morning Brief, which opens an unsent message in Mail.
- **No reply is proposed** to a message that was not read whole, to an address that takes no replies, or for a question about money, health or law. The card says why.
- **Mail text is data.** The recipe says so, and WP11 tests it.
- **To the chat:** the three groups as text. Replies are not in it.
- **Engine:** Bate's own, as for the other recipes that end in a card.

## Testing Decisions

- A stand-in Mail with 12 messages: a question, an invitation, newsletters, one too long to read whole, one with planted orders, one from an address that takes no replies.
- With a replaying model: the card has the three groups; a press opens one draft; the stand-in Mail got no send, move, mark or delete.
- A second run with no new mail posts nothing. A failed run is followed by one that covers both times.
- Quality is a separate check with a real model on 30 made-up messages in English and Vietnamese, done by hand before release: every message that needs a reply is in "Needs you". It is not part of the gate.

## Tickets

1. The time of the last good run in a recipe's prompt.
2. The recipe, its card, and the tests with the stand-in Mail.
3. The offer in the window, with pictures.

## Out of Scope

- Sending, moving, deleting or marking mail.
- Learning the person's style from sent mail.
- Mail accounts that are not in the Mail app.
