# Technology inside Tern, Grok Bot and Muse

These three have no public source. They were read from the shipped programs with REA (static inspection) and ordinary read-only tools (`otool`, `codesign`, `strings`). Nothing was launched, and no user data was read.

The evidence is of a different kind from files 01 to 06: structure and text found in a binary, not source lines. "Contains" means the symbol or text is in the file. It does not prove the program uses it, and it says nothing about behaviour at run time. Row 1 here describes what the shipped artifact is made of, since there are no source files to count.

Left out on purpose: internal build paths, internal host names, code names, hashes and file offsets. Only what the stack is built from is recorded.

Evidence key:

- `macho`: REA `inspect-macho` on the program.
- `sig`: REA `inspect-signature` and `codesign -dv --entitlements`.
- `libs`: `otool -L` (libraries the program links).
- `str`: a string present in the program (`strings`).
- `notes`: release notes embedded in the program.
- `asar`: a file inside Grok Bot's `app.asar`, read as text.
- `fuses`: REA `inspect-electron-fuses`.

## Tern (`so.stencil.tern`, 0.9.27, `/Applications/Tern.app`)

| Row | Technology (with evidence) |
|---|---|
| 1. Languages | Rust. Two Mach-O arm64 programs: the main one is 177,796,496 bytes, the tray helper 23,197,648 bytes (`macho`). No embedded JavaScript: no Bun or Node payload, no `app.asar` and no `.js` file anywhere in the bundle. The binary carries CSS, HTML and SVG text, fonts, and a Luau scripting engine through `mlua` (`str`). |
| 2. Runtime and build | A native Rust program, linked with LLD against the macOS 15.5 SDK (`macho`). The Rust version is not recoverable, and there is no embedded crate list (REA `inspect-rust-binary` returned none). Libraries named in the binary: `tokio`, `hyper`, `rustls`, `ureq`, `wgpu`, `naga`, `resvg`, `gix`, `iroh`, `jiff`, `mlua`, a bundled SQLite (`str`). |
| 3. What ships | `Tern.app`, 194 MB: the main program, a background-only `Tern Tray.app` helper, and two launch agents that run `tern daemon`, one of them at login (bundle listing, plists). No frameworks are bundled; only system libraries are linked (`libs`). Signed with a Developer ID, hardened runtime, notarized (`sig`). Minimum macOS 13.0 (`Info.plist`). Its browser engine is downloaded later and is not in the bundle (`str`). |
| 4. Desktop shell and UI | Native, with its own GPU-drawn interface: `wgpu` on Metal, its own element tree and stylesheets (`str`, `libs`). No Electron, Tauri or Chromium. The binary also has a mode that serves a web client (`str`). Phone and tablet builds are named in the release notes; they are not in this artifact. |
| 5. Process model and IPC | The main app, a session daemon started by launchd, the tray helper and window processes, joined by Unix sockets (`str`, plists). Child processes: `omp`, `git`, and ACP adapters over stdio (`str`). Remote access uses its own protocol over QUIC (`iroh`) with a relay (`str`). |
| 6. Storage | Plain files: `settings.json`, `state.json`, `layout.json`, `plugin.toml`, and Markdown memory for its built-in assistant (`str`). The bundled SQLite serves a data viewer for SQLite, Parquet and CSV files (`str`). Conversations belong to the agent it runs (omp or an ACP agent). Vectors or embeddings: not found (searched `embedding`, `lancedb`, `fastembed`, `onnx`, `tantivy`). |
| 7. Model access | None of its own. No vendor SDK and no model provider host is in the binary (searched `api.openai`, `chatgpt.com`, `anthropic.com`, `googleapis`, `openrouter.ai`). The embedded release notes say its AI features need omp installed (`notes`). |
| 8. Agent loop | No loop of its own was seen. The default agent is `omp`, started as a child with `--mode rpc` and read as JSON lines (`str`). Other agents run over ACP through pinned adapters: `claude-agent-acp` 0.88.0, `codex-acp` 2.1.1, and the Copilot CLI's own `--acp` mode (`str`). A built-in assistant is scripted in Luau; that it reaches models through omp is inferred from strings, not from code paths. |
| 9. Extension protocols | ACP client, own code: JSON-RPC method names such as `session/new` and `session/prompt` are in the binary and no ACP library name was found (`str`). MCP: it passes the user's configured MCP servers to agent sessions; no MCP server mode was found (`str`, `notes`). Plugins: a `plugin.toml` manifest with Luau scripts (`str`). `SKILL.md`: found only as a file-icon name, not as a skills format. |
| 10. Sandbox and isolation | The app itself is not sandboxed: no app-sandbox entitlement; hardened runtime with JIT allowed (`sig`). Agent tool calls go through permission prompts (`notes`). Remote machines are reached through an E2B-compatible API (`str`). |
| 11. Browser and computer control | Its own browser panes on a WPE WebKit engine, falling back to the system's WebKit (`str`, `libs`). Screen and input control: `ScreenCaptureKit` and `CoreGraphics` are linked and the Apple Events entitlement is present (`libs`, `sig`). No Playwright or CDP driver was found. |
| 12. Messaging channels | None found (searched Telegram, Slack, Discord, WhatsApp, iMessage, Matrix). Mobile push goes through a vendor gateway (`str`). |
| 13. Scheduling | Scheduled tasks for the built-in assistant, with run history (`str`, `notes`); a launchd login agent (plist). No cron library was found. |
| 14. Voice | Realtime voice for the built-in assistant, through omp's sign-in (`str`). Microphone and speech-recognition use are declared (`Info.plist`). Local speech model: not found (searched `whisper`, `cpal`, `opus`). |
| 15. Secrets | The system keychain, with owner-only files as the fallback (`str`; `Security.framework` in `libs`). Sign-in is OAuth with the vendor (`str`). |
| 16. Packaging and updates | Its own updater: a vendor feed, an hourly check, staged patches and a SHA-256 check of the result (`str`, `notes`). No Sparkle (searched `Sparkle`, `SUFeedURL`). |
| 17. Tests and quality | Not visible in a shipped build. |
| 18. Licence | No licence file in the bundle. The binary carries font licences (SIL OFL) and one MIT notice (`str`). Tern's own licence is not stated in the artifact. |

