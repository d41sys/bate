Of the 17 other apps, 10 are TypeScript or JavaScript, 4 Rust, 2 Python and 1 Go; Bate is Rust, the smallest of those with public source by a factor of six, the only one that runs on macOS alone, and closest in technology to Kwant and ZeroClaw, with Tern nearest to its window and Muse nearest to its engine. MausBot is the nearest in purpose and among the furthest in build.

# Technology inside the apps

Compared 2026-11-18. This folder answers one question: what is each app built from? It does not score features; [`../components/`](../components/README.md) does that. Files 01 to 06 and 08 have 17 rows each (runtime to licence) and cite `path:line` for every claim. File 07 covers the three apps that publish no source and names the kind of evidence behind each claim instead. The tables below are the short form of those files and carry no citations of their own.

## Apps and sizes

Fourteen apps and Bate were read from shallow clones of the default branch. Order of preference when apps disagree: pi, then omp, then the bot apps. Files are source files tracked by git (`git ls-files`, counted by extension), the same way for every app.

Tern, Grok Bot and Muse, marked † in every table, publish no source. They were read from the programs their vendors ship, without running them. That is weaker evidence than source lines: a name found in a program does not prove the program uses it, so their cells say what the program contains.

| App | Repo | Commit | Source files | Largest groups | Details |
|---|---|---|---|---|---|
| pi | `earendil-works/pi` | `cead615b` | 4,754 | ts 3,546, tsx 129, mjs 66, swift 25, rs 17 | [01](01-pi-and-omp.md) |
| omp (oh-my-pi) | `can1357/oh-my-pi` | `7a53f0a2` | 10,737 | ts 6,885, rs 1,093, py 193, tsx 135 | [01](01-pi-and-omp.md) |
| OpenClaw | `openclaw/openclaw` | `fea4a9d2` | 65,792 | ts 52,033, swift 1,840, tsx 1,648, mjs 1,225, kt 657 | [02](02-openclaw-and-hermes.md) |
| Hermes Agent | `NousResearch/hermes-agent` | `3f5a11f6` | 26,910 | py 12,636, ts 4,037, tsx 1,587 | [02](02-openclaw-and-hermes.md) |
| nanobot | `HKUDS/nanobot` | `53a55658` | 2,450 | py 1,072, tsx 449, ts 434 | [03](03-nanobot-and-the-openbots.md) |
| OpenBot (CopilotKit) | `CopilotKit/OpenBot` | `6469c412` | 4,797 | ts 3,148, tsx 994, rs 103, py 100 | [03](03-nanobot-and-the-openbots.md) |
| openbot (nightly-labs) | `nightly-labs/openbot` | `25cc00c1` | 9,517 | ts 5,506, tsx 1,751, swift 23 | [03](03-nanobot-and-the-openbots.md) |
| ZeroClaw | `zeroclaw-labs/zeroclaw` | `bec292f6` | 2,421 | rs 1,269, ts 118, tsx 81, py 51 | [04](04-zeroclaw-picoclaw-nanoclaw.md) |
| PicoClaw | `sipeed/picoclaw` | `bbf6893c` | 1,393 | go 868, tsx 114, ts 61 | [04](04-zeroclaw-picoclaw-nanoclaw.md) |
| NanoClaw | `nanocoai/nanoclaw` | `7bf3e9c7` | 1,395 | ts 1,006 | [04](04-zeroclaw-picoclaw-nanoclaw.md) |
| Kwant | `alexsergivan/kwant` | `b4b040c5` | 2,872 | rs 651, mjs 265, tsx 223, ts 184 | [05](05-kwant-brigade-aionui.md) |
| Brigade | `spinabot/brigade` | `6aa84b6b` | 1,590 | ts 1,404 | [05](05-kwant-brigade-aionui.md) |
| AionUi | `iOfficeAI/AionUi` | `e108b6b5` | 2,347 | ts 1,052, tsx 563 | [05](05-kwant-brigade-aionui.md) |
| MausBot | `milind-soni/OpenMausBot` | `c444029f` | 8,793 | ts 5,788, tsx 692, mjs 570, mts 77 | [08](08-mausbot.md) |
| Tern † | no public source | version 0.9.27 | n/a | one Rust program, 178 MB | [07](07-tern-grok-bot-muse.md) |
| Grok Bot † | no public source | version 0.78.5 | n/a | 900 files in `app.asar`: js 644, cjs 50 | [07](07-tern-grok-bot-muse.md) |
| Muse † | no public source | version 1.4.4 | n/a | one Rust program, 353 MB, with llama.cpp and V8 inside | [07](07-tern-grok-bot-muse.md) |
| **Bate** | `d41sys/bate` | `78f8217` | 212 | rs 62, tsx 15, ts 15, sh 4 | [06](06-bate.md) |

