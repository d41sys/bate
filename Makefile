# The checks, in packs. CI runs `pack-rules` for every change, and of the others only those
# `ci/packs.py` picks for the files that changed (docs/agents/contract.md). There is no target
# that runs them all. The toolchains are pinned in rust-toolchain.toml and .nvmrc.
.PHONY: page-build pack-rules pack-page pack-proto pack-build pack-engine pack-engine-linux \
	pack-service pack-helper pack-window
.NOTPARALLEL:

# What holds over the whole repository, and is read from its files in seconds.
pack-rules:
	python3 ci/packs.py --check
	cargo fmt --all --check
	cargo test -p proto --locked --test architecture --test protocol_doc_sync

page-build:
	cd window/ui && npm ci && npm run build

pack-page: page-build
	cd window/ui && npm test

pack-proto:
	cargo clippy -p proto --all-targets --locked -- -D warnings
	cargo test -p proto --locked

# Every crate compiles together: what a change of `proto` or of a dependency can break elsewhere.
pack-build:
	cargo clippy --workspace --all-targets --locked -- -D warnings

pack-engine:
	cargo clippy -p agentcore --all-targets --locked -- -D warnings
	cargo test -p agentcore --locked

# Benchmark tasks run the engine inside Linux containers.
pack-engine-linux:
	cargo build -p agentcore --locked

# The page is built first: appd embeds it at compile time for other devices.
pack-service: page-build
	cargo clippy -p appd --all-targets --locked -- -D warnings
	cargo test -p appd --locked

pack-helper:
	cargo clippy -p bate-helper --all-targets --locked -- -D warnings
	cargo test -p bate-helper --locked

pack-window:
	cargo clippy -p native --all-targets --locked -- -D warnings
	cargo test -p native --locked
