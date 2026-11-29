---
status: accepted
---

# The window draws itself

Until now the window was a Rust shell around the system's web view, with the interface as a page (React). The owner decided on 2026-11-30 that the window is drawn by Bate's own Rust code on the GPU, in one process, with no web view, and that it keeps its look. This replaces the choice of 2026-11-12.

## Why

- One process and one language: no page, no bridge between a page and the shell, no second runtime to start.
- Less memory. Measured on the owner's Mac on 2026-11-30: the web-view window with its three web-view processes held 161 MB at the home screen; a probe of the chosen toolkit that draws a sidebar, a message box and a list of 6,000 messages with Markdown, a table and code held 105 MB in one process.
- A text a model wrote can no longer run as code in the window: there is no script engine in it.

## What is used

`gpui-kit` (Apache-2.0), pinned to an exact version. It was chosen because it already has what a conversation needs and what a drawn window usually lacks: Markdown with tables and highlighted code, selectable text, a list that draws only the rows in view and follows its end, a text box that works with input methods, an accessibility tree, and tests that drive a real window without a screen.

## What it costs

- Every screen is written again; the logic that is TypeScript today (`window/ui/src/*.ts`) is written again in Rust, with its tests.
- About 800 more crates in the lock file; the gate takes longer.
- The rule "no new dependency" of `docs/agents/contract.md` holds for the page. For the native window the rule is: no dependency for drawing beside `gpui-kit`.
- The toolkit is younger than a browser engine. VoiceOver and typing with an input method are checked by hand before the switch, not assumed.

## What stays

- The service, the engine and the protocol. The native window is one more client of the same socket.
- The look: `docs/design-system.md` and its tokens. The tokens become Rust constants with the same names.
- The page (`window/ui`): other devices reach Bate through a browser and are served that page. Only the shell around it (`window/src`) goes, at the switch.
- The web-view window is the installed one until the native window does everything it does.