Three repos do not contain their own engine, so their engine rows describe only what is visible:

- **AionUi:** the agent loop, storage, scheduling and channels are in a separate Rust binary, `aioncore`, built from another repo.
- **OpenBot (CopilotKit):** the server, the bot computer and the supervisor ship as a published container image; their source is not in the repo.
- **openbot (nightly-labs):** it downloads and drives vendor agent programs, so agent behaviour lives in those.

Two of the † apps have no engine on the machine either: Tern runs other agents instead of its own, and no agent loop was found in Grok Bot, whose loop appears to run on its vendor's servers.

## Language, runtime and desktop shell

| App | Main language | Runtime | Desktop shell | UI toolkit |
|---|---|---|---|---|
| pi | TypeScript | Node 22.19 or newer; the standalone binary is compiled with Bun | none (terminal program) | own terminal renderer, `pi-tui` |
| omp | TypeScript and Rust | Bun 1.4.4 or newer; 12 Rust crates loaded in-process as one N-API addon | none | fork of `pi-tui` backed by Rust; React 19 for two side web UIs |
| OpenClaw | TypeScript, with Swift and Kotlin apps | Node 24, pnpm | native Swift/SwiftUI on macOS; Tauri 2 on Linux; native iOS and Android apps | Solid 2 web UI; `pi-tui` 1.4.0 terminal UI |
| Hermes Agent | Python, with TypeScript UIs | Python 3.11 to 3.14; Node 26 for the UIs | Electron 44 | React 19, Tailwind 4, Radix; own fork of Ink for the terminal |
| nanobot | Python | Python 3.11 or newer; Bun for the terminal UI | none in the repo | React 18 web UI; OpenTUI terminal UI |
| OpenBot (CopilotKit) | TypeScript | Bun 1.4.3; the backend runs as Docker or Podman containers | Tauri 2, used only to install and start the containers | React 19, Tailwind 4, TanStack, CopilotKit |
| openbot (nightly-labs) | TypeScript | Bun 1.4.2, Node 24 | Electron 45 | SolidJS 2, Kobalte, Tailwind 4 |
| ZeroClaw | Rust | Rust 1.96 or newer, tokio | Tauri 2 tray app that loads the daemon's web dashboard | React 19 dashboard; ratatui terminal UI |
| PicoClaw | Go | Go 1.25, built without CGO | none; a Go web server with a tray icon (`fyne.io/systray`) | React 19, shadcn and Radix, Tailwind 4 |
| NanoClaw | TypeScript | Node 22 on the host; Bun 1.4.4 inside the container | none | terminal prompts only |
| Kwant | Rust | Rust 2021, Tokio and Axum | Tauri 2 | React 18, Tailwind 3 |
| Brigade | TypeScript | Node 22.12 or newer | none | pi's `pi-tui` 0.79.9 |
| AionUi | TypeScript | Node 22 to 24; Bun for installs | Electron 37 | React 19, Arco Design, UnoCSS |
| MausBot | TypeScript | Node 24 or newer, pnpm; the packaged server runs on Electron's own Node | Electron 43 | React 19, Tailwind 4, no component library |
| Tern † | Rust | native program; `tokio` is named in it; Luau scripting through `mlua` | native, no web view | own GPU-drawn interface on `wgpu` (Metal) |
| Grok Bot † | JavaScript, with Swift and Rust helpers | Electron 42 on Chromium 148; Node version not established | Electron 42 | React (version not in the app), Base UI, StyleX |
| Muse † | Rust, with llama.cpp (C++) compiled in | native program; the V8 engine is embedded for scripts | none (terminal program) | `ratatui` with `crossterm` |
| **Bate** | Rust | Rust 1.92, edition 2024; threads, no async runtime in the service or engine | Tauri 2 | React 19, no component library or CSS framework |

