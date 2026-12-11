# Codebase-first: bate

How this repository keeps a change correct without relying on whoever (or whatever) wrote it. Seven layers, strongest first. A rule belongs in the highest layer that can enforce it: something a type, a lint or a test can check does not belong in prose.

`docs/agents/contract.md` is the set of rules every change follows. This file is the picture behind it: what each layer is made of here, and what is still missing.

## The gate

```sh
make check
```

It builds and tests the window's page (`window/ui`), then runs rustfmt, clippy with warnings as errors, and the tests of the workspace. The `check` job of CI runs it on macOS for every pull request and every push to `main`.

It is not run on the laptop. A change is pushed on its branch and the result is read from GitHub Actions. Locally, `cargo fmt --all` and `cargo build` are fine.

The gate proves a change on macOS. The `engine-linux` job proves only that `agentcore` builds for Linux; it runs no test there.

## The seven layers

| # | Layer | What it is in bate | Enforced by |
|---|---|---|---|
| 1 | Codebase shape | Six crates (`proto`, `appd`, `agentcore`, `window`, `helper`, `native`); the core thread never waits (`Core::run`); a per-bot table is in `BOT_TABLES` | clippy `dead_code` under `-D warnings`; `docs/adr/`; `GLOSSARY.md` |
| 2 | Static analysis | rustfmt; clippy on every target with warnings as errors; `disallowed_methods` bans `std::env::set_current_dir` and `std::process::exit` (`clippy.toml`); `tsc --noEmit` for the page; Rust pinned to 1.92.0, Node to 24 | `make fmt`, `make lint`, `make ui` |
| 3 | Testing | Service behaviour through the socket (`appd/tests/service.rs`); engine behaviour against a model server that replays recorded replies (`agentcore/tests/engine.rs`); UI logic and the stand-in's answers (`window/ui`). No timing, no network, no real secret | `make test`, `make ui` |
| 4 | Formal methods | None | Nothing |
| 5 | Runtime | `// SAFETY:` on the `unsafe` blocks; text from a bot, a connector or a page is bounded and marked as data; a secret is in no frame, row, log or prompt | Review; `docs/agents/contract.md` |
| 6 | Feedback loop | One command; CI calls the same command; `Cargo.lock` and `package-lock.json` committed, `--locked` and `npm ci` everywhere; evals of the engine in `evals/` | `make check`, `.github/workflows/ci.yml` |
| 7 | Agent judgment | `AGENTS.md`, `docs/agents/contract.md`, the pull request's Summary, Evidence and Merge Danger | Review of the diff; both checks of the pull request |

## Every change

The procedure is in `docs/agents/contract.md`: one worktree and one branch per issue, the smallest complete change, the gate on the pull request, and a diff that was read before the merge. Two things from the playbook sit on top of it:

- **Clean first.** Delete the dead code, stale API or outdated pattern in the area you touch before adding to it. A new `#[allow(...)]` is not a fix.
- **A mistake made twice is promoted**, in this order: architecture, type, lint (with an error that names the fix), test, and only then a line in the contract.

## When the gate is red

1. Prove the failure was there before your change: read the CI log of the commit the branch was made from (`gh run list --commit <sha>`). Without that evidence, treat it as yours.
2. Trace each failure to the commit that caused it. An intended change means the expectation is updated; no such commit means a regression, and the code is what gets fixed.
3. A test that pins a private value (one colour, one constant) is rewritten to assert the behaviour instead.
4. A check is never loosened or switched off to make the gate pass.

## Status

Counted on 2026-12-10 at `2dc7efa`. `main` has passed CI on each of its last five commits.

| # | Layer | State | Debt |
|---|---|---|---|
| 1 | Shape | No unconditional `allow(dead_code)` or `allow(unused)` in `src/`. The four that remain are on the shared modules of the `native` integration tests, where each test binary uses a part | `appd/src/core.rs` is 11021 lines and `appd/tests/service.rs` 20533. Six `allow(clippy::too_many_arguments)` and one `allow(clippy::large_enum_variant)` |
| 2 | Static | rustfmt, clippy, two banned methods, `tsc` | Ten `allow(clippy::disallowed_methods)` at exit points. No linter for the page beyond `tsc`. No `cargo deny` (issue #573) |
| 3 | Testing | 1468 Rust tests and 146 tests of the page | No property tests for what reads outside text: the frames of `proto`, the model's streamed replies, patches. The ten tests in `evals/test_evals.py` run in no CI job |
| 4 | Formal | Nothing | No fuzz target. No model of the core thread's states (turns, approvals, routines), which is where a mistake costs the most |
| 5 | Runtime | 102 `unsafe` blocks and impls, each plain block with its `SAFETY` comment | Nothing checks the comment is there: `clippy::undocumented_unsafe_blocks` is off. 22 `debug_assert`s outside tests; the invariants of the contract (the core thread never waits, no secret in a frame) are held by review alone |
| 6 | Feedback | `make check` is the `check` job | The actions of CI are pinned by tag, not by hash (issue #573) |
| 7 | Judgment | `AGENTS.md` and the contract | Issue #589 moves four invariants of the contract into tests |

## Next, in order

1. Turn on `clippy::undocumented_unsafe_blocks` in `[workspace.lints.clippy]`, so the `SAFETY` rule leaves review. It needs a few rounds of CI, since clippy is not run locally.
2. Issue #589: mechanical tests for `BOT_TABLES`, the classification of commands for devices, the `Op` and `Event` tags, and public text.
3. Property tests for the decoders of outside text (frames, streamed replies, patches): no panic, and output within the stated bounds, for any input.
4. Issue #573: `deny.toml` and actions pinned by hash.
5. Run `evals/test_evals.py` in CI, or delete it.
6. A model of the core thread's states, checked for the two rules it must hold: it never waits, and nothing is allowed that the person was not shown.
