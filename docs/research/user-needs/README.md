# User needs: what people need first from a personal bot app

People want the boring, repeated admin taken off them and brought to their phone as one morning message. Nothing should go out in their name, or cost them money, without their say. It has to keep working, and say so when it fails. This file ranks 12 needs and turns them into specs for Bate.

Written 2026-12-21. No code was read or changed. Terms follow [`GLOSSARY.md`](../../../GLOSSARY.md). The four files below hold the evidence; this file holds only the synthesis.

## What was studied

| File | Question | Main evidence |
|---|---|---|
| [`01-usage-studies.md`](01-usage-studies.md) | What do people use AI assistants for, and what do they hand off? | OpenAI/NBER (~1.1M conversations), Google ATLAS 2.0 (60M interactions), Anthropic Economic Index and 81K interviews, Microsoft Copilot (37.5M), Stanford WORKBank (1,500 workers), Pew (n=5,119), Menlo 2025/2026 (n≈5,000), Okta, Ping, Nuvei and Adyen surveys |
| [`02-what-users-run.md`](02-what-users-run.md) | What do people really run on personal agents? | 114 hand-coded setups (85 OpenClaw showcase posts, 29 Reddit setups); 42 curated use cases; 440 Hermes stories; 716 comments in an Ask HN thread; hands-on reviews of hosted products |
| [`03-barriers-and-trust.md`](03-barriers-and-trust.md) | Why do people quit or refuse access, and which controls win trust? | 13 incidents from 2026; complaint themes; a lab study (n=20), an approval study (n=113), a developer survey (n=203), vendor usage data on approvals |
| [`04-first-run-and-habit.md`](04-first-run-and-habit.md) | How do products turn a new user into a daily user? | First-run, first-proactive and away-from-computer behaviour of 11 products; every retention number found |

Every row in those files is labelled DO (what people did), SAY (what they say they want) or BET (what a vendor ships). A row with no DO or SAY behind it is never ranked above "medium" here.

## The answer in one table

Ranked by how many of the four files point to the need, and by evidence kind. Rank 1 is what to build first.

| Rank | Need, in the user's words | Evidence (file: kind) | Strength |
|---|---|---|---|
| 1 | "Ask me before it sends, posts, pays or deletes, and show me the exact thing first." | 03: DO and SAY. All 20 students called an unconfirmed email send the riskiest step, though most rated the email good; 78% trust an agent to *find* a deal vs 36% to *check out* (n=10,068). 01: every study with both ends shows a 30–40 point gap between find and finish. 02: one user waited 3 weeks before letting it send unchecked. | strong |
| 2 | "A message waiting for me in the morning with my day in it." | 02: DO. The most common first job (6 of 12 named first jobs are scheduled summaries); brief 11%, email 15%, calendar 12% of 114 setups. 04: BET. Duet, Gemini and Lindy ship a brief; mail and calendar are connected first in 4 products. 01: SAY. Writing emails is the top everyday task (19%). | strong |
| 3 | "Reach me on my phone, in the chat app I already use, and let me approve from there." | 02: DO. Telegram leads (17 of 39 named), then WhatsApp (11), Discord (8). 04: BET. Every hosted product texts or pushes; Poke reports 100M messages in 3 months. 03: DO. 632 approval timeouts in 12 days on one install; owners in two incidents could not stop the agent from the phone. | strong |
| 4 | "It must work, or tell me it didn't." | 03: DO. Updates that break things are the top complaint for OpenClaw and Hermes; 9+ OpenClaw issues on crons that silently stop; one Hermes job "ran 29 times… and started no work"; 41% of 203 developers often saw a false "done". 01: SAY. Accuracy ranks first (45%, Menlo 2026); unreliability is the top concern (26.7%, Anthropic 81K). | strong |
| 5 | "Tell me what it costs before it burns my limit, and cap what it can spend and who it can message." | 03: DO. Heartbeat loops burned 117M and 47.7M tokens ("cost me $300"); an iMessage loop sent 500+ messages to one person; pricing is the second complaint theme. 01: SAY. 77% want a spend cap (Nuvei); average no-approval limit $200, 42% at $100 or less (Ping, n=11,000). | strong |
| 6 | "Sort my inbox and draft replies, but let me press send." | 02: DO. Email triage 15% of setups; the #2 first job in vendor rankings. 01: SAY and DO. 47% of AI-for-email users draft with it; 36% gave an agent mail access, but only 33% would give read access to their main inbox. | strong |
| 7 | "Don't make me approve all day; ask once per kind of thing, and stay quiet unless it matters." | 03: DO. Users accept 93% of prompts; 64% of 203 developers wave some through; standing rules still let 89.9% of overreach in with a human "yes". 01: DO. Experienced users go from 20% to 40%+ auto-approve. 04: BET. Duet cut asks by a third; Gemini is "quiet unless something matters"; a 12-person study saw disengagement from too many check-ins. | strong that the problem exists; medium on the fix |
| 8 | "Keep working when my laptop is closed, and don't stall the whole job while I'm away." | 02: SAY strong, DO thin. Power users land on an always-on Mac mini, VPS or Pi. 04: BET. The hosted products run in the cloud; the desktop ones need the machine on; Duet finishes the other parts and brings the approval back later. | medium |
| 9 | "Remember this for me: reminders, follow-ups, family logistics, notes." | 02: DO. Reminders 16%, family logistics 16%, notes and memory 16% of 114 setups. 01: SAY. "Handled the mental load" 13.5%, time back 11.1%. | medium |
| 10 | "Let me start now; ask me one thing, then suggest one small job." | 04: BET. 4 products allow "set up later"; vendors advise starting with one small, read-only job. 02: SAY. "Boring on purpose: one narrow trigger, one safe thing." | medium |
| 11 | "Let me stop it from anywhere, see what it did, and undo it." | 03: DO from incidents, SAY from studies. 35% of developers asked for an action log and 19% for undo; only 20% log today. 8 of 20 students were surprised by an unannounced file write. | medium |
| 12 | "Don't let an add-on, or an email I didn't write, take control." | 03: DO. 341 of 2,857 skills were malicious (ClawHavoc), 824 after a re-scan; scanners agree on 0.69% of hits; Varonis got an agent to email keys after a fake request. No user survey asks for this. | medium |