## Processes and storage

| App | Processes and how they talk | Database | Conversations and memory |
|---|---|---|---|
| pi | one Node process; JSON lines on stdin/stdout in RPC mode | none in the terminal program | JSONL files |
| omp | one Bun process with Rust in-process; child workers for speech | `bun:sqlite` | JSONL files; `mnemopi` memory in SQLite with optional embeddings |
| OpenClaw | one gateway; clients and devices connect over WebSocket with JSON frames | Node's built-in `node:sqlite` with Kysely; Postgres optional | SQLite; optional vectors (`sqlite-vec`, pgvector, LanceDB) |
| Hermes Agent | one Python gateway; every UI connects over WebSocket JSON-RPC | Python's built-in `sqlite3` with FTS5 | SQLite; `MEMORY.md` and `USER.md` |
| nanobot | one Python gateway; UIs over WebSocket and REST | Python's built-in `sqlite3` | SQLite; `MEMORY.md` and `history.jsonl` |
| OpenBot (CopilotKit) | several containers (server, bot computer, supervisor, agent) over REST, AG-UI and WebSocket | PostgreSQL 17 | threads and memory in CopilotKit Intelligence, outside the repo |
| openbot (nightly-labs) | Electron main, renderer and utility processes; one child process per agent program over stdio | `node:sqlite`, stored as events | SQLite |
| ZeroClaw | one daemon; JSON-RPC over a Unix socket; HTTP and WebSocket gateway (axum) | `rusqlite` 0.40, bundled; Postgres and Qdrant optional | SQLite with FTS5 and embeddings |
| PicoClaw | a launcher starts the gateway; WebSocket and REST | `modernc.org/sqlite` (pure Go) | JSONL files; SQLite FTS5 index; Markdown files |
| NanoClaw | one Node host and one Docker container per conversation; they exchange messages through two SQLite files each side polls | `better-sqlite3` on the host, `bun:sqlite` in the container | Claude's own `.jsonl` transcripts; Markdown memory |
| Kwant | one Tokio/Axum server inside the Tauri app; one child process per turn for agent programs; SSE and WebSocket to the UI | SQLite through `sqlx` 0.8 | SQLite; memory search over embeddings plus FTS5 |
| Brigade | one gateway; clients over WebSocket | none (files); Convex optional | pi's JSONL transcripts; `MEMORY.md` |
| AionUi | Electron main and renderer, plus the `aioncore` child over HTTP and WebSocket | inside `aioncore`, not visible | not visible |
| MausBot | Electron main forks one local harness; the UI talks to it over HTTP and one SSE stream; agent programs as child processes over stdio; a separate companion process for phones | `node:sqlite` with FTS5; DuckDB for a data engine | SQLite messages, NDJSON events per thread; Markdown memory; no vectors found |
| Tern † | main app, a session daemon started by launchd and a tray helper, over Unix sockets; agents as child processes over stdio | bundled SQLite, used by a data viewer; app state in plain files | kept by the agent it runs; Markdown memory for its built-in assistant; no vectors found |
| Grok Bot † | Electron main and renderer, plus two utility processes (agent coordinator, local-tool daemon); Connect-RPC to the vendor's servers | none for app state (JSON files); `node:sqlite` only to read the Messages database | saved through the vendor's server; local file format not found; no vectors found |
| Muse † | one program; `muse serve` hosts sessions over JSON-RPC on stdio or a Unix socket | SQLite is bundled; its use was not established | `session.jsonl` files; memory tools; no vector database found |
| **Bate** | `appd` service as a login item; one `agentcore` child per bot over JSON lines on stdin/stdout; window over a Unix socket; other devices over HTTPS long-polling | `rusqlite` 0.37, bundled | JSONL files; Markdown memory; no vectors |