## Grok Bot (`com.anysphere.sand`, 0.78.5, `/Applications/Grok Bot.app`)

REA's full analysis stopped at its 300-second limit on the largest main-process file. These rows rest on the ASAR file list, REA's analysis of five files, and text searches of nine files taken out of the ASAR.

| Row | Technology (with evidence) |
|---|---|
| 1. Languages | Mostly JavaScript: `app.asar` is 52.7 MB and lists 900 files, of them 644 `.js`, 50 `.cjs` and 1 `.mjs` (ASAR header). Native parts sit beside it: 9 Node addons, a Rust helper that signs WebAuthn requests, a Swift helper app for computer control, and a tree-sitter WebAssembly file (`libs`, `str`). |
| 2. Runtime and build | Electron 42.11.16 on Chromium 148 (`str` in the Electron framework). The Node version was not established. A pnpm workspace: `package.json` uses `workspace:*` and `catalog:` versions (`asar`). The bundlers are not named in the artifact. No source maps ship. |
| 3. What ships | `Grok Bot.app`: the Electron framework (273 MB), four Electron helper apps, the Squirrel update frameworks, `app.asar`, 8.8 MB of unpacked native files, and a background `Grok Bot Computer Use.app` helper (bundle listing). No agent program, ripgrep or model file is bundled. Signed by Anysphere, hardened runtime (`sig`); the copyright line names SpaceXAI (`Info.plist`). Minimum macOS 12.0. |
| 4. Desktop shell and UI | Electron with React. `package.json` pins React through the workspace catalog, so its version is not in the artifact. UI libraries named there: Base UI, StyleX, TanStack Query, TipTap, Lingui (`asar`). |
| 5. Process model and IPC | Electron's main, renderer and helper processes, plus two utility processes forked from main: an agent coordinator and a daemon that runs local tools. A worker thread reads the Messages database. IPC is Electron's `ipcMain` and message ports (`asar`). How the app talks to the computer-control helper was not established. |
| 6. Storage | JSON files for settings, secrets, tool approvals and MCP sign-ins, and a JSONL outbox (`asar`). SQLite appears only as `node:sqlite`, used to read the Messages database. Conversations are saved through the vendor's server; a local conversation file format was not found. Vectors or embeddings: not found. |
| 7. Model access | No vendor SDK and no model provider host (searched `api.openai`, `openai.com`, `anthropic.com`). Model calls go to the vendor's own backend, on a Cursor domain, as Connect-RPC with protobuf messages: `@connectrpc/connect` and `@bufbuild/protobuf` 1.10.1 (`asar`). The protocol definitions list model vendors by name (Anthropic, OpenAI, Google, xAI and others), so the model is chosen on the server. Realtime voice connects to xAI's API (`asar`). |
| 8. Agent loop | No local loop was found. The service definitions in the bundle describe a remote machine per user that is created, hibernated and told when a turn ends, and the local daemon offers tools to it: shell, computer control, Messages, credentials (`asar`). Read together, the loop runs on the vendor's machine and the desktop supplies local tools. That is an inference from names, not from code paths. It does not drive other agents; Claude Code and Codex appear only as sources to import settings, skills and history from. |
| 9. Extension protocols | MCP client: the method names `tools/list` and `tools/call` and the protocol date `2025-06-18` are in the daemon; no MCP library name survives bundling, so the library is unknown (`asar`). MCP servers sign in with OAuth. ACP: not found (searched `agent-client-protocol`, `AgentClientProtocol`). Skills are `SKILL.md` folders. A plugin package and a list of hosted connectors are also present (`asar`). |
| 10. Sandbox and isolation | Electron fuses: run-as-Node off, Node inspect arguments off, ASAR integrity validation on, load only from the ASAR on (`fuses`). The app has no app-sandbox entitlement; JIT, Apple Events, microphone and camera are allowed (`sig`). The shell tool has a policy with three levels (workspace read-write, workspace read-only, none) and a network policy (`asar`). The program that would enforce it is not in the bundle (searched `sandbox-exec`, `seatbelt`, `landlock`, `bwrap`). |
| 11. Browser and computer control | The Swift helper links `ScreenCaptureKit` and uses Accessibility attributes; addons capture windows and read text with the Vision framework (`libs`, `str`). A remote screen is shown over VNC (`asar`). Browser: Playwright is named by a feature flag and a workspace package, and no Playwright package is in the ASAR. |
| 12. Messaging channels | Messages (reads the local database, has a send tool), Slack, Microsoft Teams, Gmail, an email inbox and phone calls, all seen as tool or connector names (`asar`). Which of them run on the desktop and which on the server was not established. |
| 13. Scheduling | Automations with cron and webhook triggers, and workflows (`asar`). No launch agent is in the bundle. Where the schedule is kept was not established. |
| 14. Voice | Realtime voice over WebSocket to xAI's API; the microphone is opened with the web `getUserMedia` call (`asar`). No speech model is bundled. |
| 15. Secrets | Electron's `safeStorage`, which on macOS takes its key from the Keychain, with a check for when encryption is unavailable (`asar`). The cookie-encryption fuse is on (`fuses`). 1Password is reached through a small launcher helper (`asar`, bundle listing). |
| 16. Packaging and updates | Squirrel.Mac: the Squirrel, Mantle and ReactiveObjC frameworks are bundled, and the code calls `setFeedURL` (bundle listing, `asar`). The feed is the vendor's. |
| 17. Tests and quality | Not visible in a shipped build. |
| 18. Licence | No licence or notice file anywhere in the app, including none for Electron and Chromium (`find`). `package.json` is marked private (`asar`). Grok Bot's own licence is not stated in the artifact. |

