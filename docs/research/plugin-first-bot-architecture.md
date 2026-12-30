# Plugin-First Architecture for a Personal Bot App ("Simple First, Install Later")

Primary-source architectural research evaluating the best plugin-first architecture for a macOS/Rust personal bot app, measured directly against Bate's codebase (`d41sys/bate` at `2dc7efa`) and the 22-feature inventory in `personal-agent-feature-review.md` (`BR-1..5`, `PR-1..4`, `SA-1..3`, `OB-1..2`, `CH-1..3`, `EC-1..3`, `SY-1..2`).

Every claim below cites either an exact repository `path:line` or an official first-party specification/documentation URL.

---

## 1. Executive Recommendation

**Winner: Tiny Trust Kernel + 3-Tier Plugin Model (Generalized ADR-0001 Out-of-Process Protocol Plugins + Declarative Packs + ACP/MCP Ecosystem Bridges).**

A personal bot app that stays **simple on day 1** (one small native Mac app, one chat window, safe defaults, zero background bloat) and **installs power features later** (browser automation, messaging channels, Apple apps, reverse engineering, encrypted sync, always-on home nodes) must split along **trust boundaries, not feature categories**:

1. **Keep the Trust Kernel tiny, native, and always-on (`appd` + `agentcore` + `weft` window):** Only the code that owns *identity, permissions, approval authority, Keychain custody, sandbox/egress enforcement, conversation/memory ledger, scheduling clock, and token budgets* lives in the core binary.
2. **Deliver everything else across three progressively capable plugin tiers:**
   - **Tier 0 — Declarative Packs (Zero Code, Zero Processes):** Markdown/JSON bundles for **Roles**, `SKILL.md` **Skills**, **Routine Recipes**, and **Site Playbooks** (`EC-2`, `EC-3`, `PR-3`). Zero attack surface, zero startup cost, instant install.
   - **Tier 1 — Sandboxed Out-of-Process Capability Plugins (Generalized ADR-0001 Workplaces over Unix-socket/stdio MCP + Bate Extensions):** Separate programs launched on demand by `appd` under macOS `sandbox-exec` (`appd/src/limit.rs:29-87`) and the per-process HTTP `egress` proxy (`appd/src/egress.rs:1-97`), pinned by SHA-256 (`appd/src/workplaces.rs:45-89`). Covers **Browser**, **Channels** (Telegram/Discord/iMessage/Slack), **Apple/Helper**, **Domain Workplaces** (Ghidra, Coding, Research), **Sync**, and **Always-On Node Relay**.
   - **Tier 2 — External Agent Engines & Outbound MCP Sidecar (`ACP` + `bate mcp`):** Installed coding agents (Claude Code, Codex, Antigravity) plugged in via ACP (`agentcore/src/acp.rs:226`) or calling *into* Bate's trust kernel via an opt-in local MCP server (`bate mcp --bot <id>`, `EC-1`, generalizing `appd/src/mcp_bridge.rs:1-120`), plus user-configured third-party MCP servers.

### Why This Architecture Wins on macOS/Rust

