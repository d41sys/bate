---
status: accepted
---

# The window draws itself

Until now the window was a Rust shell around the system's web view, with the interface as a page (React). The owner decided on 2026-11-30 that the window is drawn by Bate's own Rust code on the GPU, in one process, with no web view, and that it keeps its look. This replaces the choice of 2026-11-12.

## Why

- One process and one language: no page, no bridge between a page and the shell, no second runtime to start.
- Less memory is the aim, not yet a result. Measured on the owner's Mac on 2026-11-30: the web-view window with its three web-view processes held 161 MB at the home screen; the engine below, showing one short conversation, held 105 MB in one process. A long conversation is not measured: the window has to build only the rows in view, as the page does.
- A text a model wrote can no longer run as code in the window: there is no script engine in it.

## What is used

`weft`, the drawing engine in `legacy/weft` that Bate was first built on: styles from CSS, layout with flex and grid, text through the system, drawing through Metal. It moves from `legacy/` into the workspace. It was chosen because it reads the window's stylesheet as it is, so the look is kept by the same rules that make it today, and because it can save a picture of a screen with no display, so every screen is compared with the page's.

A ready toolkit was tried too. It has Markdown, tables and long lists made already; every screen would be styled again by hand, about 800 crates would come with it, and it does not build with the pinned compiler.

## What it costs

- Bate owns an engine. What the page gets from a browser has to be built in it before the conversation matches: icons (vector paths), tables, text that flows around inline boxes, the logical properties and units the stylesheet uses, and Markdown as elements.
- The logic that is TypeScript today (`window/ui/src/*.ts`) is written again in Rust, with its tests.
- Text a bot wrote is shown by Bate's own code: the engine must not be crashed by it (depth, size).
- VoiceOver and typing with an input method are checked by hand before the switch, not assumed.

## What stays

- The service, the engine and the protocol. The native window is one more client of the same socket.
- The look: `docs/design-system.md` and its tokens. The tokens become Rust constants with the same names.
- The page (`window/ui`): other devices reach Bate through a browser and are served that page. Only the shell around it (`window/src`) goes, at the switch.
- The web-view window is the installed one until the native window does everything it does.