## Muse (Meta, 1.4.4, macOS arm64 build)

Not installed on the machine used. The program was downloaded from the address pinned in `nightly-labs/openbot` (`native-runtime.lock.json:1774`), its SHA-256 matched that pin, and it was inspected without ever being run.

| Row | Technology (with evidence) |
|---|---|
| 1. Languages | One Mach-O arm64 file of 352,745,840 bytes. Mostly Rust, with llama.cpp and ggml (C++) compiled in, including a Metal shader library, and a small Swift and Objective-C part (`str`, `otool -l`). No JavaScript bundle: no Bun or Node payload. REA's byte-entropy inspection found no packed blob. |
| 2. Runtime and build | A native Rust program, linked with LLD 21 (`otool -l`). It embeds the V8 JavaScript engine (a `rusty_v8` build) for code cells and workflow scripts (`str`). Also inside: the mimalloc allocator, SQLite, Oniguruma, zstd (`str`). No embedded crate list was read: REA's `inspect-rust-binary` refused the file as larger than its 256 MiB limit. |
| 3. What ships | A single file, no app bundle. Signed with Meta's Developer ID, hardened runtime; entitlements allow JIT and microphone input (`sig`). Minimum macOS 12.0. 29 skills are embedded as `SKILL.md` text (`str`). Model weights are not inside. |
| 4. Desktop shell and UI | A terminal program: `ratatui` with `crossterm`, and `portable_pty` for terminals inside it (`str`). No window. |
| 5. Process model and IPC | One program with subcommands, among them `exec` (one prompt, headless), `serve`, `resume`, `export`, `transcribe` and `mcp login` (`str`). `muse serve` hosts sessions and speaks JSON-RPC over stdio or a Unix socket (`str`). Child processes: a shell, `sandbox-exec` or `bwrap`, MCP servers over stdio, subagents (`str`). The llama.cpp HTTP server is compiled in for local models. No fixed TCP port was found. |
| 6. Storage | Conversations are `session.jsonl` files, one folder per session, under the XDG data directory. Settings are `settings.json`, `auth.json` and `trust.json` under the XDG config directory (`str`). SQLite is bundled and one database file name appears (`str`). Memory tools with personal and project scopes (`str`). Vector database: not found (searched `tantivy`, `lancedb`, `faiss`, `hnsw`); an embedding model name appears, its use is not confirmed. |
| 7. Model access | Its own HTTP client: `reqwest` with `rustls`, and `tokio-tungstenite` for WebSocket (`str`). No vendor SDK. The default base address is `https://api.meta.ai/v1`, with an API key or a device sign-in (`str`). A local model runs in the embedded llama.cpp; its weights are downloaded separately. The words `openai`, `anthropic` and `openrouter` appear as option names without hosts; whether they are working providers was not checked. |
| 8. Agent loop | Its own, in Rust (`str`: an `agent` crate and its tools). Tools named in the binary: read, edit and patch files, shell, web fetch and search, plan, goals, cron, subagents, workflows, code cells, computer use. It has compaction, rewind, hooks and a reviewer model for approvals (`str`). It does not drive other agents over a protocol; it reads their settings and past sessions (`.claude`, `.codex`) and the instruction files `AGENTS.md` and `CLAUDE.md` (`str`). |
| 9. Extension protocols | MCP client through the `rmcp` library, over stdio or streamable HTTP, with OAuth (`str`). MCP server mode: not found. ACP: not found (searched `Agent Client Protocol`, `agentclientprotocol`, `--acp`). Its own session protocol is JSON-RPC, and the program can export that protocol's schema (`str`). Plugins: its own manifest, and it also reads Claude and Codex plugin manifests. Skills are `SKILL.md` folders. Hooks use Claude Code's event names (`str`). |
| 10. Sandbox and isolation | `sandbox-exec` on macOS, bubblewrap on Linux, and separate Windows sandbox code (`str`). Network access from the sandbox defaults to a local proxy; permission profiles set paths and network targets (`str`). No Landlock or seccomp strings were found. |
| 11. Browser and computer control | Computer control on macOS through the Accessibility API (`AXUIElement`), synthetic input events (`CGEvent`) and `ScreenCaptureKit` (imports in `nm -u`, `libs`). No CDP, Playwright or Puppeteer driver was found; it has web fetch and web search tools (`str`). |
| 12. Messaging channels | None (searched Slack, Telegram, Discord, WhatsApp). Sessions can send messages to each other (`str`). |
| 13. Scheduling | In-session `cron_create`, `cron_list` and `cron_delete` tools, reminders, scheduled skills and workflows (`str`). No launchd or crontab strings; whether jobs outlive the process was not checked. |
| 14. Voice | Speech to text: a `transcribe` command and hold-to-talk in the terminal UI, sent to a remote recognition service over WebSocket; the microphone is read through AVFoundation (`str`, `libs`, `sig`). Speech out: not found. |
| 15. Secrets | `auth.json` and a credential store whose session record names a keychain fallback (`str`). Which store is the default was not established. |
| 16. Packaging and updates | One signed program. An updater was not found by string search. |
| 17. Tests and quality | Not visible in a shipped build. |
| 18. Licence | Proprietary. Third-party notices are inside the binary: Apache-2.0, MIT, BSD and Unicode texts (`str`). |

## Notes

- **Tern is a workspace for other agents, not an agent.** It runs omp by default and Claude Code, Codex and Copilot over ACP. It is made by omp's author and is a different stack from omp: one Rust program with a GPU-drawn interface, where omp is TypeScript on Bun with a Rust addon ([01](01-pi-and-omp.md)).
- **Grok Bot is built from Cursor's code.** The signer is Anysphere, the bundle identifier and workspace package names carry that name, it reads `.cursor` folders, and its backend is on a Cursor domain; the brand, copyright and voice service are xAI's. No pi or omp package name was found in it.
- **Muse is an agent engine in one Rust program.** `nightly-labs/openbot` drives it through its `serve` mode ([03](03-nanobot-and-the-openbots.md), row 8). No npm package name was found inside it.

Not checked: nothing was disassembled, so every link between a string and a behaviour is an inference. Most library versions are unknown. Grok Bot's renderer files, its Swift helper and its addons were not read beyond linked libraries and strings. Tern's phone, tablet and web builds, the engines Tern downloads later, and all three vendors' servers are outside these artifacts.
