# Bate

A personal bot app for the Mac: a host where a person and bots work on projects together.

## Language

### People and bots

**Bot**:
A named assistant with its own instructions, memory, permissions and conversations. It is in no project or in one.
_Avoid_: agent, assistant

**Paused**:
A bot the person stopped until they resume it: its turn is stopped, its routines skip, other bots' messages wait, and it takes no prompt from the person.
_Avoid_: disabled, muted, stopped

**Token limit**:
What a bot may use per day and per month, in tokens. It stops unattended work (routines, other bots' messages, channels) or everything. A bot may also have a limit per **Handover**, and a **Routine** one of its own per day, which stops that routine alone.
_Avoid_: budget, quota

**Spend limit**:
What a bot's model requests may cost per day, in US dollars, by the published prices of the models that answer. $2 unless changed. It stops what the **Token limit** stops, and does not count a request whose price is not known.
_Avoid_: spend cap, budget, quota

**Check**:
A second model request, with no tools, that reads a bot's answer to the person before the turn ends and says `OK` or `FIX`. On `FIX` the bot gets the notes and works once more. The person chooses who reads it: the bot's own model, another model, or another bot of its project (its model and instructions only). Off unless chosen.
_Avoid_: review, verify, double-check

**Acceptance command**:
One shell command a bot gives with work it hands to another bot (`message_bot`'s `check`). Bate runs it in the worker's folder when the worker has done; exit 0 is a pass. After a failure the worker gets the output and one more try. Not the **Check** of an answer.
_Avoid_: test, verification

**Conversation**:
One exchange between the person and a bot: the prompts, the replies and what the bot did, in order. A bot has many.
_Avoid_: chat, thread, session

**Engine**:
The program that runs a bot's turns: Bate's own, or an installed agent.
_Avoid_: harness, driver, runtime

**Installed agent**:
Another maker's agent program used as a bot's engine.
_Avoid_: external agent, CLI

**Role**:
A ready-made definition of a bot that a project can add as one of its bots.
_Avoid_: persona, template

### Work

**Project**:
One piece of work: a folder that a person and the project's bots share, with shared instructions and memory. It is not part of a bot; a bot is in at most one project.
_Avoid_: workspace, group, team

**Handover**:
One piece of work a bot gives another bot with `message_bot`: what was asked, how it stands and the answer. The person sees it where it was asked and can cancel it, which also stops all that was handed on from it.
_Avoid_: delegation, subtask, mail

**Helper**:
A short-lived worker a bot starts for one task of its own turn (`agent`, `fan_out`). It is not a bot: it has no name, conversation or permissions of its own.
_Avoid_: subagent, delegate, worker

**Room**:
One conversation with several bots: a project's, or one of 2 to 6 bots the person chose. The person writes to them by `@name` or to the lead, and their replies come back in one timeline.
_Avoid_: channel, chat

**Workplace**:
An installed feature that equips a project for one kind of work, such as coding or reverse engineering.
_Avoid_: plugin, extension, feature, app

**Surface**:
Something in the window that the person and the bots both see and act on: a table, a tree or a code view that a workplace's program fills.
_Avoid_: pane, panel, view, block

**Connector**:
A tool server that a bot can call.
_Avoid_: integration, plugin

**Bundle**:
A tool server installed from one file, with the hosts it may reach. A recipe attaches it to a bot as a connector.
_Avoid_: plugin, extension, package

**Read-only mark**:
What a connector says of a tool of its own that only reads. It is the connector's claim, not checked; at the level "read-only tools without asking" a marked tool runs without a question once the person has confirmed it.
_Avoid_: safe tool, trusted tool

**Version**:
What a file was before a change, kept so it can be put back: the text a bot's `write` or `edit` replaced, or a note before it was replaced or deleted.
_Avoid_: backup, snapshot, revision

**Skill**:
A folder of instructions that a bot reads when a task calls for it.

**Bot file**:
One file that holds a bot's instructions, skills, routines, notes and connectors, to give to someone or to move to another Mac.
_Avoid_: backup, archive, template

**Imported conversation**:
A conversation that came in from the export of another app. It is archived and read, and the bot is given what was said in it when the person writes on.
_Avoid_: history, backup

**Routine**:
A prompt that a bot runs on a schedule or when something triggers it.
_Avoid_: job, automation, cron

**Missed run**:
A time at which a routine was to run, did not and will not by itself: the Mac was asleep, Bate was not running, the bot was busy, paused or at a limit, among others. The person is told once for a routine, until they run it or dismiss it; a routine that runs by minutes or hours is also caught up by its next run.
_Avoid_: skipped job, failed run

**Not delivered**:
A routine's reply, a brief, a later turn's answer or a file that Bate gave up sending to a chat app, after eight tries or at once when no try can help. It stays on Today until a try the person asks for sends it, or they dismiss it.
_Avoid_: dead letter, outbox (in the window)

**Recipe**:
A routine to install: its prompt, what starts it, the bundles it needs and which Apple apps it may read without asking.
_Avoid_: template, workflow

**Later turn**:
A turn a bot sets for itself with `check_back`, in the conversation it is in, to run once at a time it names, from one minute to 90 days away. It starts with the bot's own note, under the bot's usual permissions. One set from a paired chat answers in that chat.
_Avoid_: reminder, timer, scheduled message

**Timed message**:
The person's own message that waits until a time they chose, and then goes into the conversation it was written in. More than 12 hours late, it is not sent until they say so.
_Avoid_: scheduled message, delayed message, later turn (the bot sets that one)

**Continuation**:
A later turn that finishes what the limit of the person's plan stopped, once that limit starts over. Bate sets it when the provider says when that is; otherwise the person picks the time.
_Avoid_: resume, auto-retry

**Interrupted turn**:
A turn that was under way when the service ended. It is closed at the next start; the person decides whether the bot goes on.
_Avoid_: crashed turn, lost turn

**Precheck**:
A command a routine runs before the bot, with no model, under the bot's own limits. If it ends well, the bot runs with its output; if not, the run is skipped. Saving the routine is the person's approval of that exact command.
_Avoid_: hook, guard

**Watch**:
A routine trigger: every few minutes Bate calls one tool of a connector, with no model, and starts the routine when the answer is not the one before. Only a tool the bot may use without asking can be watched.
_Avoid_: poll, monitor

### The app

**Channel**:
A messaging service outside Bate, such as Telegram, Discord or Slack, through which people write to one bot.

**Device**:
Another computer or phone, paired with this Mac, that uses Bate through its page.

**About you**:
The one note a person writes about themselves in Settings, which every bot is told and none can change.
_Avoid_: profile, memory

**Ask aside**:
One question about a conversation, answered by the bot's model from what the conversation holds, with no tools, also while the bot works. The question and the answer are kept nowhere. In a channel it is `/btw`. Not a prompt, and not **Quick Ask**.
_Avoid_: side chat, side question, btw (in the window)

**Quick Ask**:
A small floating window that a global shortcut, or the menu bar item, opens over any app, to ask one bot one question; the answer shows there, can take the place of the text selected in that app, and can go on in the bot's own window.
_Avoid_: popup, launcher

**Dictate into any app**:
Speaking, while a key is held, into the field at the cursor of whichever app is in front; the words are recognized on this Mac and go nowhere else. While Bate is in front it is **Hold to talk**, which writes in the message box. Not a prompt: no bot and no model hears it.
_Avoid_: system dictation, voice typing

**Secret**:
A value, such as a password, that a person types into Bate for one site and a bot's browser may type there for it. The model is never shown it.
_Avoid_: credential, key, token (a token is a channel's or a sign-in's)

**Notes vault**:
The one folder of a person's Markdown notes that they chose. No bot writes it: bots read it and propose changes through Bate, and only Bate writes a note. A bot given the vault reads it and proposes also in its scheduled routines and channel conversations, since a proposal writes nothing, so an answer in a channel can hold text from notes; a run that only reads gets nothing.
_Avoid_: notes folder, workspace

**Note proposal**:
A new text a bot asks to give one note of the notes vault. It is written only after the person has seen the whole difference and approved it; if the note changes first, the proposal is stale and is shown again.
_Avoid_: draft, pending edit

**Study handoff**:
What Bate gives the Study bot when the person presses Start Study on a Brief: which bot and card it was, a topic, what the person adds, and the start of the card's summary only if the person switched it on. Never what the card's actions hold. It starts one conversation, which proposes one new note with Bate's own record of this origin.
_Avoid_: delegation, forwarding
