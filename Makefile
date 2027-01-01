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
UI := src/ui
RELAY := relay
T ?=
ARGS ?=

.DEFAULT_GOAL := help

.PHONY: help setup dev run build kit docs-dev sidecar \
	fmt fmt-check lint lint-rust lint-ui lint-tauri lint-mobile typecheck \
	test test-rust test-ui test-tauri test-mobile check check-tauri coverage \
	relay-setup relay-check relay-dev relay-e2e

help: ## List available targets
	@grep -E '^[a-zA-Z0-9_-]+:.*## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*## "}; {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}'

# --- Setup and running -------------------------------------------------------

setup: ## Install toolchain (mise, if present) and fetch Rust + frontend deps
	@if command -v mise >/dev/null 2>&1 && [ -z "$(DEVSHELL_DIR)$(IN_NIX_SHELL)" ]; then mise trust && mise install; fi
	cd $(UI) && $(RUN) bun install
	$(RUN) cargo fetch

$(UI)/node_modules: $(UI)/package.json $(UI)/bun.lock
	cd $(UI) && $(RUN) bun install
	@touch $@

dev: ## Run the app in dev mode via scripts/dev.sh (ARGS=--new|--clone|--clean|--help)
	$(RUN) ./scripts/dev.sh $(ARGS)

run: dev ## Alias for `make dev`

build: ## Release build of the app bundle
	$(RUN) cargo tauri build $(ARGS)

kit: $(UI)/node_modules ## Build and check the documents block kit (src/ui/dist-kit/blocks.js)
	cd $(UI) && $(RUN) bun run build:kit

docs-dev: ## Run the docs site (site/) with hot reload
	cd site && $(RUN) bun install --frozen-lockfile && $(RUN) bun run dev

sidecar: ## Stage the debug CLI sidecar claudette-tauri needs to build
	$(RUN) scripts/stage-cli-sidecar.sh --profile debug
	@# tauri.conf.json points frontendDist at src/ui/dist; stub it so the crate
	@# builds without a full frontend build.
	@[ -f $(UI)/dist/index.html ] || { mkdir -p $(UI)/dist && echo '<html></html>' > $(UI)/dist/index.html; }

# --- Formatting and lint -----------------------------------------------------

fmt: $(UI)/node_modules ## Format Rust and auto-fix ESLint issues
	$(RUN) cargo fmt --all
	cd $(UI) && $(RUN) bunx eslint --fix .

fmt-check: ## Check Rust formatting (CI: Format)
	$(RUN) cargo fmt --all --check

lint: lint-rust lint-ui ## Clippy on the core crates + frontend lints

lint-rust: ## Clippy on claudette, -server, -cli with warnings denied (CI: Lint)
	$(RUN) cargo clippy $(CORE_CRATES) --all-targets --all-features -- -D warnings

lint-ui: $(UI)/node_modules ## CSS token check (CI: Frontend) + ESLint (not in CI)
	cd $(UI) && $(RUN) bun run lint:css
	cd $(UI) && $(RUN) bun run lint

# Warnings are reported, not denied: CI has never linted this crate and it carries
# existing clippy findings. Add `-- -D warnings` once those are fixed.
lint-tauri: sidecar ## Clippy on claudette-tauri (not in CI; reports, does not fail on warnings)
	$(RUN) cargo clippy -p claudette-tauri --all-targets

lint-mobile: ## Clippy on claudette-mobile, macOS only (CI: Mobile)
	$(RUN) cargo clippy -p claudette-mobile --all-targets --locked -- -D warnings

typecheck: $(UI)/node_modules ## TypeScript project build check; vitest does not type-check
	cd $(UI) && $(RUN) bunx tsc -b

# --- Tests ---------------------------------------------------------------------

test: test-rust test-ui ## Rust core tests + frontend tests

test-rust: ## Tests for claudette, -server, -cli (CI: Test; T=<filter>)
	$(RUN) cargo test $(CORE_CRATES) --all-features $(T)

