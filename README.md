# Bate

A personal bot app for the Mac. You create bots, give each one a job, and talk to them. A bot can use your own AI subscription, read and change files, run commands, use connected services and run on a schedule. A background service owns the work, so it continues when the window is closed.

Bate runs entirely on your Mac. The project runs no server.

## Status

Early development. A version is released when it is on the [releases page](../../releases); without one there, build Bate from source (see [Requirements](#requirements)). The code of every part below is in this repository.

| Part | What it is |
|---|---|
| Models | Sign in to your ChatGPT subscription, run a bot on the Claude Code you have and your Claude plan (as an installed agent, ACP), use a Claude API key (billed by Anthropic), or give another model server, hosted or local |
| Engine | Bate's own agent loop, written in Rust |
| Background service | Owns the bots, their history, schedules and permission questions |
| Window | Bate's own native macOS window, drawn in Rust on weft |

What the code does today:

- **Routines:** a bot runs on a schedule, owned by the background service. What waits for you is on one page, Today. Another, Week ahead, shows when each one runs in the next seven days. One question can go to several bots at once, and their answers stand side by side.
- **Coming up:** Today shows the next events of your calendar, once you turn that on, and a bot prepares you for one when you ask.
- **Usage:** one page says what your bots used and about what it cost, per day, by bot, by model and by what started the work.
- **Kept replies:** press Keep under a good answer. All of them are on one page, with a search, and each opens where it was said.
- **Briefs:** a bot proposes actions on a card, such as a reply to a mail. Each one runs only when you approve it.
- **Study:** from a Brief, a Study bot works on the topic with you and proposes a note for your notes vault.
- **Connectors:** a bot uses MCP servers, over standard input and output or over HTTP.
- **Permissions:** the engine asks the service before every tool call, and each bot keeps a log of the decisions.
- **Limits:** each bot's engine runs in a sandbox, and its network access can be limited.
- **Browser:** a bot drives a browser window with a profile of its own.
- **Other apps:** a bot can use other apps on the Mac through Bate Helper, a separate program that holds the macOS permissions for it. Mail, Calendar and other Apple apps have tools of their own.
- **Quick Ask:** a small panel, opened by a shortcut over any app, to ask a bot at once. "Ask Bate" in the Services menu of any app opens it with the text or files selected there.
- **Dictate into any app:** hold a key and speak; the words, recognized on this Mac, go where the cursor is. Off until you turn it on.
- **Other ways in:** chat apps, and a page for other devices on the local network, which is off until you turn it on.
- **Undo:** a bot's file change can be put back.
- **Voice:** hold a key to talk instead of typing, or talk back and forth: what you say is sent, the reply is read aloud, and it listens again.

[`docs/architecture.md`](docs/architecture.md) shows how the parts fit together. [`evals/`](evals/README.md) measures the engine: an offline scorecard that runs in CI, and 20 tasks run against a live model.

The plan is in the [issues](../../issues), grouped by release milestone.

## Requirements

macOS 13 or later on Apple Silicon. The Rust version is pinned in `rust-toolchain.toml`.

The web page for other devices needs Node 24 or later: run `npm ci && npm run build` in `window/ui` before building the Rust workspace so `appd` embeds it. `cargo run -p native` then opens the window.

Bate keeps its secrets (model key, sign-ins, channel tokens) in a macOS keychain, not in `app.db`. A build signed with a Developer ID uses the login keychain. A build from source has no Team ID, and the login keychain asks about every secret again after every rebuild. To avoid that, run `window/dev-identity.sh` once: it makes a self-signed code-signing certificate named `Bate Dev` in a keychain file of its own and asks nothing. `window/sign-dev.sh`, run after each `cargo build`, signs `appd`, `agentcore` and `native` under `target/debug` and `target/release` with it. A build signed that way keeps its secrets in `secrets.keychain` in Bate's data folder, where macOS goes by the signer alone and asks nothing after a rebuild. That file is protected like `app.db`, by the folder being readable to you alone, not by your login password: a bot you gave the whole disk can read both. A secret an earlier version stored in the login keychain is moved at its first use, and macOS asks about it that one time (choose Allow). A build signed ad hoc stays with the login keychain and is asked about at every rebuild. The question appears while Bate goes on working: a request that needs that secret says that macOS is asking and can be sent again once you have answered. If you say no, Bate does not ask again by itself; Settings, under ChatGPT, then has an **Ask again** button.

`window/bundle.sh` builds `Bate.app` (signed with `Bate Dev` once `window/dev-identity.sh` has run, else ad hoc). Copy it to `/Applications` and open it: the app registers the background service itself, and the first screen offers ChatGPT, Claude Code on your own plan, a Claude API key or another model server. Notarisation needs an Apple Developer ID and is off until `BATE_NOTARIZE_PROFILE` is set; see `PROTOCOL.md`, "The app".

To try a change on the app itself without touching the Bate you use, run `window/trial.sh`. It builds "Bate Trial" from this checkout and opens it beside the installed app, with data, a service and an id of its own, a made-up model server and Telegram, and stand-ins for Mail, Calendar, Messages and the other Apple apps. What stays real (web sites, installed agents, control of other apps) is at the top of the script. `window/trial.sh stop` ends it and `window/trial.sh remove` deletes it with its data.

What macOS does with a downloaded release depends on how it was signed; the record of its walkthrough in [`docs/releases`](docs/releases) says which way. Signed with a Developer ID and notarised by Apple, it opens after macOS's usual question about a downloaded app. Signed ad hoc or with the self-made `Bate Dev` certificate, it is not notarised and macOS blocks the first open: open it once and close the message, then go to System Settings > Privacy & Security and choose **Open Anyway** (macOS 15 and later; on macOS 13 and 14, Control-click the app and choose Open). After that it opens like any app. An ad hoc release is a new app to macOS after every update, so the Keychain asks about each of its secrets again.

## Licence

Apache-2.0. See [`LICENSE`](LICENSE) and [`NOTICE`](NOTICE).
