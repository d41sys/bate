# WP13: A routine shows its cost and has its own limit

**Result:** After one press on Run now, you see what the run used and about how much that makes in a month. Each routine has a limit. At the limit it stops and tells you, and your other routines and your own chat go on.

**Depends on:** #746 merged (real prices, limit for unattended work only)
**Crates:** `proto`, `appd`, `native`
**Independent review required:** No
**Needs:** user need 5

## Problem Statement

Background work that uses up a plan or a bill is one of the main complaints about bots of this kind. Bate limits a bot per day and per month. That is one limit for all its routines: one routine that goes wrong uses up the day, and the morning brief does not run.

The person also cannot see it coming. A routine's row shows the tokens of its last run. The list of past runs keeps the number for each run but does not show it. Testing a routine checks its conditions only and calls no model, so it says nothing about cost.

Checked on `6f422b12` by reading the code.

## Solution

Every run shows what it used. A run started with Run now ends with an estimate for a month. Testing stays free. Every routine gets a daily limit, with a default that a normal routine never reaches.

## User Stories

1. As a person, I want to see what a first run used, so that I can decide whether to leave the routine on.
2. As a person, I want an estimate for a month at this schedule, so that small numbers do not fool me.
3. As a person, I want a limit per routine, so that one that goes wrong does not stop the others.
4. As a person, I want a routine at its limit to say so once, on my phone too, so that I am not surprised.
5. As a person, I want what each past run used, so that I see when it grew.
6. As a person, I want to know when a price is not known, so that I do not read "$0.00" as free.
7. As a person with a subscription, I want tokens and not a made-up price, so that the number means something.
8. As a person, I want to raise the limit from the message that tells me, so that I need not search.
9. As a person, I want my own chat with the bot to go on, so that a routine cannot lock me out.

## Implementation Decisions

- **The limit is in tokens per day**, because tokens are always known and prices are not. The money value is shown next to it when the price is known.
- **Default:** ten times the average of the routine's last 10 finished runs in a day, times the runs per day, and at least 200,000 tokens. Until 3 runs are finished, the bot's own limit alone counts. The person can set a number or "none".
- **Checked** where the bot's limits are checked, before each model call. A run that crosses it ends with the outcome `limit`, as today. Later runs that day are skipped with that reason.
- **What counts:** every model call of the run, also of bots it asked for help.
- **Told once a day**, by the way failed routines are told.
- **The bot's limits stay** and still apply to all routines together.
- **Estimate:** the average tokens of the finished runs (at least one, at most the last 10) times the runs in 30 days, rounded to two digits, with "about". No finished run means no estimate. A routine that starts on an event shows the cost per run only.
- **Words** follow the glossary: "token limit" and the words #746 brings.
- **A device on the network** may read these numbers. It may lower a limit, but not raise or remove it.

## Testing Decisions

- A replaying model that reports known token numbers, and a clock the test sets.
- Two routines on one bot, one at its limit: the other runs, and a message from the person is answered.
- The limit is reached in the middle of a run, by a bot asked for help, and again after midnight, when the routine runs.
- The person is told once, not for each skipped run.
- A price that is not known shows tokens only.
- A routine that was only tested shows no estimate, and testing still calls no model.
- Pictures of the estimate, the past runs and the limit field, light and dark.

## Tickets

1. What each past run used, in the list; the estimate after a finished run.
2. The limit per routine, checked and skipped.
3. Told once, with a way to change it; the default.

## Out of Scope

- A limit on messages per recipient. Mail and messages through the Mac's apps ask every time today.
- Choosing a cheaper model by itself.
- Reading the bill of a provider.
