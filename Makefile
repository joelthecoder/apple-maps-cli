.DEFAULT_GOAL := help
INSTALL_DIR ?= $(HOME)/.local/bin
LIBEXEC := $(abspath $(INSTALL_DIR)/../libexec/apple-maps)
BIN := target/release/apple-maps
BRIDGE := $(BIN)-bridge
SWIFT := xcrun swiftc -parse-as-library -warnings-as-errors -target "$$(uname -m)-apple-macosx26.0"
FIXTURE := target/fixture/libexec/apple-maps/apple-maps-bridge
export CARGO_TARGET_DIR := $(CURDIR)/target
ifeq ($(shell uname -s),Darwin)
RUNNER := CARGO_TARGET_$(shell rustc -vV | awk '/^host:/ {print toupper($$2)}' | tr - _)_RUNNER=./scripts/test-runner.sh
endif

.PHONY: help all build check lint format test install verify smoke
help: ## Show make targets
	@awk 'BEGIN {FS=":.*## "} /^[[:alnum:]-]+:.*## / {printf "  %-12s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

all: check build ## Check and build

build: ## Build and sign both release executables
	cargo build --release --locked
	$(SWIFT) -O native/*.swift -o $(BRIDGE)
	sh scripts/sign.sh $(BIN) $(BRIDGE)

format: ## Format Rust and Swift
	cargo fmt
	xcrun swift format --in-place native/*.swift tests/*.swift

lint: ## Check formatting and lint
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings
	swift format lint --strict native/*.swift tests/*.swift

.PHONY: ci rust-test
rust-test: ## Run the Rust tests with synthetic data
	$(RUNNER) cargo test --locked

ci: lint rust-test ## Check Swift syntax and run portable CLI tests
	swiftc -frontend -parse native/*.swift tests/*.swift
	cargo build --locked
ifeq ($(shell uname -s),Darwin)
	sh scripts/sign.sh target/debug/apple-maps
endif
	python3 tests/cli.py target/debug/apple-maps --portable

test: rust-test target/maps-library-tests ## Run signed tests with isolated fixtures
	target/maps-library-tests

target/maps-library-tests: native/MapsLibrary.swift tests/MapsLibraryTests.swift
	mkdir -p target
	$(SWIFT) native/MapsLibrary.swift tests/MapsLibraryTests.swift -o target/maps-library-tests
	sh scripts/sign.sh target/maps-library-tests

.PHONY: fixture
fixture: build target/maps-library-tests ## Build a signed CLI with a test-only Maps writer
	mkdir -p target/fixture/bin $(dir $(FIXTURE))
	$(SWIFT) -D FIXTURE -O native/*.swift -o $(FIXTURE)
	sh scripts/sign.sh $(FIXTURE)
	install -m 755 $(BIN) target/fixture/bin/apple-maps

check: lint test fixture ## Lint, test and check the signed CLI offline
	python3 tests/cli.py $(BIN)

install: build ## Install the CLI and native bridge
	mkdir -p "$(INSTALL_DIR)" "$(LIBEXEC)"
	install -m 755 "$(BRIDGE)" "$(LIBEXEC)/apple-maps-bridge"
	install -m 755 "$(BIN)" "$(INSTALL_DIR)/apple-maps"
	$(MAKE) verify

verify: ## Verify installed signatures and bridge
	/usr/bin/codesign --verify --strict "$(LIBEXEC)/apple-maps-bridge"
	/usr/bin/codesign --verify --strict "$(INSTALL_DIR)/apple-maps"
	"$(INSTALL_DIR)/apple-maps" doctor

smoke: fixture ## Run live requests for public Calgary landmarks
	python3 tests/cli.py $(BIN) --live

.PHONY: validate
validate: fixture ## Validate offline and live results against the schema (requires uv)
	uv run --no-project --with jsonschema python tests/cli.py $(BIN) --validate
	uv run --no-project --with jsonschema python tests/cli.py $(BIN) --validate --live
