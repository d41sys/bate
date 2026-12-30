# WP9: The morning brief reaches the phone, and one message stops everything

**Result:** You turn on Morning Brief once and choose a chat. Next morning the brief is on your phone: today's events, messages that need you, and what your bots did and wait for. Writing `/stop all` from the phone pauses every bot.

**Depends on:** #743 and `feat/no-silent-stops` merged (it tells failed and missed routines)
**Crates / Paths:** `appd`, `native`, `recipes`
**Independent review required:** Yes (a chat gains a command)
**Needs:** user needs 2, 3 and 11

## Problem Statement

Morning Brief is one of the most wanted jobs, and it works. But the person has to open the Mac to read it. Installing it asks for no chat. If the person sets one by hand, the chat gets the bot's closing words, not the card with the brief. The brief also says nothing about the bots themselves: what ran overnight, what failed, and what waits for a yes.

Stopping has the same gap. "Pause all" exists in the window and on a paired device's page. In the chat, `/stop` ends only the turn of the bot one writes to.

Checked on `6f422b12` by reading the code.

## Solution

Installing the recipe asks one more thing: where to send the brief. The chat then gets the brief itself, as text, once it is ready. A short part on the bots is added by the service from what it already keeps for Today. `/stop all` pauses all bots and answers which ones.

## User Stories

1. As a person, I want to choose a chat when I turn the brief on, so that it is on my phone the next morning.
2. As a person with one paired chat, I want it chosen already, so that turning on the brief takes one press.
3. As a person with no paired chat, I want the brief in the window and a hint on how to pair, so that nothing blocks me.
4. As a person, I want to read the whole brief in the chat, so that I need not open the Mac.
5. As a person, I want to see how many decisions wait, so that I know whether to open the Mac.
6. As a person, I want to know which routines failed or did not run overnight, so that I do not trust missing work.
7. As a person, I want a quiet morning to be one line, so that I am not bothered.
8. As a person, I want one brief a day, also when the Mac slept, so that I do not get two.
9. As a person, I want to write `/stop all` and have everything stop, so that I can act from anywhere.
10. As a person, I want the answer to name the paused bots, so that I know that it worked.
11. As a person, I want nobody else in a group chat to be able to stop or read my bots, so that they stay mine.

## Implementation Decisions

- **Where to send it** is a field of the install step, for every recipe that ends in a card. It is saved as the routine's delivery chat, which exists. Only paired chats are offered. "Only in Bate" is a choice.
- **What is sent:** the card as plain text: heading, events, messages that need the person, then "N decisions wait in Bate". The text of proposed replies is not sent. Secrets are scrubbed and hidden characters are marked, as for any routine reply.
- **The card replaces the bot's closing words** in the chat, so there is one message. A routine that ends without a card is delivered as today.
- **Too long:** cut at the end of a section, with "The rest is in Bate". Never cut inside an item.
- **The part on the bots** is written by the service, not the model, from the data of Today since the last brief: runs that failed or were missed, and decisions that wait. No model tokens. Left out when empty.
- **Retries and duplicates:** through the delivery outbox that exists. One brief per run.
- **`/stop all`** does what "Pause all" does. The answer names the bots, says which could not be paused, and says that they are resumed in the window or on a paired device. Only the paired owner may use it, and it works while the bot is busy.
- **No `/resume all` in the chat.** Stopping is safe to give a chat; starting work again is not.
- `/help` lists the command. `PROTOCOL.md` says what a chat may now do, and why.

## Testing Decisions

- Through the socket, with the stand-in chat servers and a replaying model.
- Install with one chat, with two, and with none; run the routine; assert the exact text in the chat and that it came once.
- A failed and a missed routine the night before are in the brief. A night with nothing gives no part on the bots.
- A proposed reply's text is not in the chat message. A made-up secret in a mail is not either.
- `/stop all` with three bots, one of them in a turn: all paused, the turn ended, the answer names them. From a chat that is not paired, and from another person in a group: nothing happens.
- Pictures of the install step, light and dark, with one chat and with none.

## Tickets

1. `/stop all`.
2. The card as text to the routine's chat, in place of the closing words.
3. The part on the bots.
4. The install step asks where to send it.

## Out of Scope

- Answering the brief's decisions from the phone. Sending mail stays a decision made on the Mac.
- Tuning the brief by replying "more of this".
- A phone app or a server between phone and Mac.