test-ui: $(UI)/node_modules ## Frontend tests with vitest (CI: Frontend; T=<path or pattern>)
	cd $(UI) && $(RUN) bun run test $(T)

# --- Mobile front end (src/ui-mobile) ----------------------------------------------
# Separate from the desktop targets above: `lint-mobile` and `test-mobile` mean the
# claudette-mobile Rust crate. Not part of `make check` or CI yet (CI has no job for it).

UIM := src/ui-mobile

.PHONY: setup-ui-mobile typecheck-ui-mobile lint-ui-mobile test-ui-mobile build-ui-mobile check-ui-mobile

$(UIM)/node_modules: $(UIM)/package.json $(UIM)/bun.lock
	cd $(UIM) && $(RUN) bun install --frozen-lockfile
	@touch $@

setup-ui-mobile: $(UIM)/node_modules ## Install the mobile front end's dependencies

typecheck-ui-mobile: $(UIM)/node_modules ## TypeScript project build check for src/ui-mobile
	cd $(UIM) && $(RUN) bunx tsc -b

lint-ui-mobile: $(UIM)/node_modules ## Raw-colour check + ESLint for src/ui-mobile
	cd $(UIM) && $(RUN) bun run lint:css
	cd $(UIM) && $(RUN) bun run lint

test-ui-mobile: $(UIM)/node_modules ## vitest for src/ui-mobile (T=<path or pattern>)
	cd $(UIM) && $(RUN) bun run test $(T)

build-ui-mobile: $(UIM)/node_modules ## Production build of src/ui-mobile (tsc + vite)
	cd $(UIM) && $(RUN) bun run build

check-ui-mobile: typecheck-ui-mobile lint-ui-mobile test-ui-mobile build-ui-mobile ## All the src/ui-mobile checks

test-tauri: sidecar ## Tests for claudette-tauri (CI only compiles them; T=<filter>)
	$(RUN) cargo test -p claudette-tauri $(T)

test-mobile: ## Tests for claudette-mobile, macOS only (CI: Mobile)
	$(RUN) cargo test -p claudette-mobile --locked $(T)

coverage: ## Rust test coverage like CI: lcov.info + HTML report
	$(RUN) cargo llvm-cov $(CORE_CRATES) --all-features --lcov --output-path lcov.info
	$(RUN) cargo llvm-cov report --html
	$(RUN) cargo llvm-cov report
	@echo "lcov: lcov.info   html: target/llvm-cov/html/index.html"

# --- Aggregates ------------------------------------------------------------------

check: fmt-check lint typecheck test ## Everything CI checks on a PR, minus platform jobs

check-tauri: lint-tauri test-tauri ## The claudette-tauri checks CI skips

# --- Relay (relay/, Phoenix) ------------------------------------------------------
# The relay has its own targets and CI job (Relay); `make check` stays app-only.
# Tests need a local Postgres on localhost:5432 (user postgres); see relay/AGENTS.md.

relay-setup: ## Trust relay/mise.toml, fetch relay (Phoenix) deps, create its dev database
	@if command -v mise >/dev/null 2>&1 && [ -z "$(DEVSHELL_DIR)$(IN_NIX_SHELL)" ]; then cd $(RELAY) && mise trust && mise install; fi
	cd $(RELAY) && $(RUN) mix local.hex --force --if-missing
	cd $(RELAY) && $(RUN) mix deps.get
	cd $(RELAY) && $(RUN) mix ecto.setup

relay-check: ## Relay format check, warnings-as-errors compile, tests (CI: Relay; T=<test path>)
	cd $(RELAY) && $(RUN) mix format --check-formatted
	cd $(RELAY) && MIX_ENV=test $(RUN) mix compile --warnings-as-errors
	cd $(RELAY) && $(RUN) mix test --warnings-as-errors $(T)

relay-dev: ## Run the relay locally on PORT (default 4000)
	cd $(RELAY) && $(RUN) mix ecto.setup
	cd $(RELAY) && $(RUN) mix phx.server

