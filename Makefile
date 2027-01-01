# The gate. The `check` job of CI runs `make check`; it is not run on the laptop
# (docs/agents/contract.md). The toolchains are pinned in rust-toolchain.toml and .nvmrc.
.PHONY: check ui fmt lint test evals
.NOTPARALLEL:

check: ui fmt lint test evals

# The page is built first: appd embeds it at compile time for other devices.
ui:
	cd window/ui && npm ci && npm run build && npm test

fmt:
	cargo fmt --all --check

lint:
	cargo clippy --workspace --all-targets --locked -- -D warnings

test:
	cargo test --workspace --locked

# The 20 tasks of `evals`, done by the real engine with a scripted model: a reply that the engine
# waits for and `evals/driver.py` does not know fails here, not in the next run with a real model.
evals:
	cargo build --locked -p agentcore
	python3 -m unittest discover -s evals
	python3 evals/run.py --mock --engine target/debug/agentcore --out "$$(mktemp -d)"