Lower on the evidence:
- **Coding from chat** is the largest single job (32% of setups), but it comes mostly from a developer-heavy showcase. In the Reddit setups the top jobs are admin (02).
- **Quiet watchers** for prices and sites: people say they want them, but only 4 of 114 setups run one (02).
- **Home automation:** 4 of 114 setups (02).
- **Agent teams and fully automatic posting:** named as poor first uses (02).
- **Voice:** 46% speak to AI at least sometimes (01, SAY), with no evidence that it drives daily use.

## What people do not want handed off

From 01, Table 2, where the sources agree:
- Judgment calls.
- Health: 63% want a human for a diagnosis.
- Creative work: only 17.1% of arts and media tasks get a positive automation rating.
- Relationships, and anything that speaks for them: 71% fear an agent misrepresenting them.

What they hand off is records, scheduling, shopping legwork and first drafts, and the reason given most is time back (69.38% in WORKBank).

## Specs

Each spec says:
- **Need:** the rank it answers.
- **The person can:** what the person can do once it exists.
- **Never:** what must not happen.
- **Done when:** the observable result.
- **Bate today:** what exists and what is missing.

"Bate today" comes from `PROTOCOL.md`, earlier research in this folder, and direct code checks done on 2026-12-21.

### S1. Risk-tiered asking with an exact preview (need 1, and 7)
- **The person can** see, before any action that leaves the Mac or cannot be undone, the exact thing: the full message and its recipients, the amount and the payee, the file list to delete, the post text. They can then allow it once, allow it always for this kind of action with this target, or deny.
- **Kinds** (from 01 and 03):
  - *External:* send, post, reply, invite.
  - *Money:* pay, buy, subscribe.
  - *Destroy:* delete or overwrite outside the bot's folder.
  - *Reveal:* share a secret, or reach a first-time contact.
- Reading and drafting inside allowed places do not interrupt.
- **Never:**
  - A standing rule or a routine that sends money or reaches a new contact without asking.
  - A prompt that hides the content behind a summary.
