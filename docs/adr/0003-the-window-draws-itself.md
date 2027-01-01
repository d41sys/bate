---
status: accepted
---

# The window draws itself

Until now the window was a Rust shell around the system's web view, with the interface as a page (React). The owner decided on 2026-11-30 that the window is drawn by Bate's own Rust code on the GPU, in one process, with no web view, and that it keeps its look. This replaces the choice of 2026-11-12.

## Why

- One process and one language: no page, no bridge between a page and the shell, no second runtime to start.
- Less memory is the aim, not yet a result. Measured on the owner's Mac on 2026-11-30: the web-view window with its three web-view processes held 161 MB at the home screen; the engine below, showing one short conversation, held 105 MB in one process. A long conversation is not measured: the window has to build only the rows in view, as the page does.
- A text a model wrote can no longer run as code in the window: there is no script engine in it. (A page is run in a window of its own: see the exception below.)

## What is used

`weft`, the drawing engine Bate was first built on (it was in `legacy/weft`), now in a repository of its own, https://github.com/d41sys/weft, with a roadmap; Bate depends on it at a pinned revision. The owner chose it on 2026-11-30 so that Bate owns what draws it, and chose the same day how a screen is made in it: as Rust code, a function from the window's state to a tree of elements, with the look as the tokens of a theme. weft's first front, which read markup and a stylesheet, is replaced; its drawing, text, editing, motion and window parts stay. A screen can be saved as a picture with no display, so every screen is compared with the page's.

Two ready toolkits were tried too. Both have Markdown, tables and long lists made already and hold about 105 MB with a conversation of 6,000 messages; 640 to 800 crates would come with either, and neither builds with the pinned compiler.

## The one exception: what a bot made to be seen in a browser

Decided by the owner for #793. A page (`.html`) a bot wrote is seen in a small window of its own, with the system's web view in it, and an SVG is drawn by the same web view into a picture for the pane. Bate's own window still has no web view and no script engine: no screen of Bate is a page.

- **Only when asked.** WebKit is loaded when the first page or SVG is opened, and what a page started ends with its window. Someone who opens none pays nothing.
- **Closed in.** The page reaches no network, no service of this Mac and no file, keeps nothing, and goes to no other address, so what it was given cannot leave through it. `native/src/page_view.rs` says how, and `native/tests/page_view.rs` opens a page that tries.
- **Never waited for.** The page works in WebKit's own process. One that never stops holds up neither window.
- **What it rests on.** WebKit has no public setting for "no network", for calls between browsers (WebRTC) and for the microphone, so private ones are used. Where a macOS lacks one, no page is shown and the window says so; the source is always there. The test says when a new macOS changes this. One thing it cannot watch without the local network is the lookup of a name, which could carry words out by itself and which WebKit did in spite of its rule for hosts: run `PAGE_VIEW_NAMES=1 cargo test -p native --test page_view` by hand on a new macOS. An app for the Mac App Store could not use them; Bate is not one.
- **Not for other devices.** A device on the network is given no page.

## What it costs

- Bate's owner owns an engine. What the page gets from a browser has to be built in it before the conversation matches: elements as code, lists that build only the rows in view, icons, text fields, Markdown, tables, selecting and copying text, and input methods. Its roadmap puts that at about eighteen weeks for one person before every screen can move.
- The window's stylesheet is not read. Every screen is styled again in Rust from the same tokens and compared with a picture of the page.
- The logic that is TypeScript today (`window/ui/src/*.ts`) is written again in Rust, with its tests.
- Text a bot wrote is shown by Bate's own code: the engine must not be crashed by it (depth, size).
- VoiceOver and typing with an input method are checked by hand before the switch, not assumed.

## What stays

- The service, the engine and the protocol. The native window is one more client of the same socket.
- The look: `docs/design-system.md` and its tokens. The tokens become Rust constants with the same names.
- The page (`window/ui`): other devices reach Bate through a browser and are served that page. Only the shell around it (`window/src`) goes, at the switch.
- The web-view window is the installed one until the native window does everything it does.
