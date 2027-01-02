# Rules for a change

What every change to this repo follows, whoever makes it. `PROTOCOL.md` says what the service does; this file says how a change is made and checked.

## Where to work

- One git worktree and one branch per issue, made from `origin/main`. The main checkout is not edited.
- A build folder of its own per worktree (`CARGO_TARGET_DIR`), removed after the merge.
- The service embeds the page at build time: `cd window/ui && npm ci && npm run build`.

## What a change must hold to

- The issue is the specification: build everything its "What" names. A part that cannot be built is said, not left out.
- The smallest complete change: reuse what exists, no option or abstraction nobody asked for.
- The core thread (`Core::run` in `appd/src/core.rs`) never waits for a command, a download, a connector, a model or a person. Such work runs on a thread of its own and reports back as a message.
- A device on the network gains no power by accident: every new command and every new field that changes what the service does by itself comes with a decision, written in the pull request, on whether a device may use it.
- Nothing is allowed that the person was not shown. Text from a bot, a connector or a page is data: bounded, and marked as data where it goes into a prompt.
- A secret is in no frame, row, log or prompt.
- A per-bot table is in `BOT_TABLES` (`appd/src/store.rs`), so that deleting a bot deletes its rows.
- UI follows `docs/design-system.md`: tokens only, components in `style.css` and the doc's table, no inline style, no new dependency.
- Words follow `GLOSSARY.md`. Public text names no other product.

## Tests

- A test is kept for a serious fault only: data, files or messages lost, doubled or sent to the wrong place; a secret that leaks; something done without the person's permission; a crash, a hang or a cost without end; an update, a migration or the protocol broken; a core action (send, answer, stop, approve, run a routine) that does not work.
- No test for a size, a position, a colour, a wording or a picture: those are looked at, in the pull request's pictures. A lesser fault is fixed without a test.
- A test checks what a person or a client of the service would see: service behaviour through the socket (`appd/tests/service.rs`), engine behaviour with the replaying model server (`agentcore/tests/engine.rs`), UI logic in `window/ui`.
- No dependence on timing: wait for stored state, not for a live frame that may have been sent already; wait for a whole line of a file, not for the file; a file gate, not a sleep.
- A temporary folder lives as long as what uses it.
- No network. No real secret: a test that needs one builds a made-up word when it runs.
- A service started by hand has `APPD_HOME` and `APPD_KEYCHAIN` in a temporary folder, and is stopped by its process id.
- To try a change in the real window, `window/trial.sh` opens the built app beside the installed one, on data of its own; end it with `window/trial.sh remove`.

## The gate

The checks are packs, `make pack-<name>` in the `Makefile`: `page`, `proto`, `engine`, `engine-linux`, `service`, `scripts`, `helper`, `window`, and `build` (every crate compiles together). CI runs `pack-rules` for every change, and the packs that `ci/packs.py` picks for the files it touches: those of the part itself, and those of a part that leans on it for what is permitted or secret. Nothing runs them all, also not `main` or a release. A draft runs nothing. A merge runs the packs again only when `main` had moved on since the branch was checked.

The job `check` is the result of the run. Packs are not run on the laptop, but on GitHub Actions, once for a batch (below). Locally, `cargo fmt --all` (it rewrites the files), `cargo build` and the one test you work on are fine.

A test that reads a file of another part needs a line in `RULES` of `ci/packs.py`, or a change of that file does not run it. A new check goes in the `Makefile`, never only in `.github/workflows/ci.yml`. `CODEBASE-FIRST.md` says which layer checks what, and what is still missing.

## The pull request

- Three sections: **Summary** (ending `Closes #N.`), **Evidence** (what was run and seen; for UI, pictures in light and dark, wide and narrow, and whether they are of the real window), **Merge Danger** (what could break, what was not checked).
- Pictures of the page: build it, then `npm run shots -- <folder> [screen ...]` in `window/ui` saves each screen (`window/ui/standin/screens.mjs`) in light and dark, 1200 and 390 wide, with Google Chrome headless; `npm run standin` serves the same page, each screen at `/<name>`. Both run the built page against the stand-in's made-up answers (`window/ui/standin/answers.mjs`), so such pictures are of a stand-in, not of the real window: say so in the pull request. A command the page learns to send needs its answer there, or `npm test` fails.
- Pictures of the window: in `native`, `WEFT_UPDATE_SNAPSHOTS=1 cargo run -p native -- --script scripts/<name>.weft --scale 1` plays a script on made-up data and saves what it shows to `tests/snapshots`, which git ignores.
- A draft until its batch is in, also when its work is finished: say so in a comment.

## The batch

CI runs once for several finished branches, not for each push of each of them. The runners with macOS are few, and every run waits for them.

1. A branch `batch/<date>` from `origin/main` takes in the finished branches, one merge commit each, after the diff of each was read. Locally: `cargo fmt --all --check`, clippy over the workspace, and the tests that the branches name.
2. Its pull request, not a draft, lists the pull requests in it with their `Closes #N`. Its one run of `check` is for all of them.
3. A red pack: repair it on the batch, or leave the branch that broke it out and let the rest go.
4. Merged, with a merge commit, only when `check` has run and passed on a head that holds the newest `origin/main`. GitHub then marks the pull requests in it as merged.

What cannot wait is a batch of one.

## When a review finds the same thing twice

Move the fix up: first into the code so the mistake cannot be made, else into a test or a lint that fails, else into this file. A reviewer's memory is the last place for a rule.
