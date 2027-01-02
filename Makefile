# The checks, in packs. CI runs `pack-rules` for every change, and of the others only those
# `ci/packs.py` picks for the files that changed (docs/agents/contract.md). There is no target
# that runs them all. The toolchains are pinned in rust-toolchain.toml and .nvmrc.
.PHONY: page-build catalog-links pack-rules pack-page pack-proto pack-build pack-engine pack-engine-linux \
	pack-service pack-scripts pack-helper pack-window
.NOTPARALLEL:

# What holds over the whole repository, and is read from its files in seconds.
pack-rules:
	python3 ci/packs.py --check
	cargo fmt --all --check
	cargo test -p proto --locked --test architecture --test protocol_doc_sync

# Every archive the catalog points at can be downloaded. Not a pack: it asks the network.
catalog-links:
	python3 ci/catalog_links.py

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
	# The 20 tasks of `evals`, done by the real engine with a scripted model: a reply that the
	# engine waits for and `evals/driver.py` does not know fails here.
	cargo build -p agentcore --locked
	python3 -m unittest discover -s evals
	python3 evals/run.py --mock --engine target/debug/agentcore --out "$$(mktemp -d)"

# Benchmark tasks run the engine inside Linux containers.
pack-engine-linux:
	cargo build -p agentcore --locked
	cargo test --manifest-path vendor/tinyasr/Cargo.toml

# The page is built first: appd embeds it at compile time for other devices.
pack-service: page-build
	cargo clippy -p appd --all-targets --locked -- -D warnings
	# What only a release has is compiled nowhere else.
	cargo check -p appd --release --locked
	cargo test -p appd --locked

# The programs in Python that make and check workplaces and plugins.
pack-scripts:
	python3 -m unittest discover -s workplaces
	python3 -m unittest discover -s plugins

pack-helper:
	cargo clippy -p bate-helper --all-targets --locked -- -D warnings
	cargo test -p bate-helper --locked

pack-window:
	window/voice-helper/build.sh "$$(mktemp -d)/bate-voice"
	cargo clippy -p native --all-targets --locked -- -D warnings
	cargo test -p native --locked
