# WP10: "Remind me" works from the chat

**Result:** You write "remind me at 5 to call the bank" from your phone. The bot confirms the time, and at 5 the reminder arrives in the same chat. If the Mac was asleep, it arrives when the Mac wakes and says that it is late.

**Depends on:** #743 merged
**Crates:** `appd`, `agentcore`
**Independent review required:** Yes (a chat gains the power to start a later turn)
**Needs:** user need 9. Brings "Channel later turn" forward from `v0.2.0` in the roadmap.

## Problem Statement

A bot can set itself a later turn, and it is the natural way to do reminders and follow-ups. The tool is offered only when the person writes in Bate's window. From the phone, where people think of reminders, the bot has no such tool. It can only say so, or promise something it will not do.

Checked on `6f422b12`: a turn from a chat is not one of those that may set a later turn, and `PROTOCOL.md` says the same.

## Solution

A message from the person's own paired chat may set a later turn too. Bate remembers which chat it came from and answers there.

## User Stories

1. As a person, I want to ask for a reminder from my phone, so that I need not go to the Mac.
2. As a person, I want the time repeated in my time zone, so that I catch a mistake.
3. As a person, I want the reminder in the same chat, so that I see it where I asked.
4. As a person, I want a late reminder to say it is late, so that I am not misled.
5. As a person, I want "follow up on Friday if she has not answered" to look at the mail first, so that the reminder is useful.
6. As a person, I want to see and cancel waiting reminders in the window, so that I stay in control.
7. As a person, I want to cancel one from the chat, so that I can change my mind on the go.
8. As a person, I want a reminder never to be lost without a word, so that I can rely on it.
9. As a person in a group chat, I want others not to be able to set reminders on my bot, so that it stays mine.
10. As a person who asks for "every Sunday", I want to be told where to confirm it, so that I know that it is not on yet.

## Implementation Decisions

- **Who may:** the paired owner, writing in a paired chat. Not a webhook, `/run`, a routine, another bot, or text that was forwarded or attached.
- **Same limits as in the window:** 1 minute to 90 days, 10 waiting for a conversation, 50 for a bot, three in a row without the person writing.
- **The chat is kept** with the later turn: kind, chat and thread. The table gains these columns; old rows mean "the window".
- **The answer goes to that chat** through the delivery outbox, so that a lost connection does not lose it.
- **Late** means more than 2 minutes after its time, as for routines. The service adds "Late: this was for 17:00" itself, and does not leave it to the model.
- **The chat is no longer paired** when the time comes: the turn runs, the answer stays in the conversation, and the window tells the person.
- **Quiet hours do not hold back** a reminder. The person chose that time.
- **Permissions do not change.** A later turn that needs a yes asks as any other turn does.
- **Cancel from the chat:** the bot gets a tool that lists and cancels later turns of this conversation, in the turns that may set one.
- **Repeating reminders** go through the proposed routine that exists. In a chat, its answer says "Open Bate to confirm".
- **Installed agents** are not offered it, as today.
- `PROTOCOL.md`, section "Later turns", is changed with the reason why a chat may do this.

## Testing Decisions

- Through the socket with the stand-in chat server and a clock the test sets. No sleeping.
- Set from the chat, run at its time, one message in the same chat and thread.
- Service stopped over the time: one message after the start, marked late, never two.
- Refused for: an unpaired chat, another person in a group, `/run`, a webhook, a routine.
- The chat is unpaired before the time: nothing is sent, and the notice is in the window.
- An old database opens, and its later turns still run in the window.
- Prior art: the tests on `check_back` in `appd/tests/service.rs`.

## Tickets

1. Set from a paired chat, with the chat kept; the answer goes there.
2. Late, restart, and a chat no longer paired.
3. List and cancel from the chat.

## Out of Scope

- Reminders in the system's Reminders app.
- Reminders to other people.
- Making a repeating routine without a press in the window.