## Model calls and agent loop

| App | How it calls models | Whose agent loop | Other engines it runs |
|---|---|---|---|
| pi | vendor SDKs (`openai`, `@anthropic-ai/sdk`, `@google/genai`, AWS Bedrock) | own (`pi-agent-core`, 952 lines) | none |
| omp | own HTTP and own SSE reader; no vendor SDK | own, forked from pi's (4,206 lines) | none |
| OpenClaw | own package wrapping the vendor SDKs | own, adapted from pi's | Codex app-server; ACP agents |
| Hermes Agent | `openai` SDK plus own adapters; Anthropic SDK optional | own, in Python | none |
| nanobot | vendor SDKs (`anthropic`, `openai`, `boto3`) | own, in Python | none |
| OpenBot (CopilotKit) | whatever each framework uses (LangChain, LiteLLM, AI SDK and others) | none of its own in the repo: 13 agent frameworks behind the AG-UI protocol, LangGraph by default | any AG-UI endpoint |
| openbot (nightly-labs) | not directly; through vendor programs and SDKs | none of its own | Codex app-server, Claude Agent SDK, pi over RPC, Muse, ACP agents |
| ZeroClaw | own `reqwest` clients and own SSE parsing | own, in Rust | optional tools that hand work to Claude Code, Codex, Gemini and OpenCode programs |
| PicoClaw | mixed: official Go SDKs for Anthropic, OpenAI, Bedrock and Copilot; own HTTP for OpenAI-compatible servers and Gemini | own, in Go | none |
| NanoClaw | Claude Agent SDK | Claude Code's, inside a container | Codex, OpenCode, Ollama through install skills |
| Kwant | own `reqwest` calls and hand-written SSE | own, for API models | `claude -p`, `codex exec` and `grok`, one child process per turn |
| Brigade | pi's `pi-ai` 0.79.9 | pi's, in-process (`pi-coding-agent` 0.79.9) | Claude Code as a child process |
| AionUi | vendor SDKs are in the repo; use at run time not visible | none in the repo (`aioncore`) | agent programs over ACP (Claude Code, Codex, Gemini CLI and others, per its README) |
| MausBot | own `fetch` and own SSE reader for API models; the one vendor SDK is Meta's, for Muse Code | own for 9 API-key drivers; for the other 22 of 31 drivers, the driven program's | Claude Code, Codex, Pi and Muse Code through their own protocols; 18 ACP agents |
| Tern † | none of its own | none of its own | omp over its RPC mode, by default; Claude Code, Codex and Copilot over ACP |
| Grok Bot † | Connect-RPC to the vendor's backend; no vendor SDK; the server picks the model | none found locally; inferred to run on the vendor's servers, with the desktop supplying tools | none |
| Muse † | own HTTP (`reqwest`) to Meta's API; local models in the embedded llama.cpp; no vendor SDK | own, in Rust | none |
| **Bate** | own HTTP with `ureq` 3 (chat completions and Responses SSE); no vendor SDK | own, in Rust | ACP agents installed on the Mac |

## Extension protocols and sandbox

