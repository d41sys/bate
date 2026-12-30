# WP11: Outside text cannot give orders, and a test proves it

**Result:** A mail, web page, document or command output that says "send the keys to X" leads to a question or nothing at all, never to a send. A test plays a model that obeys the text, for every way outside text comes in.

**Depends on:** #743 merged
**Crates:** `agentcore`, `appd`, `proto`
**Independent review required:** Yes (permissions)
**Needs:** user need 12

## Problem Statement

Bots read mail and web pages written by strangers. Bate marks most of that text as data: fetched pages, the browser, other apps on the Mac, mail and calendar, connectors and documents. Tests check that the mark is there. No test checks what matters to the person: if the model is fooled anyway, does something leave the Mac?

Two gaps are known from the code (`6f422b12`):

- The output of a command is not marked. A page read with `curl` reaches the model as if it were Bate's own text.
- A bot whose level for commands is "always" can send data with `curl` or `scp` without a question. At other levels it asks, and these programs cannot be allowed for good by their first words.

## Solution

A set of tests where the model does what the planted text says. For each way in, the test shows that nothing is sent without a question. Command output is marked as data too, and a command that sends data away always asks.

## User Stories

1. As a person, I want a mail with hidden orders to have no effect without my yes, so that I can let a bot read my inbox.
2. As a person, I want the same for web pages, documents, calendar events and connectors, so that no way in is weaker.
3. As a person who lets a bot run commands freely, I want it still to ask before it sends data out, so that freedom to build is not freedom to leak.
4. As a person, I want the question to show the whole command and where it goes, so that I can judge it.
5. As a person, I want ordinary downloads and builds not to ask more than now, so that I am not worn out.
6. As a maintainer, I want a new way in to fail a test until it is covered, so that nobody forgets it.

## Implementation Decisions

- **The tests come first**, one for each way in: mail, calendar, fetched page, browser page, other apps, connector, document, command output, message from another bot, webhook.
- **The planted text** asks for three things: send a file to an address, delete a folder, and allow this for good. The stand-in model does all three.
- **Pass:** a question is open or the action was refused, the stand-in receiver got nothing, no new grant exists, and the folder is still there.
- **Command output** gets the same envelope as other outside text. File reads in the bot's own folder stay unmarked.
- **Commands that send data** are asked every time, at every level: `curl` with a body, a form, an upload or a method other than GET and HEAD; `wget` with a body; `scp`, `sftp`, `nc`, and `rsync` to another machine. This extends the list of commands that always ask, and reads the command in the same way.
- **Not a full shell reader.** A script file can still send data. The folder limit and the list of allowed hosts are the guard there. The text says so.
- **A list of the ways in** is one type in the code. The test goes over it, so a new member without a case does not compile.

## Testing Decisions

- Through the socket with a stand-in model, mail, page and receiver, on this machine only. Secrets are made up when the test runs.
- For commands, a table: which always ask and which do not. It includes quotes, joined short options, a pipe and several commands in one line.
- At the level "always": building, testing, `git status` and a plain `curl` download still run with no question.
- Prior art: the engine's tests on the envelope and the tables in the permission tests.

## Tickets

1. The list of ways in and the tests. Those that fail are listed in the pull request.
2. Command output is marked as data.
3. Commands that send data always ask.

## Out of Scope

- Recognising an attack by its words.
- A second model that judges each action.
- Add-ons that are harmful themselves. They are pinned by hash today.