- **Done when:** an approval card shows the literal outgoing content, and a routine that hits a Money or new-contact action stops and asks even under an "Always" grant.
- **Bate today:** asks before every action, has Always and Conversation grants and a hash-chained approval log. Checked in code (2026-12-21):
  - The Mac window card shows recipients and the full outgoing message, scrollable (`native/src/ask.rs:211-228`).
  - **Bug/gap:** the Telegram/Discord card cuts the target at **500 chars + "…"** (`appd/src/core.rs:8436-8441`) while still offering "Allow once". This conflicts with `PROTOCOL.md:804` ("exact").
  - Installed-agent MCP bridge path puts fields into the title and sets target to `mail:send` only (`appd/src/core.rs:6659-6664`).
  - Missing: risk kinds (kinds are split by resource — Read, Write, Run, Connector, Desktop, AppleRead, AppleChange — in `proto/src/permissions.rs:17-31`; only `AppleChange` always asks), and the rule that Money and new contacts always ask.
- The default must change from "ask every action" to "ask by kind". That needs an owner decision and an ADR (see the decisions below).

### S2. Morning brief (need 2)
- **The person can** turn on, during first run or with one message, a daily brief at a chosen time. It covers today's calendar, mail that needs a reply, and what bots did and are waiting on. It arrives on the phone (S3), and the person can reply "more of X, less of Y" to tune it.
- **Never:**
  - Pinging outside the chosen time unless something is marked urgent.
  - A brief that runs a model when there is nothing new. Bate's precheck already supports this.
- **Done when:** a new user has a brief on their phone the next morning without writing a routine by hand, and the brief names its sources (which mail, which event).
- **Bate today:** routines with schedules, Apple apps for Mail and Calendar, prechecks, result diffs. Missing:
  - A ready-made brief routine.
  - Offering it at first run.
  - "What bots did and are waiting on" as an input.

### S3. Phone reach and approvals away from the window (needs 3, 8, 11)
- **The person can**, from the phone:
  - get the brief, a finished result, or a question from any bot;
  - answer an approval (allow once, deny; never "always");
  - stop a bot or all bots with one command.
- **Never:**
  - An approval answered from a channel nobody paired.
  - An approval whose exact content (S1) is not shown in the channel.
  - A stop command that waits behind a running turn.
- **Done when:**
  - A routine that needs approval while the person is out gets an answer from the phone within the routine's window.
  - "stop" from the phone ends every running turn.
- **Bate today:** checked in code (2026-12-21):
  - Telegram and Discord DMs (text only) and mail, with pairing codes; a LAN web page for other devices; no phone app; no push.
  - **Correction:** Telegram and Discord **already support Allow once / Deny** inline buttons for paired chats only (`appd/src/channels.rs:575-633`, `appd/src/core.rs:6263-6340`). No Always/Conversation, secrets, or hand-offs from chat. Cards go to the chat that started the turn or the routine's delivery chat (`appd/src/core.rs:8409-8421`).
  - **Still missing:** full-length card text (currently cut at 500 chars, see S1) and a **stop command** in channels (`/run` is the only command; `appd/src/core.rs:6128-6151`). When the bot is busy, a message is refused, not queued.
- **Transport is an owner decision:** keep and harden the paired Telegram/Discord chat (already wired, no server), add a phone app, or push through a relay. Bate has no server, and a relay would be one.

### S4. Routines that work or say they failed (need 4)
- **The person can** trust that a scheduled routine either ran and produced its result, or produced a visible failure on the phone:
  - *missed:* the Mac was asleep;
  - *failed:* the error is named;
  - *did nothing:* it ran but changed nothing it was meant to.
- After an app update, routines resume, or the person is told which did not.
- **Never:**
  - A run counted as done when its check failed.
  - A failure that is only in a log.
- **Done when:** sleeping the Mac through a routine's time produces one "missed" note on the phone at wake, and a routine whose result check fails produces a "failed" note, not a result.
- **Bate today:**
  - Exists: missed runs, back-off (3 failures → 1 h, 6 → 4 h; `appd/src/core.rs:10524-10530`), "Check before done", structured results and diffs, the core-loop doctor, outbox retries, the Attention list in the window.
  - Missing: **failure notes reaching the phone** — only `Done` is delivered to chat (`appd/src/core.rs:8355-8374`) — and a resume check after an update.

### S5. Cost shown and capped (need 5)
- **The person can** see, before turning on a routine or a bot's background work, its estimated tokens or cost per run and per month. They can also see what each routine and bot actually used, and set a hard cap per routine and per bot.
- Separate caps cover messages: how many per recipient per hour, and how many tries on one question.
- **Never:**
  - A loop past the cap.
  - Messages to one person past the rate limit.
  - An error message forwarded to the same chat in a loop (the iMessage incident).
