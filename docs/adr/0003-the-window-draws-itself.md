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

`weft`, the drawing engine Bate was first built on (it was in `legacy/weft`): styles from CSS, layout with flex and grid, text through the system, drawing through Metal. It now has a repository of its own, https://github.com/d41sys/weft, with a roadmap; Bate depends on it at a pinned revision. It was chosen by the owner on 2026-11-30 because it reads the window's stylesheet as it is, so the look is kept by the same rules that make it today, because it can save a picture of a screen with no display, so every screen is compared with the page's, and because Bate then owns what draws it.

Two ready toolkits were tried too. Both have Markdown, tables and long lists made already and hold about 105 MB with a conversation of 6,000 messages; with either, every screen would be styled again by hand, 640 to 800 crates would come with it, and neither builds with the pinned compiler.

## What it costs

- Bate's owner owns an engine. What the page gets from a browser has to be built in it before the conversation matches: lists that build only the rows in view, icons, tables, Markdown as elements, selecting and copying text, input methods, and the properties and units the stylesheet uses. Its roadmap puts that at about eleven weeks for one person before every screen can move.
- The logic that is TypeScript today (`window/ui/src/*.ts`) is written again in Rust, with its tests.
- Text a bot wrote is shown by Bate's own code: the engine must not be crashed by it (depth, size).
- VoiceOver and typing with an input method are checked by hand before the switch, not assumed.

## What stays

- The service, the engine and the protocol. The native window is one more client of the same socket.
- The look: `docs/design-system.md` and its tokens. The tokens become Rust constants with the same names.
- The page (`window/ui`): other devices reach Bate through a browser and are served that page. Only the shell around it (`window/src`) goes, at the switch.
- The web-view window is the installed one until the native window does everything it does.
