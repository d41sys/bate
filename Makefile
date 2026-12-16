# The gate. The `check` job of CI runs `make check`; it is not run on the laptop
# (docs/agents/contract.md). The toolchains are pinned in rust-toolchain.toml and .nvmrc.
.PHONY: check ui fmt lint test
.NOTPARALLEL:

check: ui fmt lint test

# The page is built first: appd embeds it at compile time for other devices.
ui:
	cd window/ui && npm ci && npm run build && npm test

fmt:
	cargo fmt --all --check

lint:
	cargo clippy --workspace --all-targets --locked -- -D warnings

test:
	cargo test --workspace --locked
