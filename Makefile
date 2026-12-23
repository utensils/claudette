# Claudette developer tasks. Run `make` (or `make help`) to list them.
#
# The targets mirror what CI runs (.github/workflows/ci.yml), so `make check`
# locally is the same bar a PR has to clear.
#
# Toolchain: inside the Nix devshell, commands run as-is. Otherwise, if mise
# is installed, they run through `mise exec` so mise.toml's toolchain and
# macOS linker env apply. Override with `make RUN= <target>`.
#
# Pass extra arguments with T (a test filter) or ARGS (anything else):
#   make test-rust T=migrations
#   make dev ARGS=--new

ifneq ($(DEVSHELL_DIR)$(IN_NIX_SHELL),)
RUN ?=
else
RUN ?= $(shell command -v mise >/dev/null 2>&1 && echo mise exec --)
endif

CORE_CRATES := -p claudette -p claudette-server -p claudette-cli
# The documents' block kit, the one piece of web code the desktop app ships.
KIT := kit
T ?=
ARGS ?=

.DEFAULT_GOAL := help

.PHONY: help setup dev run build package package-linux package-windows kit docs-dev \
	fmt fmt-check lint lint-rust lint-egui lint-mobile typecheck \
	test test-rust test-egui test-kit test-scripts test-mobile check coverage \
	dev-egui build-egui check-egui package-egui

help: ## List available targets
	@grep -E '^[a-zA-Z_-]+:.*## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*## "}; {printf "  \033[36m%-16s\033[0m %s\n", $$1, $$2}'

# --- Setup and running -------------------------------------------------------

setup: ## Install toolchain (mise, if present) and fetch Rust + block kit deps
	@if command -v mise >/dev/null 2>&1 && [ -z "$(DEVSHELL_DIR)$(IN_NIX_SHELL)" ]; then mise trust && mise install; fi
	cd $(KIT) && $(RUN) bun install
	$(RUN) cargo fetch

$(KIT)/node_modules: $(KIT)/package.json $(KIT)/bun.lock
	cd $(KIT) && $(RUN) bun install
	@touch $@

dev: ## Run the app via scripts/dev.sh (ARGS=--new|--clone|--clean|--help)
	$(RUN) ./scripts/dev.sh $(ARGS)

run: dev ## Alias for `make dev`

build: kit ## Shipping build (--profile release-egui): target/release-egui/claudette-egui
	$(RUN) cargo build -p claudette-egui --profile release-egui $(ARGS)

package: ## macOS: Claudette.app, .dmg and updater archive (ARGS='--target <triple>')
	$(RUN) ./scripts/package-egui-macos.sh $(ARGS)

package-linux: ## Linux: the .deb (ARGS='--target <triple>')
	$(RUN) ./scripts/package-egui-linux.sh $(ARGS)

package-windows: ## Windows setup.exe, cross-built off Windows (ARGS='--target <triple>')
	$(RUN) ./scripts/package-egui-windows/build.sh $(ARGS)

# The names these had while the app was a preview.
dev-egui: ## Run the app without the launcher (ARGS='--data-dir <path>')
	$(RUN) cargo run -p claudette-egui -- $(ARGS)

build-egui: build ## Alias for `make build`
package-egui: package ## Alias for `make package`

kit: $(KIT)/node_modules ## Build and check the documents' block kit (kit/dist/blocks.js)
	cd $(KIT) && $(RUN) bun run build

docs-dev: ## Run the docs site (site/) with hot reload
	cd site && $(RUN) bun install --frozen-lockfile && $(RUN) bun run dev

# --- Formatting and lint -----------------------------------------------------

fmt: ## Format Rust
	$(RUN) cargo fmt --all

fmt-check: ## Check Rust formatting (CI: Format)
	$(RUN) cargo fmt --all --check

lint: lint-rust lint-egui ## Clippy on the core crates and the desktop app

lint-rust: ## Clippy on claudette, -server, -cli with warnings denied (CI: Lint)
	$(RUN) cargo clippy $(CORE_CRATES) --all-targets --all-features -- -D warnings

lint-egui: ## Clippy on the desktop app and its voice worker (CI: Desktop egui)
	$(RUN) cargo clippy -p claudette-egui --all-targets -- -D warnings
	$(RUN) cargo clippy -p claudette-egui --bin claudette-voice --features voice-worker -- -D warnings

lint-mobile: ## Clippy on claudette-mobile, macOS only (CI: Mobile)
	$(RUN) cargo clippy -p claudette-mobile --target aarch64-apple-darwin --all-targets --locked -- -D warnings

typecheck: $(KIT)/node_modules ## Type-check the block kit; vitest does not
	cd $(KIT) && $(RUN) bun run typecheck

# --- Tests ---------------------------------------------------------------------

test: test-rust test-egui test-kit ## Rust core, desktop app and block kit tests

test-rust: ## Tests for claudette, -server, -cli (CI: Test; T=<filter>)
	$(RUN) cargo test $(CORE_CRATES) --all-features $(T)

test-egui: ## Tests for the desktop app and its voice worker (CI: Desktop egui; T=<filter>)
	$(RUN) cargo test -p claudette-egui $(T)
	$(RUN) cargo test -p claudette-egui --bin claudette-voice --features voice-worker $(T)

test-kit: $(KIT)/node_modules ## Block kit tests (CI: Block Kit; T=<path or pattern>)
	cd $(KIT) && $(RUN) bun run test $(T)

test-scripts: ## Updater manifest and (macOS) packaging script tests
	$(RUN) ./scripts/test-build-updater-manifest.sh
	@[ "$$(uname -s)" != Darwin ] || $(RUN) ./scripts/test-package-egui-macos.sh --no-cargo

test-mobile: ## Tests for claudette-mobile, macOS only (CI: Mobile)
	$(RUN) cargo test -p claudette-mobile --locked $(T)

coverage: ## Rust test coverage like CI: lcov.info + HTML report
	$(RUN) cargo llvm-cov $(CORE_CRATES) --all-features --lcov --output-path lcov.info
	$(RUN) cargo llvm-cov report --html
	$(RUN) cargo llvm-cov report
	@echo "lcov: lcov.info   html: target/llvm-cov/html/index.html"

# --- Aggregates ------------------------------------------------------------------

check: fmt-check lint typecheck test ## Everything CI checks on a PR, minus platform jobs

check-egui: ## Clippy (warnings denied) + tests for the desktop app
	$(RUN) cargo clippy -p claudette-egui --all-targets -- -D warnings
	$(RUN) cargo test -p claudette-egui