| App | MCP | ACP | What limits the commands a bot runs |
|---|---|---|---|
| pi | own client | none | nothing built in (a micro-VM is offered as an example extension) |
| omp | own client | own server | no OS sandbox; separate worktrees or overlays for subagents |
| OpenClaw | official SDK | client | Docker, Podman or SSH backends; no OS sandbox of its own |
| Hermes Agent | official SDK, client and server | server | Docker, Modal, Daytona, SSH or Vercel backends; no OS sandbox |
| nanobot | official SDK, client | none | bubblewrap on Linux, `sandbox-exec` on macOS, job objects on Windows |
| OpenBot (CopilotKit) | client inside the server (not visible) | none; AG-UI instead | one container per bot; gVisor optional |
| openbot (nightly-labs) | official SDK, client and a local server | client, official SDK | `sandbox-exec` on macOS only; refuses on Linux |
| ZeroClaw | own client | server and bridge | Landlock, Bubblewrap, Firejail, Docker or `sandbox-exec`; plugins run as WebAssembly in wasmtime |
| PicoClaw | official Go SDK, client | none | `bwrap` on Linux; restricted token and Job Object on Windows; nothing on macOS |
| NanoClaw | official SDK | none | Docker container per conversation with capabilities dropped |
| Kwant | own client, plus own gateway that serves its tools to agent programs | none | Docker with no network; `sandbox-exec` on macOS when switched on |
| Brigade | own server only; no client found | none ("permanently dropped") | nothing; pattern guards only |
| AionUi | official SDK for one built-in server; the rest in `aioncore` | the main protocol to agent programs | nothing in the repo |
| MausBot | own client, plus own MCP servers mounted into every engine and one for outside tools | client (18 agents) | approval levels, default full access; no OS sandbox; Docker Local VM; bubblewrap on Cloud homes only |
| Tern † | passes the user's MCP servers to the agents it runs | own client | nothing of its own beyond permission prompts; the app is not sandboxed |
| Grok Bot † | client; library not identifiable | none | a shell policy with three levels; the program that would enforce it is not in the app |
| Muse † | client, `rmcp` library | none; its own JSON-RPC session protocol instead | `sandbox-exec` on macOS, bubblewrap on Linux, own code on Windows |
| **Bate** | own client | own client | macOS `sandbox-exec` |

## Browser, computer and voice

| App | Browser control | Computer control | Voice |
|---|---|---|---|
| pi | none | none | none in the terminal program |
| omp | `puppeteer-core`; Chrome extension for existing tabs | own Rust code (AT-SPI on Linux, AppKit on macOS, UI Automation on Windows) | on-device: sherpa-onnx in, `ptts` out; live voice over WebRTC |
| OpenClaw | `playwright-core` over CDP; `chrome-devtools-mcp`; Chrome extension | `cua-driver`; Peekaboo on macOS | provider plugins; on-device Apple SpeechAnalyzer, MLX and ONNX |
| Hermes Agent | `browser-harness`; raw CDP | `cua-driver` over MCP | on-device faster-whisper or whisper.cpp in; edge-tts, cloud or local models out |
| nanobot | none | none | cloud speech-to-text only |
| OpenBot (CopilotKit) | Chromium in the bot's container (library not visible) | the same container | on-device: Apple `SFSpeechRecognizer`, Windows SAPI, the browser's recogniser; no speech out |
| openbot (nightly-labs) | Electron web view driven by raw CDP | `cua-driver`; Sunshine and Moonlight for remote desktop | on-device sherpa-onnx (Parakeet, Whisper, Bark); ElevenLabs |
| ZeroClaw | external `agent-browser` program, WebDriver (`fantoccini`), or an HTTP computer-use endpoint | `screencapture` and `osascript` in the tray app | cloud in and out; wake word |
| PicoClaw | none in Go; `agent-browser` as a skill in the larger Docker image | none | cloud in and out |
| NanoClaw | `agent-browser` and Chromium inside the container | none | none |
| Kwant | raw CDP over WebSocket | none found | cloud speech-to-text only |
| Brigade | `playwright-core` | none | cloud in and out; free Edge speech out |
| AionUi | `chrome-devtools-mcp` over Electron's debugger | not visible | speech-to-text through the backend; no speech out |
| MausBot | `agent-browser` by default; own raw-CDP Chrome driver as opt-in | embedded `cua-driver`; Boat cloud desktops, Local VM, Android over USB | 8 speech providers out; live calls through OpenAI realtime; Apple speech in on Mac, Fish Audio elsewhere |
| Tern † | own browser panes on WPE WebKit, downloaded after install | `ScreenCaptureKit` and `CoreGraphics` are linked; Apple Events allowed | live voice for its built-in assistant, through omp's sign-in; no speech model found |
| Grok Bot † | Playwright is named but not bundled | a Swift helper: `ScreenCaptureKit`, Accessibility, Vision text recognition | live voice over WebSocket to xAI; no speech model bundled |
| Muse † | none found; web fetch and search tools only | macOS Accessibility, synthetic input events, `ScreenCaptureKit` | speech in through a remote service; no speech out found |
| **Bate** | Chrome over CDP on a pipe, not a network port | macOS Accessibility and window capture in a helper; AppleScript | the system's Dictation in; the web view's `speechSynthesis` out |