# Run from relay/ so mise merges relay/mise.toml (Elixir) with the root file
# (Rust). RELAY_DIR=<path> runs another relay checkout (CI: Relay skew).
relay-e2e: ## End-to-end: a real relay on a throwaway DB, the Rust client and a headless host
	cd $(RELAY) && $(RUN) ../scripts/relay-e2e.sh

# --- iOS (src-mobile) ---------------------------------------------------------------
# macOS with Xcode only. The simulator targets need no signing identity;
# ios-archive signs with the team in APPLE_DEVELOPMENT_TEAM. src-mobile/gen/ is
# generated (gitignored); see src-mobile/README.md "Build for the iOS simulator".

.PHONY: ios-setup ios-init ios-sim-build ios-sim-run ios-archive ios-upload

ios-setup: ## iOS Rust targets + src/ui-mobile deps; checks xcodegen, cocoapods, libimobiledevice
	$(RUN) scripts/ios-sim.sh setup

ios-init: ## Regenerate src-mobile/gen/apple (the Xcode project) from tracked config
	$(RUN) scripts/ios-sim.sh init

ios-sim-build: ## Debug simulator build (runs ios-init if needed; IOS_BUILD_NUMBER=<n> optional)
	$(RUN) scripts/ios-sim.sh build

ios-sim-run: ## Install and launch the last simulator build (IOS_SIM_DEVICE="<simulator name>")
	$(RUN) scripts/ios-sim.sh run

ios-archive: ## Signed App Store Connect IPA (APPLE_DEVELOPMENT_TEAM=<team id> IOS_BUILD_NUMBER=<n>)
	$(RUN) scripts/ios-sim.sh archive

ios-upload: ## Upload the ios-archive IPA to TestFlight (APPLE_API_KEY, APPLE_API_ISSUER, APPLE_API_KEY_PATH)
	$(RUN) scripts/ios-sim.sh upload

# --- Android (src-mobile) -----------------------------------------------------------
# macOS or Linux with a JDK (17+) and the Android SDK; `android-setup` names any
# missing SDK package. The debug targets need no signing setup; android-release
# signs with the keystore in ANDROID_KEYSTORE_*. src-mobile/gen/ is generated
# (gitignored); see src-mobile/README.md "Build for Android".

.PHONY: android-setup android-init android-build android-run android-smoke android-smoke-lost-key android-release android-release-unsigned android-sign android-sign-test

android-setup: ## Android Rust targets + src/ui-mobile deps; checks the JDK, Android SDK and NDK
	$(RUN) scripts/android.sh setup

android-init: ## Regenerate src-mobile/gen/android (the Gradle project) from tracked config
	$(RUN) scripts/android.sh init

android-build: ## Debug APK (runs android-init if needed; ANDROID_TARGETS="aarch64 x86_64" optional)
	$(RUN) scripts/android.sh build

android-run: ## Install and launch the last debug APK on the connected emulator or phone (ANDROID_SERIAL=<device>)
	$(RUN) scripts/android.sh run

android-smoke: ## Install and launch, then fail unless the app shows, its QR scanner opens and nothing crashes (ARGS=release for the release APK)
	$(RUN) scripts/android.sh smoke $(ARGS)

android-smoke-lost-key: ## On a throwaway emulator (clears the app's data): the app recovers from a lost Keystore key (ARGS=release for the release APK)
	$(RUN) scripts/android.sh smoke-lost-key $(ARGS)

android-release: ## Signed release APK + AAB (ANDROID_BUILD_NUMBER=<n> and the ANDROID_KEYSTORE_* variables)
	$(RUN) scripts/android.sh release

android-release-unsigned: ## Only the build half of android-release: needs ANDROID_BUILD_NUMBER, no keystore
	$(RUN) scripts/android.sh release-unsigned

android-sign: ## Only the signing half: signs and checks what android-release-unsigned left
	$(RUN) scripts/android.sh sign

android-sign-test: ## Test the signing script and that android.yml keeps the secrets from the build (needs a JDK only)
	$(RUN) scripts/test-android-sign.sh
