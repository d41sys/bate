# tinyasr in this repo

- **What:** the source of `tinyasr`, unchanged: `src/`, `Cargo.toml`, `README.md` and `LICENSE`.
- **From:** https://github.com/dkaraush/tinyasr at commit `c2e03f26442ab2e4b9e14c3919a85eede2f86d84` (29 December 2026), Apache-2.0.
- **Why it is here:** version 0.1.0 on crates.io is older and under GPL-3.0, so it must not be used. The git repository holds more than 1 GB of models, which cargo would fetch for every build.
- **To update:** copy the same files from a newer commit, change this file, and check the licence again. When crates.io has a version under Apache-2.0, use that and delete this folder.
- **The models** are not here: `window/speech-models.sh` fetches them, pinned by commit and SHA-256.