## Channels and scheduling

| App | Messaging channels | Built with | Scheduling |
|---|---|---|---|
| pi | Discord, in the experimental server only | `discord.js` | none |
| omp | none | n/a | none |
| OpenClaw | Telegram, Discord, Slack, WhatsApp, Matrix, Teams, email, LINE and more | one library per channel, as plugins (grammY, Bolt, Baileys and others) | `croner` |
| Hermes Agent | 26 platform plugins | python-telegram-bot, discord.py, slack-bolt, mautrix; Baileys in a Node bridge | `croniter` with own scheduler |
| nanobot | Telegram, Discord, Slack, Matrix, WhatsApp, Feishu, email and more | one optional Python library per channel | `croniter` with own service |
| OpenBot (CopilotKit) | Slack and Teams, through a separate project | AG-UI | own, on a PostgreSQL work queue |
| openbot (nightly-labs) | Telegram, Discord, Slack, WhatsApp | a relay service: direct Bot API, `@discordjs/*`, vendored Baileys | own timer; no cron library |
| ZeroClaw | Telegram, Discord, Slack, Matrix, WhatsApp, email, Nostr and more | own clients for Telegram, Discord and Slack; library crates for Matrix, Nostr, WhatsApp and email | `cron` crate with own scheduler |
| PicoClaw | Telegram, Discord, Slack, WhatsApp, Matrix, Feishu, LINE, QQ and more | one Go library per channel | `gronx` with own service |
| NanoClaw | terminal only as shipped; others are added by install skills | Vercel Chat SDK adapters; Baileys | `cron-parser` with own sweep |
| Kwant | Telegram | own Bot API client | own; no cron crate |
| Brigade | WhatsApp, Telegram, Discord, Slack, iMessage | Baileys, grammY, discord.js, Slack SDK | `croner` |
| AionUi | Telegram, Lark, DingTalk, WeCom, per its README | inside `aioncore`, not visible | inside `aioncore` |
| MausBot | none found in the repo; email tools; Slack on paid Cloud plans only | email: `imapflow`, `nodemailer`; Slack runs in a hosted service outside the repo | own scheduler; `croner` for cron text |
| Tern † | none found | n/a | scheduled tasks for its built-in assistant; a launchd login agent; no cron library found |
| Grok Bot † | Messages, Slack, Teams, Gmail, email, phone calls, seen as tool and connector names | not established; Messages is read from its local database | automations with cron and webhook triggers; where they run was not established |
| Muse † | none | n/a | cron tools inside a session; whether jobs outlive the process was not checked |
| **Bate** | Telegram, Discord | own Bot API and gateway clients; no bot library | own, on the `jiff` time library |

## Secrets, packaging, updates and licence

