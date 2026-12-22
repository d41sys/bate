# Bate

A personal bot app for the Mac. You create bots, give each one a job, and talk to them. A bot can use your own AI subscription, read and change files, run commands, use connected services and run on a schedule. A background service owns the work, so it continues when the window is closed.

Bate runs entirely on your Mac. The project runs no server.

## Status

Early development. There is no release yet: to use Bate, build it from source (see [Requirements](#requirements)). The code of every part below is in this repository.

| Part | What it is |
|---|---|
| Sign-in | Sign in to your ChatGPT subscription, or use an API key or a local model. Claude runs through its own command-line program, as an installed agent (ACP) |
| Engine | Bate's own agent loop, written in Rust |
| Background service | Owns the bots, their history, schedules and permission questions |
| Window | Bate's own native macOS window, drawn in Rust on weft |

What the code does today:

- **Routines:** a bot runs on a schedule, owned by the background service.
- **Connectors:** a bot uses MCP servers, over standard input and output or over HTTP.
- **Permissions:** the engine asks the service before every tool call, and each bot keeps a log of the decisions.
- **Limits:** each bot's engine runs in a sandbox, and its network access can be limited.
- **Browser:** a bot drives a browser window with a profile of its own.
- **Other ways in:** chat apps, and a page for other devices on the local network, which is off until you turn it on.
- **Undo:** a bot's file change can be put back.
- **Voice:** hold a key to talk.

[`docs/architecture.md`](docs/architecture.md) shows how the parts fit together. [`evals/`](evals/README.md) measures the engine: an offline scorecard that runs in CI, and 20 tasks run against a live model.

The plan is in the [issues](../../issues), grouped by release milestone.

## Requirements

macOS 13 or later on Apple Silicon. The Rust version is pinned in `rust-toolchain.toml`.

The web page for other devices needs Node 24 or later: run `npm ci && npm run build` in `window/ui` before building the Rust workspace so `appd` embeds it. `cargo run -p native` then opens the window.

Bate keeps its secrets (model key, sign-ins, channel tokens) in a macOS keychain, not in `app.db`. A build signed with a Developer ID uses the login keychain. A build from source has no Team ID, and the login keychain asks about every secret again after every rebuild. To avoid that, run `window/dev-identity.sh` once: it makes a self-signed code-signing certificate named `Bate Dev` in a keychain file of its own and asks nothing. `window/sign-dev.sh`, run after each `cargo build`, signs `appd`, `agentcore` and `native` under `target/debug` and `target/release` with it. A build signed that way keeps its secrets in `secrets.keychain` in Bate's data folder, where macOS goes by the signer alone and asks nothing after a rebuild. That file is protected like `app.db`, by the folder being readable to you alone, not by your login password: a bot you gave the whole disk can read both. A secret an earlier version stored in the login keychain is moved at its first use, and macOS asks about it that one time (choose Allow). A build signed ad hoc stays with the login keychain and is asked about at every rebuild. The question appears while Bate goes on working: a request that needs that secret says that macOS is asking and can be sent again once you have answered. If you say no, Bate does not ask again by itself; Settings, under ChatGPT, then has an **Ask again** button.

`window/bundle.sh` builds `Bate.app` (signed with `Bate Dev` once `window/dev-identity.sh` has run, else ad hoc). Copy it to `/Applications` and open it: the app registers the background service itself, and the first screen points at Settings for ChatGPT or a model server. Notarisation needs an Apple Developer ID and is off until `BATE_NOTARIZE_PROFILE` is set; see `PROTOCOL.md`, "The app".

A release downloaded from GitHub is signed ad hoc and not notarised: Bate has no Apple Developer ID. macOS blocks the first open of such an app. Open it once and close the message, then go to System Settings > Privacy & Security and choose **Open Anyway** (macOS 15 and later; on macOS 13 and 14, Control-click the app and choose Open). After that it opens like any app. A release keeps its secrets in the login keychain, and macOS asks about each of them again after every update (see above).

## Licence

Apache-2.0. See [`LICENSE`](LICENSE) and [`NOTICE`](NOTICE).