- **Preserves macOS Hardened Runtime + Library Validation:** Bate signs every binary with `--options runtime` (`window/bundle.sh:55,87-92`) and omits `com.apple.security.cs.disable-library-validation`. Apple's Hardened Runtime documentation states that Library Validation blocks loading any `.dylib` or framework not signed by Apple or the same Developer ID Team ID, and disabling it weakens code-injection protection and triggers extra Gatekeeper checks ([Apple Developer: Hardened Runtime](https://developer.apple.com/documentation/security/hardened-runtime); [Disable Library Validation Entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.disable-library-validation)). Out-of-process plugins keep Library Validation strictly enabled and keep third-party code outside `appd`'s Keychain ACL identity ([Apple Developer: Keychain Services](https://developer.apple.com/documentation/security/keychain-services); `appd/src/keychain.rs:1-17`).
- **Matches Bate's Native GPU Window (ADR-0003):** Bate decided that *"the window is drawn by Bate's own Rust code on the GPU (`weft`), in one process, with no web view"* so that *"a text a model wrote can no longer run as code in the window: there is no script engine in it"* (`docs/adr/0003-the-window-draws-itself.md:7,13`). Structured, schema-bounded MCP data Surfaces (`appd/src/surfaces.rs:1-39`) render natively in `weft` with zero embedded JS runtime—whereas in-process JS plugins (Obsidian/Electron/OpenClaw) or HTML-only MCP Apps iframes (`io.modelcontextprotocol/ui`) reintroduce a webview/script engine into the trusted window.
- **Handles Real-World Personal-Agent Workloads That WASM Cannot:** Personal bot plugins need to drive Chrome over `--remote-debugging-pipe` (`appd/src/browser.rs:1-5`), talk to macOS Accessibility / `chat.db` via a TCC-isolated helper (`appd/src/desktop.rs:1-4`, `appd/src/apple.rs:52-60`), spawn heavy third-party runtimes like Ghidra + JDK 21 (`docs/workplaces.md:152-154`), or wrap native messaging libraries (WhatsApp/Signal/iMessage). WASI 0.2 / WebAssembly Component Model sandboxes pure compute and HTTP well, but cannot spawn native OS subprocesses, hold macOS TCC entitlements, or avoid heavy `wasi:io` / WIT churn ([Bytecode Alliance Component Model](https://component-model.bytecodealliance.org/); [WASI 0.2 → 0.3 async redesign](https://wasi.dev/)).
- **Zero-Cost Day-1 Simplicity:** A fresh install of Bate runs *only* the Trust Kernel (`Bate.app`: `weft` window + `appd` + `agentcore`) plus Tier-0 Starter Roles. Zero Chrome processes, zero channel pollers, zero helper daemons, zero Docker containers, and zero extra dependencies run until the user turns on a plugin.

```mermaid
flowchart TB
    subgraph UI["Native Window (weft GPU, ADR-0003) + Paired Devices (LAN/Tailscale)"]
        Chat["Conversations & Rooms"]
        Cards["Approval Cards & Actionable Brief Cards"]
        Surf["Native Data Surfaces (table, tree, code, card, frame)"]
    end

    subgraph Kernel["Tiny Trust Kernel (appd + agentcore — Hardened Runtime, Library Validation ON)"]
        Auth["Permission Policy + Hard-Stops (SA-1)"]
        Vault["Keychain Custody + Scoped Secret Handles (BR-1)"]
        Ledger["SQLite Store + JSONL Transcripts + Markdown Memory"]
        Clock["Scheduler + Precheck + Watch + Event Bus"]
        Sandbox["OS Sandbox (sandbox-exec) + HTTP Egress Proxy + SHA-256 Catalog"]
    end

    subgraph T0["Tier 0: Declarative Packs (zero code)"]
        Packs["Roles · SKILL.md · Routine Recipes · Site Playbooks"]
    end

    subgraph T1["Tier 1: Sandboxed Capability Plugins (Unix-socket / stdio MCP + Bate Events)"]
        PBrowser["Browser Plugin (Chrome CDP, Sub-Profiles, Screencast)"]
        PChan["Channel Plugins (Telegram, Discord, iMessage, Slack)"]
        PApple["Apple & Desktop Helper Plugin (TCC-isolated)"]
        PWork["Domain Workplaces (Ghidra, Code, Research)"]
        PSync["Continuity Plugins (BYO E2E Sync, Remote Node)"]
    end

    subgraph T2["Tier 2: External Ecosystem"]
        ACP["Installed Engines via ACP (Claude Code, Codex)"]
        Sidecar["Outbound Sidecar: bate mcp --bot <id> (EC-1)"]
        ExtMCP["Third-Party MCP Connectors"]
    end

    UI <-->|"Unix socket / HTTPS"| Kernel
    T0 -.->|"Read-only files"| Kernel
    Kernel <-->|"sandbox-exec + egress proxy + MCP/JSON-RPC"| T1
    Kernel <-->|"ACP stdio / Loopback MCP Bridge"| T2
```

---

## 2. Comparison of 5 Candidate Architectures

### Comparison Matrix

| Dimension | 1. Monolithic Core + Feature Flags | 2. In-Process Script / Dynamic Plugins | 3. WASM Component Model Plugins | 4. Pure Out-of-Process Microkernel + Protocol Plugins | 5. **Recommended Hybrid: Tiny Trust Kernel + 3-Tier Model** |
|---|---|---|---|---|---|
| **Reference Examples** | Bate `appd` today (`appd/src/*.rs`); ZeroClaw Cargo features (`04-zeroclaw-picoclaw-nanoclaw.md:19,79`) | Pi `jiti` TS extensions (`01-pi-and-omp.md:16`); OpenClaw `extensions/*` (`02-openclaw-and-hermes.md:16`); Obsidian community plugins; QuickJS | ZeroClaw `wasmtime` 48 + WIT (`04-zeroclaw-picoclaw-nanoclaw.md:16`); Zed `wasm32-wasip2` + `wit-bindgen` ([Zed Blog](https://zed.dev/blog/zed-decoded-extensions)) | VS Code Extension Host ([VS Code Docs](https://code.visualstudio.com/api/advanced-topics/extension-host)); Bate ADR-0001 Workplaces (`docs/adr/0001-workplaces-are-separate-programs.md`) | Bate Trust Kernel + Tier-0 Packs + Tier-1 Generalized Workplaces + Tier-2 ACP/`bate mcp` |
| **Day-1 Startup & Install Simplicity** | **Medium-Poor.** Every user downloads/carries all code & transitive deps (`appd` is 31,113 LOC; ZeroClaw needs feature-flagged builds). | **High for JS hosts, Poor for Rust.** Requires embedding Node/Bun/V8 or QuickJS in a native Rust app; bloats RAM & binary. | **High.** Tiny `.wasm` artifacts, fast `wasmtime` startup, no runtime prerequisites for users. | **High**, if plugins install on demand from SHA-256 catalog; slight process-spawn overhead when a plugin activates. | **Highest.** Day 1 ships only core binary + Tier-0 Markdown packs; Tier-1 plugins download/start only when enabled. |
| **Security & macOS Notarization** | **High** (single Team ID, Library Validation ON), but huge blast radius inside `appd` (browser/channels share `appd`'s Keychain identity). | **Poor.** Native `.dylib` forces `disable-library-validation` ([Apple Docs](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.disable-library-validation)). JS plugins inherit full host permissions ([Obsidian Plugin Security](https://help.obsidian.md/plugin-security)); violates ADR-0003 no-script-in-window. | **Very High** for pure logic (memory-safe linear sandbox, capability-based WASI, Library Validation stays ON). **Breaks down** when plugins must spawn Chrome, AppleScript, or native binaries. | **Very High.** Keeps Library Validation ON, isolates plugin from `appd` memory & Keychain ACLs, enforces macOS `sandbox-exec` + `egress` proxy per plugin process (`appd/src/limit.rs:29-87`). | **Very High.** Combines Tier-0 zero-code safety with Tier-1 OS-enforced process/network/Keychain isolation and Tier-2 mediated loopback MCP (`appd/src/mcp_bridge.rs:1-5`). |
| **Language & Runtime Freedom** | **None.** Rust only, inside this repository (`docs/adr/0001-workplaces-are-separate-programs.md:11`). | **Single language** (TS/JS in Pi/OpenClaw/Obsidian, or C-ABI for dylibs—Rust has no stable ABI). | **Moderate.** Rust works great (`wasm32-wasip2`); Python/JS/Go require heavy component toolchains (`componentize-py`, `jco`) and lack native OS bindings. | **Full.** Any language that speaks JSON-RPC/MCP over Unix socket or stdio (Rust, Python, Swift, Go, Node, Java/Ghidra). | **Full.** Non-programmers author Tier-0 Markdown; power plugins use any language in Tier-1; existing agents plug into Tier-2. |
| **UI Extensibility (with ADR-0003 `weft`)** | **Full** native Rust UI, but tightly coupled—every feature adds custom screens to `window`/`native`. | **Full DOM** in Electron/WebView apps, **impossible** cleanly in ADR-0003 `weft` native GPU window without re-embedding a webview. | **Constrained.** Must expose every UI primitive through rigid WIT interfaces (`wit-bindgen`), hard to evolve without breaking ABI. | **Clean & Safe.** Plugin serves schema-bounded MCP data Surfaces (`table`, `tree`, `code`, `card`, `frame`) drawn natively by `weft`; optional web fallback for LAN Devices. | **Best Fit for `weft`.** Native structured Surfaces + Actionable Brief/Approval Cards for 95% of UI; zero untrusted code in `weft`; optional sandboxed webview only for paired-device browser clients. |
| **State Sharing (Multi-Bot & Human)** | **Trivial** in-process, but encourages God-object coupling (`appd/src/core.rs` is 11,021 LOC). | **Trivial** in-process, but no fault isolation (one leaky plugin crashes or stalls the host). | **Moderate.** Linear memory is isolated; sharing large blobs or live streams across WIT copies data via Canonical ABI lifting/lowering. | **Excellent.** One plugin process per scope (`app` / `project` / `bot`) shares live state across all bots and the human (`docs/adr/0001-workplaces-are-separate-programs.md:13,17`). | **Excellent.** Core owns canonical durable state (SQLite/JSONL/Memory); plugins own ephemeral/domain state in scoped `plugin-data/<scope>/` dirs. |
| **Maintenance Burden** | **High & Growing.** Every new channel/tool/workflow bloats `core.rs`, `store.rs`, and `proto`. | **High.** Maintaining a stable internal JS API surface + security reviews across hundreds of extensions (OpenClaw has ~190 `extensions/*` across 65,792 files, `02-openclaw-and-hermes.md:16`, `technology/README.md:15`). | **High.** Embedding `wasmtime` adds major Rust compile/binary weight, WIT versioning churn (WASI 0.2 → 0.3), and still requires an *out-of-process* escape hatch for Chrome/Ghidra/TCC. | **Medium.** Requires designing 4–5 clean protocol primitives (scopes, events, surfaces, secret handles, multimodal MCP), then core maintenance flattens. | **Lowest Long-Term.** Reuses ~90% of Bate's existing Workplace + Surface + Sandbox + MCP Bridge code; shrinks `core.rs` incrementally via strangler-fig extraction. |

### Deep-Dive Notes on the Rejected Candidates

1. **Why Monolithic Core + Feature Flags Fails "Simple First, Install Later":**
   Compile-time Cargo feature flags (like ZeroClaw's `Cargo.toml:~341-387` channel flags, `04-zeroclaw-picoclaw-nanoclaw.md:19,79`) help developers build custom binaries, not end users installing a signed macOS `.app` bundle. Every optional feature compiled into `Bate.app` either bloats the universal binary and expands `appd`'s privileged Keychain attack surface, or forces users to build from source. Worse, as Bate's own codebase demonstrates, keeping Browser, Channels, Apple apps, Desktop, and LAN inside `appd` produces an 11,021-line `core.rs` orchestrator where every new feature touches `Msg`, `Core`, `store.rs`, and `proto`.

2. **Why In-Process Script / Dynamic Plugins Fail macOS Security & ADR-0003:**
   - **Native `.dylib` plugins:** Rust has no stable ABI (`docs/adr/0001-workplaces-are-separate-programs.md:12`), and loading third-party `.dylib`s under macOS Hardened Runtime requires `com.apple.security.cs.disable-library-validation` ([Apple Docs](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.disable-library-validation)), weakening Bate's anti-injection guarantee (`window/bundle.sh:52-55`) and handing third-party code `appd`'s own Keychain identity.
   - **In-process JS/TS plugins (Pi `jiti`, OpenClaw, Obsidian):** Obsidian explicitly warns in its official security documentation that *"due to technical limitations, Obsidian cannot reliably restrict plugins to specific permissions or access levels"* and plugins inherit full OS file/network/exec access ([Obsidian Help: Plugin security](https://help.obsidian.md/plugin-security)). Pi likewise states *"Pi does not include a built-in permission system"* (`01-pi-and-omp.md:17`). Embedding QuickJS or Node inside `appd`/`weft` would add a script runtime just after ADR-0003 eliminated the webview specifically to keep untrusted model/plugin code out of the window (`docs/adr/0003-the-window-draws-itself.md:11-13`).

3. **Why WASM Component Model (`wasmtime` + WIT) Is the Wrong Primary Boundary for Bate:**
   Zed's `wasm32-wasip2` + `wit-bindgen` architecture ([Zed Blog: Life of a Zed Extension](https://zed.dev/blog/zed-decoded-extensions); [Zed Developing Extensions](https://zed.dev/docs/extensions/developing-extensions)) and ZeroClaw's `wasmtime` 48 plugin host (`04-zeroclaw-picoclaw-nanoclaw.md:16`) excel when plugins are lightweight, cross-platform glue (language-server launchers, slash-command formatters, pure HTTP webhooks). However:
   - **Personal-bot plugins are OS-heavy, not pure compute:** Chrome CDP over pipes, macOS Accessibility/Full Disk Access (`Bate Helper.app`), AppleScript, Ghidra/JDK 21, and native messaging bridges (iMessage `chat.db`, Signal, WhatsApp) *must* run as native OS processes anyway. Adding `wasmtime` would force Bate to maintain *two* plugin hosts (WASM + out-of-process Workplaces) plus heavy `wasmtime` binary/dependency overhead.
   - **WASI 0.2 I/O & WIT rigidity:** WASI 0.2's `wasi:io` pollable-stream design lacked native async/streaming across components (requiring a full redesign in WASI 0.3, [WASI Component Model / Async](https://component-model.bytecodealliance.org/)), and WIT requires strict monomorphic interface versioning for every host capability. JSON-RPC 2.0 / MCP over Unix sockets evolves additively with zero guest recompilation.
   - *Note:* If Bate ever wants ultra-lightweight pure-compute filters later, a single Tier-1 plugin could host `wasmtime` without burdening the Core Kernel.

4. **Why Pure Out-of-Process Protocol Plugins Alone Need the 3-Tier Refinement:**
   VS Code's Extension Host proved that out-of-process IPC isolation keeps the host fast, stable, and decoupled from UI rendering ([VS Code Extension Host Guide](https://code.visualstudio.com/api/advanced-topics/extension-host)). However, forcing *everything* to be a running process is overkill for simple prompt personas, workflows, or site playbooks (hence **Tier 0** zero-code Markdown/JSON packs), and fails to capture the growing ecosystem of standalone terminal agents like Claude Code and Codex (hence **Tier 2** ACP + outbound `bate mcp`). Meanwhile, adopting **MCP Apps (`SEP-1865`, `io.modelcontextprotocol/ui`)** verbatim would require rendering `text/html;profile=mcp-app` inside sandboxed iframes over `postMessage` ([MCP Specification](https://modelcontextprotocol.io); [SEP-1865 / MCP Apps](https://github.com/modelcontextprotocol/ext-apps)), which conflicts with ADR-0003's webview-free `weft` desktop window. Bate's structured data Surfaces (`application/vnd.bate.*+json`) are strictly superior for a native Rust UI, while `SEP-1865` can remain an optional fallback strictly for browser-based paired Devices if ever needed.

---

## 3. Bate Reality Check: The Current Paradox

### Quantifying `appd` Today (at `2dc7efa`)

Direct line counts across `appd/src/*.rs` reveal **31,113 lines of Rust across 42 files** (more than double the 15,747 combined `agentcore + appd` lines recorded at `78f8217` in `docs/research/technology/06-bate.md:27`):

| Layer in `appd/src/` | Files & Exact Line Counts | Share of `appd` | Architectural Role |
|---|---|---|---|
| **Monolithic Orchestrator & Store** | `core.rs` (11,021), `store.rs` (3,894) | **14,915 LOC (47.9%)** | Mixes core trust/ledger logic with direct dispatch, state, and retry loops for browser, channels, Apple apps, desktop, LAN, and routines |
| **Hardcoded Feature Modules (Should Be Tier-1 Plugins)** | `browser.rs` (1,381), `lan.rs` (1,236), `channels.rs` (1,033), `push.rs` (477), `desktop.rs` (357), `apple.rs` (288) | **4,772 LOC (15.3%)** | Compiled directly into `appd` and wired into `Core` via bespoke `Msg` variants (`core.rs:155-194`), bespoke `Core` fields (`core.rs:865-882`), and bespoke handlers (`core.rs:6068-6290, 7426-7545`) |
| **Existing Plugin Host Infrastructure (Already Built!)** | `workplaces.rs` (855), `catalog.rs` (587), `mcp_bridge.rs` (575), `surfaces.rs` (548), `egress.rs` (445), `limit.rs` (271), `proxy.rs` (260), `project_server.rs` (177) | **3,718 LOC (11.9%)** | **Already implements** SHA-256-pinned catalog install, staging & archive validation, disk-change fingerprinting, `sandbox-exec` + HTTP egress proxy, Unix-socket MCP lifecycle, native Surfaces, and authenticated loopback MCP bridging |
| **Core Kernel Infrastructure** | `botfile.rs` (728), `schedule.rs` (591), `changes.rs` (465), `chatgpt.rs` (448), `skills.rs` (419), `oauth.rs` (415), `update.rs` (412), `keychain.rs` (394), `report.rs` (372), `login_item.rs` (362), `sys.rs` (356), `adapters.rs` (331), `launch.rs` (302), `hooks.rs` (246), `roles.rs` (229), `memory.rs` (213), `attach.rs` (198), `undo.rs` (178), `log.rs` (168), `login_path.rs` (146), `gate.rs` (146), `main.rs` (144), `precheck.rs` (133), `clients.rs` (120), `download.rs` (79), `tokens.rs` (67), `paths.rs` (46) | **7,708 LOC (24.8%)** | Trust kernel, Keychain custody, OAuth/model auth, Ed25519 self-updates, routines/prechecks/hooks, skills/roles, undo/changes, Unix-socket daemon |

### The Paradox

**Bate already invented the right plugin host** in ADR-0001 (`docs/adr/0001-workplaces-are-separate-programs.md`) and built it cleanly in `workplaces.rs`, `project_server.rs`, `surfaces.rs`, `limit.rs`, `egress.rs`, `proxy.rs`, and `catalog.rs`:
- Out-of-process execution over a private Unix socket (`BATE_MCP_SOCKET`, `appd/src/project_server.rs:114-128`).
- OS-enforced filesystem, Mach-lookup, Apple-event, and socket isolation via macOS `sandbox-exec` (`appd/src/limit.rs:29-87`).
- OS-enforced per-plugin host allowlists via a local HTTP `CONNECT` egress proxy (`appd/src/egress.rs:1-97`, `appd/src/core.rs:4703-4718`).
- Supply-chain integrity via SHA-256-pinned downloads, archive traversal checks, and on-disk fingerprint verification that disables tampered plugins until re-approved (`appd/src/workplaces.rs:1-5,57-89`; `docs/workplaces.md:57-91`).
- Native GPU-renderable UI via MCP resources (`application/vnd.bate.{table,tree,code}+json`) with SSE live updates and tool-backed actions (`appd/src/surfaces.rs:19-43,470-502`).
- An authenticated loopback MCP bridge (`appd/src/mcp_bridge.rs:1-120`) that already routes external ACP tool calls through `Core`'s permissions, `Needs you` approval cards, pause/token limits, and transcript audit log (`appd/src/core.rs:6713-6800`).

**Yet almost none of Bate's personal-agent capabilities use this host.** Instead:
- `browser.rs` (1,381 LOC), `channels.rs` (1,033 LOC), `lan.rs` (1,236 LOC), `push.rs` (477 LOC), `desktop.rs` (357 LOC), and `apple.rs` (288 LOC) are all hardcoded inside `appd`.
- Even recent additions in `HEAD` (`2dc7efa`)—such as channel attachment downloads & on-device voice transcription (`appd/src/channels.rs:40-46`, `appd/src/core.rs:6197-6259`), inline Telegram/Discord approval buttons (`appd/src/core.rs:6263-6290`), browser skill recording (`appd/src/browser.rs:48-80`, `appd/src/core.rs:180-185`), and Web Push (`appd/src/push.rs:1-60`)—had to be bolted directly onto `Core`, pushing `appd/src/core.rs` past 11,000 lines.

### The 5 Exact Missing Plugin Primitives

Why couldn't `browser`, `channels`, `apple`, `page watch`, or `sync` live as ADR-0001 Workplaces today? Because Bate's Workplace host is missing exactly **five small protocol primitives**:

#### Primitive 1: App-Level & Bot-Level Plugin Scopes (Multi-Plugin Composition)
- **Current bottleneck:** `Project.workplace` is `Option<String>` (`proto/src/projects.rs:44-45`), and ADR-0002 enforces *"a project has a workplace or a connector of its own, not both"* (`docs/adr/0002-projects-and-bots-are-both-top-level.md:57`). Worse, bots outside any project—the simplest day-1 use case (`docs/adr/0002-projects-and-bots-are-both-top-level.md:64`)—cannot attach a Workplace at all.
- **What is needed:** Generalize `workplace.json` into a unified plugin manifest (`scope: "app" | "project" | "bot"`, defaulting to `"project"` for full backwards compatibility):
  - **`app`-scoped plugins** (one instance for Bate): e.g., `Bate Helper` / Apple apps, LAN/Tailscale Device gateway, E2E Sync (`SY-1`), Always-On Node Relay (`SY-2`).
  - **`bot`-scoped plugins** (multiple per bot): e.g., Browser (`BR-1..4`), Telegram/Discord/iMessage Channels (`CH-1`).
  - **`project`-scoped plugins** (one or more per project): e.g., Ghidra, Coding/LSP, Research.
  - Replace `Core.servers: HashMap<String, ProjectServer>` (`appd/src/core.rs:888`) with a single `PluginSupervisor` keyed by `(Scope, PluginName)`.

#### Primitive 2: Inbound Event / Trigger Sources & Outbound Delivery Hooks
- **Current bottleneck:** Today a Workplace program can only respond to synchronous `tools/call` requests and emit `notifications/resources/updated` for UI refresh (`appd/src/surfaces.rs:75-168`; `docs/workplaces.md:85`). It cannot push an incoming Telegram/iMessage message, an attachment, an inline button tap, a webhook, or a Page Watch change into `Core` to start/queue a bot turn—nor can `Core` push a finished Routine reply or typing indicator out to a plugin-owned Channel.
- **What is needed:** Over the same `GET /mcp` SSE stream `surfaces.rs` already maintains (`appd/src/surfaces.rs:107,137`), define two standard Bate JSON-RPC notifications/methods:
  - **Plugin → Core (`notifications/bate/event`):** Typed inbound events: `chat_message` (with attachment paths inside the plugin's staging dir), `chat_callback` (`approve:<qid>` / `deny:<qid>`), `watch_changed` (SHA-256 hash + bounded diff for `PR-2`), `browser_takeover`, `permission_missing` (macOS TCC status for `SA-2`). Core applies uniform queuing, rate limits, owner-only checks (`CH-3`), pause checks, and token budgets before dispatching to `agentcore`.
  - **Core → Plugin (standard MCP tools declared in manifest `hooks`):** e.g., `deliver_reply`, `set_typing`, `post_approval_card`—eliminating `appd/src/channels.rs` special-casing in `Core::say`, `Core::start_typing`, and `Routine.deliver_channel` (`proto/src/routines.rs:199-205`).

#### Primitive 3: Interactive Action/Brief Cards, Elicitation & Live/Streamed Surfaces
- **Current bottleneck:** `appd/src/surfaces.rs:19-21` supports only three static data MIME types (`application/vnd.bate.table+json`, `tree+json`, `code+json`), and `window/ui` has no inline chat card extensibility beyond hardcoded `Event::Question` approval cards (`appd/src/core.rs:6773-6782`).
- **What is needed:** Add three schema-bounded, plain-data Surface/Card MIME types rendered natively by `weft` (zero HTML/JS execution in the window, honoring ADR-0003):
  1. **`application/vnd.bate.brief+json` (Actionable Brief Card — `PR-1`, `PR-3`):** Structured summary + list of proposed actions (`{id, label, preview, tool, arguments, editableFields, risk}`). Clicking **Approve** or **Edit & Approve** invokes the target tool through Core's permission/audit gate; clicking **Dismiss** logs dismissal without running a model turn.
  2. **`application/vnd.bate.notice+json` (System/TCC Grant Card — `SA-2`):** Structured missing-capability prompt (e.g., Accessibility / Screen Recording / Full Disk Access) with whitelisted host actions (`open_system_settings`, `retry`)—never arbitrary shell/URL execution.
  3. **`application/vnd.bate.frame+json` (Live Streamed Frame Surface — `OB-1`):** Bounded JPEG/WebP frame updates (`width`, `height`, `cursor`, `badge`, `takeoverState`) pushed over the Unix socket/SSE stream, paired with input-forwarding tools (`pointer`, `key`, `takeover`, `hand_back`). Works identically in native `weft` and on paired Tailscale Devices.
  - Also adopt MCP **Elicitation** (`elicitation/create` Form Mode for non-secret structured user prompts; URL Mode for OAuth/credential sign-in, never Form Mode for passwords per [MCP Elicitation Spec](https://modelcontextprotocol.io/specification/2025-06-18/client/elicitation)) so plugins can ask clarifying questions mid-tool-call natively.

#### Primitive 4: Fine-Grained Permission Categories, Hard-Stops & Scoped Secret Handles
- **Current bottleneck:**
  - `proto/src/permissions.rs:17-32` hardcodes 7 enum variants (`Read`, `Write`, `Run`, `Connector`, `Desktop`, `AppleRead`, `AppleChange`), and `browser` is lumped into a single target `"browser"` under `Kind::Connector` (`agentcore/src/turn.rs:1505`). Approving `browser` with `Always` grants both reading and clicking/submitting.
  - Only `Kind::AppleChange` enforces `always_asks()` (`proto/src/permissions.rs:48-50`).
  - `appd/src/store.rs:2979-3004` scopes Secrets to `(bot, name, site)` only—no `profile` key—and `Core::secrets_of` reads raw Keychain values inside `appd` and passes them directly to `browser.rs` and `desktop.rs` (`appd/src/core.rs:7431,7467-7507`).
- **What is needed:**
  1. **Map MCP Tool Annotations to Host-Enforced Risk Tiers:** `agentcore/src/mcp.rs:46-47` already reads `annotations.readOnlyHint` (and treats it as an untrusted server claim requiring user confirmation, matching the [MCP Tools Specification](https://modelcontextprotocol.io/specification/2025-06-18/server/tools)). Extend this to read `annotations.destructiveHint` and `annotations.openWorldHint`, plus allow a plugin manifest to declare split permission categories (e.g., `browser_read` vs `browser_act`, `apple_read` vs `apple_change`) and **host-enforced immutable hard-stop predicates** (`always_asks: true` on `submit: true`, checkout/pay/delete/send actions, overriding `Always`, solving `SA-1`).
  2. **Scoped Secret Handles & Out-of-Band Secret Resolution (`BR-1`):** Extend `secrets` table to `(bot, name, site, profile?)`. Instead of giving plugins Keychain access, Core gives a plugin **opaque secret handles** (e.g., `secret://handle/<id>`) or resolves a one-time scoped secret over a narrow Core callback (`bate/resolve_secret {handle, target_origin, profile}`) *only after* Core verifies the active URL origin, profile match, and user approval—and Core continues redacting all known secret values from every plugin stdout/tool output (`appd/src/core.rs:7507`).

#### Primitive 5: Multimodal Tool Results (Image Blocks) Across MCP
- **Current bottleneck:** Although `agentcore` recently added turn-1 image attachment vision (`4c16d46`) and local image reading (`3407986`), **`agentcore/src/mcp.rs:464-475` still strips non-text MCP tool result items down to literal `"[image content]"` strings!**
- **What is needed:** Update `agentcore/src/mcp.rs:450-486` (and `proto::Event` / `appd/src/mcp_bridge.rs`) to preserve bounded `type: "image"` content blocks (e.g., capped JPEG/WebP/PNG bytes + mimeType) returned by MCP tools, and optionally store compact thumbnails in the step audit log (`OB-2`) and attach cropped target thumbnails to `Needs you` approval cards (`SA-2`). Without this 50-line fix, *no* plugin (Browser or Desktop) can deliver visual grounding (`BR-2`) over MCP.

---

## 4. Full Feature Mapping Against `personal-agent-feature-review.md`

Every single one of the **22 features** (`BR-1..5`, `PR-1..4`, `SA-1..3`, `OB-1..2`, `CH-1..3`, `EC-1..3`, `SY-1..2`) and **6 anti-patterns** from `personal-agent-feature-review.md` is mapped below, including current `HEAD` (`2dc7efa`) status.

### Summary Split

| Placement | Feature IDs | Why |
|---|---|---|
| **Core Trust Kernel** (Always present, small & auditable) | `SA-1`, `SA-3`, `PR-1` *(card renderer & approval gate)*, `PR-2` *(goal exit/silent no-op scheduler)*, `PR-3` *(Routine proposal card)*, `PR-4` *(bounded `fan_out`)*, `SA-2` *(approval card image/grant renderer)*, `OB-2` *(step thumbnail ring buffer)*, `CH-3` *(owner-only guardrail)*, `EC-3` *(Forget-by-Topic memory control)* | Enforces permissions, hard-stops, Keychain custody, token/step budgets, transcript/memory integrity, and OS focus/notification state—cannot be delegated to untrusted plugins. |
| **Tier-0 Declarative Packs** (Zero code, install/browse anytime) | `EC-2` *(Starter Roles & Recipes)*, `EC-3` *(Site Playbook templates)* | Pure Markdown/JSON (`roles/*.md`, `skills/*/SKILL.md`, Routine templates); zero process or security cost on day 1. |
| **Tier-1 Sandboxed Capability Plugins** (Out-of-process MCP + Bate Events/Surfaces) | `BR-1`, `BR-2`, `BR-3`, `BR-4`, `BR-5` *(eval harness)*, `PR-2` *(Page Watch poller)*, `OB-1` *(live Browser Surface + remote takeover)*, `CH-1` *(Telegram/Discord/iMessage/Slack channels)*, `CH-2` *(Quick Ask voice/dictation enhancer)*, `SY-1` *(BYO E2E encrypted sync)*, `SY-2` *(always-on remote node relay)* | Heavy runtime/OS/network features users should install or enable only when needed; isolated from `appd`'s Keychain & memory by `sandbox-exec` + `egress` proxy. |
| **Tier-2 Ecosystem Bridges** (ACP + Outbound MCP Sidecar) | `EC-1` *(`bate mcp --bot <id>` sidecar)* | Exposes Core + installed Tier-1 plugins to external CLIs (Claude Code, Codex, Antigravity) while keeping Bate's approval cards and audit trail authoritative. |
| **Explicitly Skip** | All 6 Anti-Patterns from Section 3 of `personal-agent-feature-review.md` | Violate Bate's local-first, transparent, sandboxed security model. |

### Complete 22-Feature Mapping Table

| ID | Feature | Placement | Tier / Kernel Boundary | Required Primitive(s) & `HEAD` (`2dc7efa`) Status |
|---|---|---|---|---|
| **`BR-1`** | Named browser sub-profiles + `(site, profile?)` Secret scoping | **Core (Secret schema) + Tier-1 Plugin (`browser`)** | Core owns `(bot, name, site, profile?)` Keychain metadata & origin/profile check (`appd/src/store.rs:2979-3004`); Browser Plugin manages Chrome profile dirs & clean-room wipe. | **Primitive 1** (`bot` scope) + **Primitive 4** (scoped secret handles). Today `browser.rs` is hardcoded in `appd` with 1 profile/bot. |
| **`BR-2`** | Model-visible browser & desktop screenshots + Set-of-Mark overlays | **Core (MCP image plumbing) + Tier-1 Plugin (`browser`, `helper`)** | Core passes bounded MCP `image` blocks to model; Browser/Helper plugins capture screenshots & render numbered SoM boxes. | **Primitive 5** (fix `agentcore/src/mcp.rs:464-475` stripping images to `"[image content]"`). `agentcore` already supports vision (`4c16d46`). |
| **`BR-3`** | Multi-tab browser primitives, event-driven waits, hover/chords, jailed uploads/downloads | **Tier-1 Plugin (`browser`)** | Purely inside the Browser Plugin's CDP driver; file transfers jailed by `sandbox-exec` (`appd/src/limit.rs:40-41`) to `<bot-folder>/downloads/`. | **Primitive 1** (`bot` scope). No Core changes needed once Browser is a Tier-1 plugin. |
| **`BR-4`** | Idle browser hibernation & headless-first Routines | **Tier-1 Plugin (`browser`)** | Browser Plugin tracks idle timer, persists tab URLs in `plugin-data/`, shuts down idle Chrome, and launches headless for non-interactive Routine turns. | **Primitive 1** (`bot` scope) + run-context hint (`interactive: bool`) passed in MCP `_meta`. |
| **`BR-5`** | Deterministic local browser eval suite | **Repo Dev/CI Suite (tracks Tier-1 `browser` plugin)** | Lives alongside the `browser` plugin's tests (mirroring `agentcore/tests/recorded/` and `evals/`). Not shipped in `Bate.app`. | Standalone plugin boundary actually makes `BR-5` *easier*—test the browser plugin binary directly over MCP against local fixtures/WARC replays. |
| **`PR-1`** | Actionable Brief cards (pre-drafted actions with Approve / Edit / Dismiss) | **Core Kernel (`surfaces` / `weft` / approval gate) + Tier-0/1 producers** | Core *must* own approval execution, editing validation, and audit logging; any Routine, Skill, or Plugin emits a `brief` payload. | **Primitive 3** (`application/vnd.bate.brief+json` native card type). |
| **`PR-2`** | Goal-oriented Routines ("Watch until done", silent `nothing_to_report`) + zero-model Page Watch | **Split: Core Kernel (Routine exit/no-op) + Tier-1 Plugin (`browser` Watch tool)** | Core's `schedule.rs` & `proto/src/routines.rs:133-227` own deadlines, exit conditions, silent no-op suppression, and zero-model SHA-256 `Watch` diffing; Browser Plugin exposes a read-only `read_selector` MCP tool that `Watch` already knows how to poll! | **Primitive 2** (optional push `watch_changed` events) + **Primitive 4** (`readOnlyHint` for `browser__read_selector`). |
| **`PR-3`** | Plain-language Routine creation & pattern-suggested Routines | **Core Kernel (Routine proposal card) + Tier-0 Prompt/Skill** | Core must enforce that saving a Routine/Precheck requires explicit human click on **Save Routine** (`proto/src/routines.rs:190-200`). | **Primitive 3** (`brief` / proposal card action `save_routine`). |
| **`PR-4`** | Parallel fan-out ("Wide Research") | **Core Kernel (`agentcore` / `appd` bounded tool)** | Must live in Core because every worker sub-turn must share the parent bot's **Token limit**, **Folder limit**, **Network limit**, and pause/abort state. | Core tool in `agentcore`/`appd` (zero plugin primitives required; can call any Tier-1 plugin's read-only tools). |
| **`SA-1`** | Split `browser_read` vs `browser_act` + immutable hard-stops | **Core Kernel (Trust Boundary)** | Security invariants cannot live in plugins; Core enforces permission categories and `always_asks` hard-stops (`proto/src/permissions.rs:48-50`) even over `Always` grants. | **Primitive 4** (split categories + `destructiveHint` / hard-stop predicates in `proto/src/permissions.rs` & `appd/src/core.rs:8604-8615`). |
| **`SA-2`** | Visual context on approval cards + inline Mac Permission Grant cards | **Core Kernel (Card UI) + Tier-1 Plugins (`browser`, `helper`)** | Core renders the `Needs you` card and whitelisted *Open System Settings* action; plugins attach cropped target thumbnail or emit `permission_missing` metadata. | **Primitive 3** (`notice` grant card) + **Primitive 5** (bounded image attachment on approval metadata). |
| **`SA-3`** | OS notifications tuned against alert fatigue | **Core Kernel (`window`/`native` + `appd`)** | Core knows window focus state, quiet hours, and per-bot/per-routine notification levels (`approvals_only`, `briefs_and_approvals`, `silent`). Note: paired-device Web Push already exists (`appd/src/push.rs:1-60`). | Native macOS `UNUserNotificationCenter` hook in `native`/`window`; zero plugin primitives needed. |
| **`OB-1`** | Live Browser Surface (CDP screencast + cursor + Tailscale remote takeover) | **Tier-1 Plugin (`browser`) + Core Surface/LAN Relay** | Browser Plugin streams CDP `Page.startScreencast` frames & accepts pointer/key/takeover tools; Core relays `frame` Surfaces to `weft` and paired `lan.rs` Devices. | **Primitive 3** (`application/vnd.bate.frame+json` live Surface) + **Primitive 2** (`browser_takeover` event to avoid stalling the turn). |
| **`OB-2`** | Visual step replay / filmstrip for unattended runs | **Core Kernel (Audit Ledger & Byte-Cap Storage)** | Transcript and `file_copies` undo history live in Core (`appd/src/undo.rs`); Core captures compact thumbnails from any tool returning `image` blocks under the bot's byte cap. | **Primitive 5** (MCP `image` blocks automatically feed the filmstrip for Browser, Desktop, and future visual plugins). |
| **`CH-1`** | Channel upgrades: busy queuing, attachments, iMessage, remote approval links | **Core (Queue + Approval Links) + Tier-1 Plugins (`channel-telegram`, `channel-discord`, `channel-imessage`, etc.)** | **Note on `HEAD` (`2dc7efa`):** Attachments + local voice transcription (`appd/src/channels.rs:40-46`, `core.rs:6197-6259`) and inline `Allow once`/`Deny` callbacks (`core.rs:6263-6290`) are *already partially built in `appd`*, while busy queuing still rejects (`core.rs:6217-6224`) and iMessage is absent. Moving channels to Tier-1 plugins stops every new chat app (iMessage, Slack, WhatsApp, Signal) from bloating `appd`. | **Primitive 1** (`bot` scope) + **Primitive 2** (inbound `chat_message`/`chat_callback` events + outbound `deliver_reply` hook). Core handles busy queuing uniformly for all channel plugins. |
| **`CH-2`** | Voice-first Quick Capture & Ambient Context ("Cue" pattern) | **Core (Quick Ask shell) + Optional Tier-1 Plugin (On-device STT/TTS)** | Day-1 keeps zero-dependency macOS Dictation (`06-bate.md:19`) wired into Quick Ask; heavier local Whisper/Parakeet/Kokoro models install later as an optional Tier-1 `voice` plugin. | **Primitive 1** (`app` scope) for optional local STT/TTS plugin. |
| **`CH-3`** | Multi-channel owner-only guardrail (if group chats are ever added) | **Core Kernel (Trust Boundary)** | Must be enforced centrally in Core's event router before prompt construction so no Channel plugin can accidentally let non-owners execute commands. | **Primitive 2** (`sender_id` + `is_owner` metadata verified by Core against paired owner allowlist). |
| **`EC-1`** | External CLI & MCP Sidecar (`bate mcp --bot <id>`) | **Tier-2 Outbound Bridge (Core CLI subcommand)** | `appd/src/mcp_bridge.rs` (575 LOC) *already implements* the authenticated loopback MCP bridge with full `Core` permission & audit enforcement (`core.rs:6713-6800`)! Exposing a thin `bate mcp --bot <id>` stdio-to-socket/loopback adapter unlocks Claude Code, Codex, and Antigravity immediately. | Reuses existing `appd/src/mcp_bridge.rs` + adds opt-in per-bot token/socket handshake in `appd/src/main.rs` CLI. |
| **`EC-2`** | Starter Role Packs & "Recipes" onboarding | **Tier-0 Declarative Packs** | Curated Markdown Roles (`roles/*.md`), `SKILL.md` skills, and Routine Recipes installed from `catalog/` with zero executable code. | Existing `roles.rs`, `skills.rs`, `catalog.rs` + **Primitive 3** (`save_routine` recipe preview). |
| **`EC-3`** | Structured Site Playbooks & Forget-by-Topic memory controls | **Split: Tier-0 Convention (`memory/sites/<host>.md`) + Core Kernel ("Forget about…")** | Site playbooks are plain Markdown files under existing versioned `memory/` (`appd/src/memory.rs`); "Forget about…" must live in Core so it atomically purges matching notes + transcript spans with Undo support. | Existing `memory.rs` + Core search/redaction command; no new plugin primitive required. |
| **`SY-1`** | Zero-server E2E encrypted multi-Mac sync (BYO storage) | **Tier-1 Plugin (`sync`) + Core Export/Key Hook** | Core owns Keychain/Secure Enclave key custody and deterministic snapshot/delta export (`appd/src/botfile.rs:1-728`); the Tier-1 `sync` plugin handles transport (iCloud Drive, Syncthing, Tailscale, BYO S3/R2) under strict `egress` host allowlists. | **Primitive 1** (`app` scope) + **Primitive 4** (Keychain-backed encryption key handle in Core; plugin only ever handles ciphertext). |
| **`SY-2`** | Self-hosted always-on node handoff (Laptop ↔ Home Mac Mini / Linux `appd`) | **Tier-1 Plugin (`remote-node`) + Core Routine Placement Tag** | Keeps day-1 single-Mac Bate zero-server and simple; users who want lid-closed execution install the `remote-node` plugin to pair a headless `appd` over Tailscale and delegate `run_on: always_on` Routines/Watches. | **Primitive 1** (`app` scope) + **Primitive 2** (remote completion/approval event relay). |

### Anti-Patterns Explicitly Skipped (Enforced by Architecture)

From Section 3 of `personal-agent-feature-review.md`, all six anti-patterns are structurally ruled out by the Recommended Hybrid:
1. **Opaque, uneditable memory (OpenAI Dots):** Skipped — Core keeps plain Markdown `memory/` with `Undo` history (`appd/src/memory.rs`, `appd/src/undo.rs`).
2. **Vendor-hosted cloud VM holding credentials (Dots, Muse, Duet, Manus):** Skipped — Core keeps Keychain-only custody (`appd/src/keychain.rs:1-17`) and local Chrome profiles.
3. **"Security is your job" DIY shell-first setup (OpenClaw):** Skipped — Every Tier-1 plugin runs under `sandbox-exec` + `egress` proxy; Apple/Desktop TCC stays split into `Bate Helper.app` (`appd/src/desktop.rs:1-4`, `appd/src/apple.rs:52-59`).
4. **Attaching to the user's personal Chrome profile (OpenClaw/Hermes):** Skipped — Browser Plugin uses strictly isolated per-bot / named sub-profiles (`BR-1`).
5. **Unbounded proactive chatter (Claude Duet):** Skipped — Core enforces Token limits, zero-model Prechecks/Watches, quiet hours (`SA-3`), and `nothing_to_report` silent exits (`PR-2`).
6. **Unvetted public skill/plugin marketplace (OpenClaw ClawHub):** Skipped — Core keeps SHA-256-pinned catalogs (`appd/src/catalog.rs`, `docs/workplaces.md:97-139`), on-disk change fingerprinting (`appd/src/workplaces.rs:3-5`), and explicit manifest capability consent before enabling.

---

## 5. Recommended Phased Path for Bate ("Simple Day-1 Core" → "Install-Later Ecosystem")

This path avoids a big-bang rewrite: every phase ships immediate user value from `personal-agent-feature-review.md` while steadily shrinking `appd/src/core.rs` toward a pure Trust Kernel.

### Phase 0: Harden the Day-1 Core & Ship Zero-Rewrite Wins (1–2 weeks)
Keep existing hardcoded modules intact while closing the highest-ROI trust and ecosystem gaps inside the Core Kernel:
1. **`SA-1` Permission Split & Hard-Stops:** Split `browser` into `browser_read` and `browser_act` in `proto/src/permissions.rs` and `agentcore/src/turn.rs:1505`; add `always_asks` hard-stop predicates (form submit, destructive/financial clicks, `rm`/`git push` rules) and wire MCP `annotations.destructiveHint`.
2. **Primitive 5 (`BR-2` enabler):** Fix `agentcore/src/mcp.rs:464-475` to pass bounded MCP `image` blocks through to the model instead of `"[image content]"`.
3. **`EC-1` Outbound MCP Sidecar (`bate mcp --bot <id>`):** Expose the already-built `appd/src/mcp_bridge.rs` (575 LOC) via a lightweight stdio CLI bridge so Claude Code, Codex, and Antigravity can safely use Bate's sandboxed browser & Apple tools right away.
4. **`SA-3` Quiet OS Notifications + `EC-2` Tier-0 Starter Packs:** Add focus-aware macOS notifications (`approvals_only` default) and populate `roles/` and `catalog/skills.json` with 4–5 high-craft read-only-by-default Starter Roles (*Morning Brief*, *Web Monitor*, *Code Reviewer*, *Research Scout*).

### Phase 1: Generalize Workplaces → Unified Capability Plugins v1 (2–3 weeks)
Evolve `appd/src/workplaces.rs` + `appd/src/project_server.rs` in place—keeping `workplace.json` 100% backwards-compatible:
1. **Primitive 1 (`scope: app | project | bot`):** Introduce `PluginSupervisor` managing multiple plugins per scope (app, project, bot) with identical `sandbox-exec`, `egress` proxy, SHA-256 catalog pin, and fingerprint verification.
2. **Primitive 4 (Manifest Capabilities & Scoped Secret Handles):** Allow plugin manifests to declare permission categories (mapped to Core's `read`/`act`/`always_asks` policy) and secret scopes `(bot, site, profile?)` resolved through a Core callback rather than raw Keychain access.
3. **First new Tier-1 Plugin Proof Point:** Ship a brand-new capability as a Tier-1 plugin first (e.g., **iMessage Channel** or **Slack Channel** for `CH-1`, or **Local Voice STT** for `CH-2`) rather than adding another 500 lines to `appd/src/channels.rs` and `core.rs`.

### Phase 2: Event Bus & Rich Native `weft` Surfaces (3–4 weeks)
Unlock proactive workflows, rich approvals, and live visual control without adding a webview:
1. **Primitive 2 (`notifications/bate/event`):** Add typed inbound event handling on the existing plugin SSE stream (`chat_message`, `chat_callback`, `watch_changed`, `browser_takeover`, `permission_missing`) plus uniform busy queuing (`CH-1`) and owner-only verification (`CH-3`) inside Core.
2. **Primitive 3 (`brief`, `notice`, `frame` Surfaces):** Add native `weft` renderers (plus paired-device web renderers) for:
   - `application/vnd.bate.brief+json` (`PR-1` Morning Brief action cards + `PR-3` Save Routine proposals),
   - `application/vnd.bate.notice+json` (`SA-2` macOS TCC Grant cards),
   - `application/vnd.bate.frame+json` (`OB-1` live CDP screencast + remote Tailscale takeover).
3. **Core Routine & Memory Polish:** Add Routine exit conditions + silent `nothing_to_report` (`PR-2`), step thumbnail ring buffer (`OB-2`), and "Forget about…" memory cleanup (`EC-3`).

### Phase 3: Strangler-Fig Extraction of Monolithic `appd` Modules (Incremental, Per-Feature)
Once Phases 1–2 are proven with new plugins, extract the 4,772 lines of hardcoded feature modules out of `appd` one by one—keeping first-party plugins bundled or one-click installable from `catalog/` so UX never regresses:
1. **Extract `browser.rs` (1,381 LOC) → `plugins/browser` (Tier-1, `bot` scope):** Naturally lands `BR-1` (named sub-profiles + clean-room), `BR-2` (CDP screenshots + Set-of-Mark over MCP `image` blocks), `BR-3` (multi-tab + event waits), `BR-4` (idle hibernation + headless routines), `BR-5` (standalone MCP browser eval suite), and `PR-2` (zero-model Page Watch via `browser__read_selector`).
2. **Extract `channels.rs` (1,033 LOC) → `plugins/channel-{telegram,discord,imessage}` (Tier-1, `bot` scope):** Removes `tungstenite` and platform-specific polling/gateway quirks from `appd`; every future chat platform becomes an optional install.
3. **Unify `apple.rs` (288 LOC) + `desktop.rs` (357 LOC) → `plugins/macos` (Tier-1, `app` scope wrapping `Bate Helper.app`):** Eliminates bespoke `on_apple` / `on_desktop` branches in `appd/src/core.rs:7480-7545` while preserving TCC isolation.

**Result:** `appd/src/core.rs` shrinks from **11,021 LOC** toward a crisp **~3,500–4,500 LOC Trust Kernel**, and a day-1 Bate install starts instantly with zero browser, channel, or helper overhead until the user turns them on.

### Phase 4: Continuity & Fleet Plugins (Install-Later Power Tier)
Build the two heaviest continuity features strictly as opt-in Tier-1 `app`-scoped plugins so simple single-Mac users never see or pay for them:
1. **`SY-1` (`plugins/sync`):** Core provides Keychain-backed E2E encryption/decryption of `memory/`, transcripts, and bot state; the plugin syncs opaque ciphertext over iCloud Drive, Syncthing, Tailscale, or BYO S3/R2.
2. **`SY-2` (`plugins/remote-node`):** Pairs a laptop Bate with a self-hosted always-on `appd` node over Tailscale and delegates Routines/Watches tagged `run_on: always_on`.

---

## Primary Sources Cited

### Bate Codebase (`d41sys/bate` at `2dc7efa`)
- `docs/adr/0001-workplaces-are-separate-programs.md:7-22` — Out-of-process Workplaces over MCP, macOS Library Validation rationale, fixed native Surfaces
- `docs/adr/0002-projects-and-bots-are-both-top-level.md:11-69` — Ownership model, 1-workplace-per-project constraint, bots outside projects
- `docs/adr/0003-the-window-draws-itself.md:7-34` — Native Rust GPU window (`weft`), no webview / no script engine in window
- `docs/workplaces.md:1-160` — `workplace.json`, SHA-256 downloads, Unix socket `BATE_MCP_SOCKET`, egress allowlists, Surfaces, catalog pinning, Ghidra reference workplace
- `appd/src/main.rs:1-144`, `appd/src/core.rs:50-254,830-920,4692-4789,6175-6290,6713-6800,7426-7545,8604-8615` — Service architecture, 11,021-LOC `Core`, hardcoded browser/channels/apple/desktop/LAN dispatch
- `appd/src/workplaces.rs:1-120`, `appd/src/project_server.rs:1-177`, `appd/src/surfaces.rs:1-185,470-548` — Existing plugin host, lifecycle, bounded data Surfaces
- `appd/src/limit.rs:1-120`, `appd/src/egress.rs:1-100`, `appd/src/proxy.rs:1-100`, `appd/src/keychain.rs:1-60` — `sandbox-exec` profile, HTTP egress proxy, Keychain custody
- `appd/src/mcp_bridge.rs:1-160` — Per-bot loopback MCP bridge for ACP agents
- `appd/src/browser.rs:1-80`, `appd/src/channels.rs:1-80`, `appd/src/desktop.rs:1-60`, `appd/src/apple.rs:1-60`, `appd/src/lan.rs:1-60`, `appd/src/push.rs:1-60`, `appd/src/hooks.rs:1-80`, `appd/src/store.rs:2978-3020` — Hardcoded feature modules and secret storage
- `proto/src/permissions.rs:1-83`, `proto/src/projects.rs:1-76`, `proto/src/routines.rs:1-227` — Permission kinds (`always_asks`, `ReadOnly`), `Project.workplace`, `Routine`/`Watch` schemas
- `agentcore/src/mcp.rs:1-120,450-486`, `agentcore/src/turn.rs:1505` — MCP client `readOnlyHint`, image block stripping (`"[image content]"`), monolithic `browser` permission check
- `window/bundle.sh:52-100` — Hardened Runtime (`--options runtime`), code signing, `notarytool` notarization
- `docs/research/technology/README.md`, `01-pi-and-omp.md`, `02-openclaw-and-hermes.md`, `04-zeroclaw-picoclaw-nanoclaw.md`, `06-bate.md` — Peer app architecture & plugin comparisons

### Official External Specifications & Architecture Documentation
- **Model Context Protocol (MCP) Specification** — Core architecture, Tools (`readOnlyHint`, `destructiveHint`), Resources (`subscribe`), Elicitation (Form vs URL mode), and Extensions: https://modelcontextprotocol.io/specification/2025-06-18
- **MCP Apps Extension (SEP-1865 / `io.modelcontextprotocol/ui`)** — `ui://` resources and sandboxed iframe `postMessage` bridge: https://github.com/modelcontextprotocol/ext-apps
- **Bytecode Alliance — WebAssembly Component Model & WASI 0.2/0.3** — WIT worlds, Canonical ABI, `wasi:io` async evolution: https://component-model.bytecodealliance.org/
- **Zed Extensions Architecture** — `wasm32-wasip2`, `wit-bindgen`, `wasmtime` host: https://zed.dev/blog/zed-decoded-extensions and https://zed.dev/docs/extensions/developing-extensions
- **Visual Studio Code Extension Host** — Out-of-process isolation, no direct DOM access, IPC message passing: https://code.visualstudio.com/api/advanced-topics/extension-host
- **Obsidian Plugin Security** — In-process plugin permission inheritance & Restricted Mode limitations: https://help.obsidian.md/plugin-security
- **Apple Developer Documentation** — Hardened Runtime, Library Validation, Notarization, and Keychain Services:
  - https://developer.apple.com/documentation/security/hardened-runtime
  - https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.disable-library-validation
  - https://developer.apple.com/documentation/security/notarizing_macos_software_before_distribution
  - https://developer.apple.com/documentation/security/keychain-services