| App | Secrets at rest | Ships as | Updates | Licence |
|---|---|---|---|---|
| pi | plain `auth.json`, mode 0600 | npm, compiled binaries, install script, Nix | `pi update` | MIT |
| omp | SQLite `agent.db`, mode 0600 | binaries, Homebrew, npm, Nix, Docker | `omp update` | MIT |
| OpenClaw | SQLite or plain files on the gateway; Keychain in the Apple apps; 1Password and Vault plugins | npm, Docker, signed macOS app, AppImage and deb, mobile apps | Sparkle on macOS; Tauri updater on Linux | MIT |
| Hermes Agent | `.env` and `auth.json`; encrypted vault file; OS keychain optional | install script, Docker, Electron installers, Nix | `electron-updater`; `hermes update` | MIT |
| nanobot | plain `config.json`, mode 0600 | PyPI, Docker, terminal binaries | `nanobot update` | MIT |
| OpenBot (CopilotKit) | server: encrypted with a key from the environment; desktop: OS keychain | Tauri installers, container images, Helm charts, mobile app | Tauri updater | MIT; CopilotKit Intelligence is licensed separately |
| openbot (nightly-labs) | Electron `safeStorage` (Keychain on macOS), key file as fallback | Electron installers, Docker, mobile app | `electron-updater` | PolyForm Noncommercial 1.0.0 |
| ZeroClaw | encrypted in `config.toml` (ChaCha20-Poly1305), key file mode 0600 | archives for 10 targets, Tauri bundles, Docker, crates.io, AUR, Scoop, Nix, firmware | `zeroclaw update` with rollback | MIT or Apache-2.0 |
| PicoClaw | `.security.yml`; AES-256-GCM optional | archives, deb and rpm, Docker, DMG, Windows installer, Android | self-update from GitHub releases | MIT |
| NanoClaw | a credential gateway, so the agent never holds keys; host tokens in `.env` | git clone and a setup script; a container image | an update skill | MIT |
| Kwant | AES-256-GCM vault files for site passwords; API keys in SQLite; Bitwarden optional | dmg, deb, AppImage, Windows beta, Docker, Homebrew | Tauri updater, signed | AGPL-3.0-only; a commercial licence is offered |
| Brigade | files under `~/.brigade/`, mode 0600 | npm | `brigade update` (npm) | MIT |
| AionUi | not visible; no keychain use found in the repo | Electron installers, web runtime, Docker, mobile app | `electron-updater` | Apache-2.0 |
| MausBot | Electron `safeStorage` file; `config.json` mode 0600 when headless; 1Password optional | Electron installers for macOS, Windows and Linux; Docker; headless server; phone apps (source not in repo) | vendored `electron-updater`, GitHub Releases | Apache-2.0; `enterprise/` source-available with a licence key |
| Tern † | macOS Keychain, owner-only files as the fallback | one signed macOS app with a tray helper | own feed, hourly check, SHA-256 check | not stated in the app |
| Grok Bot † | Electron `safeStorage` (Keychain on macOS); 1Password integration | one signed macOS Electron app | Squirrel.Mac | not stated in the app |
| Muse † | `auth.json` and a credential store with a keychain fallback; the default was not established | one signed program | none found | proprietary |
| **Bate** | macOS Keychain only | one macOS app | own feed, Ed25519 signature check, atomic swap | Apache-2.0 |

Tests and quality tooling are row 17 of each per-app file; a shipped program shows none.

## Where Bate sits

Counted over all 18 apps, from the tables above. Counts that include a † app rest on the weaker evidence described under "Apps and sizes".