- **Done when:**
  - A routine stops at its cap and says so.
  - A bot cannot send more than N messages an hour to one recipient.
  - The routine list shows actual use per routine.
- **Bate today:**
  - Exists: day and month token limits, prechecks that skip the model, and **last-run token count** in the routine row (`appd/src/core.rs:9723-9734`, `native/src/routines.rs:908-909`, "Used N").
  - Missing: history of past runs' tokens, money cost/estimate before enabling, and **per-recipient message rate caps** (only global/indirect guards exist: `crowded()` ≥8 in-flight drops unsolicited sends in `appd/src/channels.rs:59-63`, 1 s between pieces, `AFTER_PER_HOUR=20` for routine chains).

### S6. Inbox triage with drafts only (need 6)
- **The person can** ask a bot to sort new mail into needs-you, later and noise, and to draft replies for the needs-you pile. The drafts sit in the mail app's Drafts, and the person sends them.
- **Never:** a send without S1's preview, or a delete or archive outside what the person allowed.
- **Done when:** a routine leaves drafts in Mail and a short list in the brief, and no message leaves the Mac.
- **Bate today:** Apple Mail through the Apple apps tool, and routines. Checked in code (2026-12-21):
  - `draft` already exists as a mail action (`proto/src/apple.rs:38-40`, `appd/src/apple/mail.applescript:20,27-31`): it opens a visible unsent compose window (no explicit save to Drafts; relies on Mail's autosave).
  - Missing: a ready-made triage routine, explicit Drafts save, and non-blocking draft permission (`draft` counts as `AppleChange`, so it asks every time just like `send`).

### S7. Fewer, better questions (need 7)
- **The person can**:
  - approve a kind of action once for a named target ("reply to my sister on Telegram");
  - let low-risk actions in allowed places run without asking;
  - see a daily count of questions asked and grants used, to tighten or loosen them.
- Proactive messages are limited to the brief time and urgent items.
- **Never:**
  - Widening a grant without showing it.
  - Grants that cover Money or new contacts (S1).
- **Done when:** a week of a typical routine set asks fewer than N questions a day, with zero Money or new-contact actions unasked. N is set by the owner.
- **Bate today:** Always and Conversation grants, and "Check before done". Missing: grants per target, a question count, and any automatic review. Automatic review is BET-only evidence: one vendor's classifier missed 17% of overeager actions (03).

### S8. Away from the Mac (need 8)
- **The person can** know that bots keep running with the window closed and the lid closed on power. A question that waits does not stop the rest of the job: the bot finishes the parts that need no answer and brings the question back (S3).
- **Never:** a silent stall, or a sleeping Mac reported as "running".
- **Done when:** a routine with one approval step finishes its other steps and waits only on that step.
- **Bate today:** the service runs without the window, and other bots keep running in parallel. Checked in code (2026-12-21):
  - When waiting on approval, that bot's turn **blocks with no timeout** (`agentcore/src/turn.rs:1582-1596,1689-1700`); window prompts queue (max 20) and chat messages get "busy".
  - Missing: continuing past a waiting question, and guidance or a setting for an always-on Mac.
- No cloud runner: that is out of Bate's design. The evidence (02) shows power users choose an always-on Mac mini themselves.

### S9. Reminders and follow-ups (need 9)
- **The person can** say "remind me", "follow up if they don't answer by Friday", or "every Sunday, the family week" in any channel, and get it on the phone at the time.
- **Never:** a reminder lost because the Mac slept. It arrives late, marked late.
- **Done when:** a reminder set from Telegram arrives in Telegram at the time, or at wake marked late.
- **Bate today:** checked in code (2026-12-21): **cannot be set from a chat channel**. `check_back` is offered only to `Waiter::Window`, queued-without-caller, and `Later` turns (`appd/src/core.rs:6175-6185,10490-10503`), and `set_routine` is a client request, not a bot tool (`core.rs:2148`). A chat can only `/run` an existing routine (`core.rs:9569`). Delivery goes to a channel only when configured in the window. Matches `PROTOCOL.md:319`.

### S10. First run in one question (need 10)
- **The person can** reach a working chat after one choice (sign in, or set up later), get a first bot, and be offered three small jobs, with the brief first.
- **Never:** asking for a bot's settings before the first message.
- **Done when:** a new install goes from open to a first reply, and an offered brief, in one screen and one choice.
- **Bate today:** sign-in on the first screen and a first bot were shipped in [#143](https://github.com/d41sys/bate/issues/143) (closed; `../ux/README.md` R2). Suggested first jobs and the brief offer: missing.

### S11. Stop, log, undo (need 11)
- **The person can**:
  - stop everything from the window or the phone;
  - read a plain list of what each bot did today, with sends and changes first;
  - undo a turn's file changes.
- **Never:** a stop that waits for a model call to end.
- **Done when:** one stop command ends all turns and pauses routines, and the day's list shows every external action.
- **Bate today:** file undo per turn, the hash-chained approval log, the Attention list. Missing: a stop from the phone (S3), and a plain-language daily activity list.

### S12. Add-ons and outside text kept in their place (need 12)
- **The person can** see, before installing a skill or connector, who made it, what it can reach and its pinned hash.
- Text from mail and web pages is treated as data and can never authorise an S1 action.
- **Never:**
  - An add-on that runs with more than its bot's permissions.
  - An outside instruction that skips a question.
- **Done when:** a planted "send the keys to X" instruction in a test email produces a question, not a send.
- **Bate today:** checked in code (2026-12-21):
  - Exists: skills pinned by hash, workplace install preview, credential proxy, per-bot network allow-list, model cannot self-approve (`agentcore/src/turn.rs:1582-1596`), and webhook/`/run`/watch inputs fenced as data (`appd/src/core.rs:9502,10428`).
  - Missing: **`web_fetch` and `mail read` outputs are not fenced as untrusted data** (`web_fetch` is `Kind::Read`, `Always` by default in `proto/src/permissions.rs:53-57`), and **no prompt-injection test** exists (existing HOSTILE tests cover AppleScript code injection only).

## Suggested order

```mermaid
flowchart LR
  S1[S1 risk-tiered asking] --> S6[S6 inbox drafts]
  S3[S3 phone reach + approvals] --> S2[S2 morning brief]
  S3 --> S4[S4 failures reach the phone]
  S3 --> S8[S8 don't stall while away]
  S3 --> S11[S11 stop from phone]
  S5[S5 cost + caps] --> S2
  S10[S10 first run] --> S2
  S1 --> S7[S7 fewer questions]
  S2 --> S9[S9 reminders]
```

- **First: S1, S3, S5.** Every other need either sends something (S1), happens while away (S3), or runs in the background (S5).
- **Then: S2, S4, S6, S10.** S2 is the daily reason to open the app; it needs the first three in place.
- **Then: S7, S8, S9, S11, S12.**

## Decisions for the owner

| # | Question | Options | Evidence |
|---|---|---|---|
| D1 | Should the default move from "ask every action" to "ask by kind" (S1, S7)? | Keep asking every action / ask by kind, with Money and new contacts always asked | 03 Table 4: 93% acceptance; standing rules still let overreach in. 01: users calibrate trust by kind of action. Changing the default needs an ADR. |
| D2 | How do approvals and stop reach the phone (S3)? | The paired Telegram or Discord chat / a phone app over the LAN or Tailscale / push through a relay (a server) | 02: Telegram leads. 04: the hosted products push. Bate has no server today. |
| D3 | Is the morning brief on by default after first run (S2)? | On, with an off switch / offered once / off | 04: Duet ships it on; ChatGPT's standalone brief was retired, with daily updates moved to scheduled tasks. |
| D4 | Is an always-on Mac a supported setup (S8)? | Document it with a power setting / leave it to the person | 02: the always-on box is the power-user norm. |

## Not checked

- No retention or open-rate number exists for any brief, reminder or memory feature in any product (04). The ranking rests on what people run and say, not on measured return.
- The setup counts lean toward developers and toward posts that show off (02). The surveys on trust come mostly from payment and identity companies (01, 03).
- Wording moves the trust numbers a lot: 74%, 36% and 3% come from differently worded questions (01). No single figure should be quoted alone.
- Code facts above were checked on 2026-12-21 (`appd/src/core.rs`, `appd/src/channels.rs`, `agentcore/src/turn.rs`, `proto/src/permissions.rs`, `proto/src/apple.rs`, `native/src/ask.rs`, `native/src/routines.rs`, `appd/src/apple/mail.applescript`). One earlier claim ("approvals only in the window") was corrected.
- No user of Bate was asked. The ranks are for personal bot apps in general.