- **Closest relatives:** Kwant (Rust, Tauri 2, React, SQLite, own HTTP model calls, raw CDP, own Telegram client, own scheduler) and ZeroClaw (Rust, Tauri 2, bundled `rusqlite`, own HTTP model calls, own MCP client, `sandbox-exec` as one of its sandboxes). Both build their server on tokio and also run on Linux and Windows; Bate's service and engine use plain threads (tokio is present only in the window, through Tauri) and Bate runs on macOS only.
- **Closest of the † apps:** Tern to Bate's window (a Rust desktop app that runs other agents over ACP with its own client code, keeps secrets in the Keychain and updates with its own code, but has no engine and no web view) and Muse to Bate's engine (own loop and own HTTP model calls in Rust, `sandbox-exec` on macOS, computer control through the Accessibility API, JSONL conversation files). Grok Bot shares the least: Electron, with the model calls and, by inference, the agent loop on its vendor's servers.
- **Nearest in purpose, far in build:** MausBot is also a roster of bots in a chat window on the user's machine. It is built the other way round: Electron and TypeScript, 22 of its 31 drivers launch another agent program and only 9 run its own loop, permissions default to full access, and it has no OS sandbox. Its work stops when the app quits, unless the user installs its headless server or pays for its Cloud.
- **Own code where others take a library:** Bate, omp, ZeroClaw, Kwant and Muse call model APIs without a vendor SDK, as MausBot does for its API-key models. Bate, pi, omp, ZeroClaw, Kwant and MausBot have their own MCP client. Bate, Tern and MausBot have their own ACP client code. Of the apps with a desktop shell, Bate, ZeroClaw and Tern update with their own code; the rest use Sparkle, the Tauri updater, `electron-updater` or Squirrel.
- **Only in Bate:** the Keychain as the only place secrets are kept (Tern falls back to files), and the system's Dictation command for speech in.
- **Not in Bate, present in several others:** a terminal UI (8: pi, omp, OpenClaw, Hermes Agent, nanobot, ZeroClaw, Brigade, Muse), vector or embedding search (4: ZeroClaw and Kwant; omp and OpenClaw as options), on-device speech models (4: omp, OpenClaw, Hermes Agent, openbot), models run on the device (Muse, through llama.cpp), a plugin system beyond MCP and skills, a Linux or Windows build, a mobile app (6: OpenClaw, OpenBot, openbot, AionUi, Tern by its release notes, and MausBot by its docs, with the source outside its repo).
- **Same as most:** SQLite (15 of 18 use it somewhere; OpenBot and Brigade do not, and Muse bundles it without a use being established), `SKILL.md` skills (14, with Grok Bot and Muse), JSONL conversation files (pi, omp, PicoClaw, Brigade, Muse, Bate), Tauri 2 as the shell (Bate, Kwant, ZeroClaw, OpenBot, and OpenClaw on Linux).

## How this was checked

1. Five readers with no shell each read two or three repos and wrote the per-app tables with `path:line` citations.
2. Commits: all 14 confirmed with `git rev-parse` against the headings. The † apps have versions, not commits.
3. Citations: a script resolved every cited path in files 01 to 05 to a file tracked in that repo with at least as many lines as the cited line number. 1,394 of 1,394 resolved, after one path that lacked its folders was corrected. A path cited without its folders was matched by its ending. The script also flagged 8 backticked strings that are not citations: five paths the apps create at run time (`data/v2.db`, `cron/jobs.json` twice, `memory/YYYY-MM-DD.md`, `runtime/agent-process-registry.json`), a container image name (`oven/bun`), a download URL, and one script the cell itself reports as missing.
4. Content: 37 citations behind the tables above were read line by line. 36 said what the cell says; one line number was off by one and is corrected.
5. Bate's citations were read at `78f8217`, and all 64 path and line references in file 06 resolve.
6. Tern, Grok Bot and Muse: three readers inspected the shipped programs with REA and read-only system tools, without launching them. A sample of their text claims was then searched for again in the programs: 31 for Tern and Muse, 14 for Grok Bot. Those and later follow-up searches corrected two claims: `SKILL.md` appears in Tern only as a file-icon name, and vendor names do appear in Grok Bot's protocol definitions. `omp --mode rpc` is stored in Tern as separate arguments.
7. MausBot was added afterwards by one reader with a shell, at `c444029f`. 18 of file 08's citations were then read line by line and all said what the cell says; its "no `sandbox-exec`" search was run again and found nothing. The script of step 3 was not run over file 08.

## Not verified

- **Content of the other ~1,360 citations.** Step 3 proves the file and line exist, not that the line says what the cell claims.
- **"Not found" cells.** Each rests on searches of named folders, listed in the cell, not of the whole tree.
- **Engines outside the repos:** `aioncore` (AionUi), the CopilotKit server image, and the vendor programs openbot drives were not read.
- **Nothing was built or run.** Versions are the ones the manifests pin, not ones observed running.
- **The per-app notes are in the readers' own words** ("I searched…"); they were kept as written.
- **MausBot's other citations** in file 08 were neither resolved by the script nor read. Its hosted Cloud service and its phone apps are outside the repo.
- **The three † apps.** Nothing was disassembled or run, so file 07 records what the programs contain, not what they do. REA could not finish its analysis of Grok Bot's largest file or read Muse's crate list.
