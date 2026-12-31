# v2ray-rs Workspace Makefile
# Rust workspace build automation with per-crate targets

# =============================================================================
# Variables
# =============================================================================

CARGO := cargo
CARGO_FLAGS ?=
RUSTFLAGS ?=

# Test runs are bounded: cargo test has no timeout of its own and defaults to
# one thread per core, which starves a laptop running the GUI alongside.
TEST_TIMEOUT ?= 5m
TEST_THREADS ?= 4
TEST := timeout $(TEST_TIMEOUT) $(CARGO) test
TEST_ARGS := -- --test-threads=$(TEST_THREADS)

# Colors for output
BLUE := \033[34m
GREEN := \033[32m
YELLOW := \033[33m
RED := \033[31m
RESET := \033[0m

# Crate names
CORE := v2ray-rs-core
UI := v2ray-rs-ui
TRAY := v2ray-rs-tray
PROCESS := v2ray-rs-process
SUBSCRIPTION := v2ray-rs-subscription
NETCTL := v2ray-rs-netctl
RUN := v2ray-rs-run
TUN_SESSION := v2ray-rs-tun-session
ANTIDPI := v2ray-rs-antidpi
PROTOCOL := v2ray-rs-protocol
DAEMON := v2ray-rs-daemon
CLI := v2ray-rs-cli

# =============================================================================
# Default Target
# =============================================================================

.PHONY: default

default: check build test

# =============================================================================
# Build Targets
# =============================================================================

.PHONY: build build-dev \
        build-core build-ui build-tray build-process build-subscription \
        build-netctl build-run build-tun-session build-antidpi \
        build-protocol build-daemon build-cli

build:
	@printf "$(BLUE)Building release...$(RESET)\n"
	$(CARGO) build --release $(CARGO_FLAGS)

build-dev:
	@printf "$(BLUE)Building debug...$(RESET)\n"
	$(CARGO) build $(CARGO_FLAGS)

build-core:
	@printf "$(BLUE)Building core crate...$(RESET)\n"
	$(CARGO) build -p $(CORE) --release $(CARGO_FLAGS)

build-ui:
	@printf "$(BLUE)Building UI crate...$(RESET)\n"
	$(CARGO) build -p $(UI) --release $(CARGO_FLAGS)

build-tray:
	@printf "$(BLUE)Building tray crate...$(RESET)\n"
	$(CARGO) build -p $(TRAY) --release $(CARGO_FLAGS)

build-process:
	@printf "$(BLUE)Building process crate...$(RESET)\n"
	$(CARGO) build -p $(PROCESS) --release $(CARGO_FLAGS)

build-subscription:
	@printf "$(BLUE)Building subscription crate...$(RESET)\n"
	$(CARGO) build -p $(SUBSCRIPTION) --release $(CARGO_FLAGS)

build-netctl:
	@printf "$(BLUE)Building netctl crate...$(RESET)\n"
	$(CARGO) build -p $(NETCTL) --release $(CARGO_FLAGS)

build-run:
	@printf "$(BLUE)Building run crate...$(RESET)\n"
	$(CARGO) build -p $(RUN) --release $(CARGO_FLAGS)

build-tun-session:
	@printf "$(BLUE)Building tun-session crate...$(RESET)\n"
	$(CARGO) build -p $(TUN_SESSION) --release $(CARGO_FLAGS)

build-antidpi:
	@printf "$(BLUE)Building antidpi crate...$(RESET)\n"
	$(CARGO) build -p $(ANTIDPI) --release $(CARGO_FLAGS)

build-protocol:
	@printf "$(BLUE)Building protocol crate...$(RESET)\n"
	$(CARGO) build -p $(PROTOCOL) --release $(CARGO_FLAGS)

build-daemon:
	@printf "$(BLUE)Building daemon crate...$(RESET)\n"
	$(CARGO) build -p $(DAEMON) --release $(CARGO_FLAGS)

build-cli:
	@printf "$(BLUE)Building cli crate...$(RESET)\n"
	$(CARGO) build -p $(CLI) --release $(CARGO_FLAGS)

# =============================================================================
# Check Targets
# =============================================================================

.PHONY: check check-all clippy fmt fmt-fix

check:
	@printf "$(BLUE)Running cargo check...$(RESET)\n"
	$(CARGO) check --workspace $(CARGO_FLAGS)

check-all:
	@printf "$(BLUE)Running cargo check (all targets)...$(RESET)\n"
	$(CARGO) check --workspace --all-targets $(CARGO_FLAGS)

clippy:
	@printf "$(BLUE)Running clippy...$(RESET)\n"
	$(CARGO) clippy --locked --workspace --all-targets --all-features $(CARGO_FLAGS) -- -D warnings
	$(CARGO) clippy --locked -p $(UI) --all-targets $(CARGO_FLAGS) -- -D warnings
	$(CARGO) clippy --locked -p $(UI) --all-targets --no-default-features --features gtk-ui,geodata-fetch $(CARGO_FLAGS) -- -D warnings
	$(CARGO) clippy --locked -p $(UI) --all-targets --no-default-features --features gpui-ui $(CARGO_FLAGS) -- -D warnings
	$(CARGO) clippy --locked -p $(UI) --all-targets --no-default-features --features gtk-ui $(CARGO_FLAGS) -- -D warnings
	$(CARGO) clippy --locked -p $(UI) --all-targets --no-default-features $(CARGO_FLAGS) -- -D warnings
	$(CARGO) clippy --locked -p $(CORE) --all-targets --no-default-features $(CARGO_FLAGS) -- -D warnings

fmt:
	@printf "$(BLUE)Checking formatting...$(RESET)\n"
	$(CARGO) fmt -- --check

fmt-fix:
	@printf "$(GREEN)Auto-fixing formatting...$(RESET)\n"
	$(CARGO) fmt

# =============================================================================
# Test Targets
# =============================================================================

.PHONY: test test-core test-ui test-tray test-process test-subscription \
        test-netctl test-run test-tun-session test-antidpi test-installers \
        test-qualification test-watch \
        test-protocol test-daemon test-cli test-services test-sysv-init

test:
	@printf "$(BLUE)Running all tests...$(RESET)\n"
	$(TEST) --workspace --all-targets $(CARGO_FLAGS) $(TEST_ARGS)

test-core:
	@printf "$(BLUE)Testing core crate...$(RESET)\n"
	$(TEST) -p $(CORE) $(CARGO_FLAGS) $(TEST_ARGS)

test-ui:
	@printf "$(BLUE)Testing UI crate...$(RESET)\n"
	$(TEST) -p $(UI) $(CARGO_FLAGS) $(TEST_ARGS)

test-tray:
	@printf "$(BLUE)Testing tray crate...$(RESET)\n"
	$(TEST) -p $(TRAY) $(CARGO_FLAGS) $(TEST_ARGS)

test-process:
	@printf "$(BLUE)Testing process crate...$(RESET)\n"
	$(TEST) -p $(PROCESS) $(CARGO_FLAGS) $(TEST_ARGS)

test-subscription:
	@printf "$(BLUE)Testing subscription crate...$(RESET)\n"
	$(TEST) -p $(SUBSCRIPTION) $(CARGO_FLAGS) $(TEST_ARGS)

test-netctl:
	@printf "$(BLUE)Testing netctl crate...$(RESET)\n"
	$(TEST) -p $(NETCTL) $(CARGO_FLAGS) $(TEST_ARGS)

test-run:
	@printf "$(BLUE)Testing run crate...$(RESET)\n"
	$(TEST) -p $(RUN) $(CARGO_FLAGS) $(TEST_ARGS)

test-tun-session:
	@printf "$(BLUE)Testing tun-session crate...$(RESET)\n"
	$(TEST) -p $(TUN_SESSION) $(CARGO_FLAGS) $(TEST_ARGS)

test-antidpi:
	@printf "$(BLUE)Testing antidpi crate...$(RESET)\n"
	$(TEST) -p $(ANTIDPI) $(CARGO_FLAGS) $(TEST_ARGS)

test-protocol:
	@printf "$(BLUE)Testing protocol crate...$(RESET)\n"
	$(TEST) -p $(PROTOCOL) $(CARGO_FLAGS) $(TEST_ARGS)

test-daemon:
	@printf "$(BLUE)Testing daemon crate...$(RESET)\n"
	$(TEST) -p $(DAEMON) $(CARGO_FLAGS) $(TEST_ARGS)

test-cli:
	@printf "$(BLUE)Testing cli crate...$(RESET)\n"
	$(CARGO) build -p $(DAEMON) $(CARGO_FLAGS)
	$(TEST) -p $(CLI) $(CARGO_FLAGS) $(TEST_ARGS)

test-services:
	@printf "$(BLUE)Testing service assets...$(RESET)\n"
	scripts/test-services.sh

test-sysv-init:
	@printf "$(BLUE)Testing SysV init script...$(RESET)\n"
	scripts/test-sysv-init.sh

test-installers:
	@printf "$(BLUE)Testing release installers...$(RESET)\n"
	scripts/test-installers.sh
	scripts/test-arch-hook.sh
	scripts/test-arch-hook-namespace.sh
	scripts/test-deb-hooks.sh
	scripts/test-deb-hook-namespace.sh

test-qualification:
	@printf "$(BLUE)Testing release qualification gate...$(RESET)\n"
	scripts/test-qualification.sh

test-watch:
	@printf "$(YELLOW)Running tests in watch mode (requires cargo-watch)...$(RESET)\n"
	$(CARGO) watch -x test

# =============================================================================
# Clean Target
# =============================================================================

.PHONY: clean

clean:
	@printf "$(YELLOW)Cleaning build artifacts...$(RESET)\n"
	$(CARGO) clean
	rm -rf dist

# =============================================================================
# Run Targets
# =============================================================================

.PHONY: run run-dev

run:
	@printf "$(GREEN)Running UI application...$(RESET)\n"
	$(CARGO) run -p $(UI) --release $(CARGO_FLAGS)

run-dev:
	@printf "$(GREEN)Running UI application (dev mode, no tray, separate data)...$(RESET)\n"
	$(CARGO) run -p $(UI) $(CARGO_FLAGS) -- --profile development

# =============================================================================
# Documentation Targets
# =============================================================================

.PHONY: doc doc-open

doc:
	@printf "$(BLUE)Generating documentation...$(RESET)\n"
	$(CARGO) doc --workspace --no-deps $(CARGO_FLAGS)

doc-open:
	@printf "$(GREEN)Generating and opening documentation...$(RESET)\n"
	$(CARGO) doc --workspace --no-deps --open $(CARGO_FLAGS)

# =============================================================================
# Lint/Quality Targets
# =============================================================================

.PHONY: lint fix

lint: fmt clippy
	@printf "$(GREEN)Lint checks complete.$(RESET)\n"

fix:
	@printf "$(GREEN)Auto-fixing code issues...$(RESET)\n"
	$(CARGO) fix --workspace --allow-staged --allow-dirty $(CARGO_FLAGS)
	$(CARGO) fmt
	$(CARGO) clippy --workspace --all-targets --all-features --fix --allow-staged --allow-dirty $(CARGO_FLAGS) -- -D warnings

# =============================================================================
# Release Target
# =============================================================================

.PHONY: release dist deb

# `target-cpu=native` is deliberately absent: this profile also feeds `dist`,
# and a native build is not portable off the machine that produced it.
release:
	@printf "$(GREEN)Building optimized release...$(RESET)\n"
	$(CARGO) build --release $(CARGO_FLAGS)

# Mirrors the CI tarball. The helpers are built static against musl; the GUI
# ships the GPUI frontend and inherits this host's glibc, so a tarball produced
# here is only portable to hosts at least as new.
dist: VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
dist:
	@printf "$(BLUE)Building dist artifacts for $(VERSION)...$(RESET)\n"
	$(CARGO) build --release --locked -p v2ray-rs-ui -p v2ray-rs-daemon -p v2ray-rs-cli
	@if ! readelf_out=$$(readelf -d target/release/v2ray-rs-ui); then \
		printf "$(RED)readelf -d failed for v2ray-rs-ui; the ELF is broken or unreadable$(RESET)\n" >&2; \
		exit 1; \
	elif printf '%s\n' "$$readelf_out" | grep -qiE 'libgtk-4|libadwaita'; then \
		printf "$(RED)v2ray-rs-ui unexpectedly links GTK/libadwaita$(RESET)\n" >&2; \
		printf '%s\n' "$$readelf_out" >&2; \
		exit 1; \
	fi
	$(CARGO) build --release --locked --target x86_64-unknown-linux-musl \
		-p v2ray-rs-netctl -p v2ray-rs-run -p v2ray-rs-antidpi
	scripts/stage-dist.sh \
		--version "$(VERSION)" \
		--ui target/release/v2ray-rs-ui \
		--netctl target/x86_64-unknown-linux-musl/release/v2ray-rs-netctl \
		--run target/x86_64-unknown-linux-musl/release/v2ray-rs-run \
		--antidpi target/x86_64-unknown-linux-musl/release/v2ray-rs-antidpi \
		--daemon target/release/v2ray-rsd \
		--cli target/release/v2ray-rsctl \
		--out dist
	tar -C dist -czf dist/v2ray-rs-x86_64-linux.tar.gz \
		"v2ray-rs-$(VERSION)-x86_64-linux"
	cd dist && sha256sum -b v2ray-rs-x86_64-linux.tar.gz \
		> v2ray-rs-x86_64-linux.tar.gz.sha256
	@printf "$(GREEN)dist/v2ray-rs-x86_64-linux.tar.gz$(RESET)\n"

deb: VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
deb: dist
	@printf "$(BLUE)Building Debian package for $(VERSION)...$(RESET)\n"
	scripts/build-deb.sh \
		--tarball dist/v2ray-rs-x86_64-linux.tar.gz \
		--version "$(VERSION)" \
		--out dist
	@printf "$(GREEN)dist/v2ray-rs-amd64.deb$(RESET)\n"

# =============================================================================
# Help Target
# =============================================================================

.PHONY: help

help:
	@printf "$(GREEN)v2ray-rs Workspace Makefile$(RESET)\n"
	@echo ""
	@printf "$(BLUE)Default:$(RESET)\n"
	@echo "  make                Run check, build, and test"
	@echo ""
	@printf "$(BLUE)Build:$(RESET)\n"
	@echo "  make build          Release build"
	@echo "  make build-dev      Debug build"
	@echo "  make build-core     Build core crate"
	@echo "  make build-ui       Build UI crate"
	@echo "  make build-tray     Build tray crate"
	@echo "  make build-process  Build process crate"
	@echo "  make build-subscription Build subscription crate"
	@echo "  make build-netctl   Build netctl crate"
	@echo "  make build-run      Build run crate"
	@echo "  make build-tun-session Build tun-session crate"
	@echo "  make build-antidpi  Build antidpi crate"
	@echo "  make build-protocol Build protocol crate"
	@echo "  make build-daemon   Build daemon crate"
	@echo "  make build-cli      Build cli crate"
	@echo ""
	@printf "$(BLUE)Check:$(RESET)\n"
	@echo "  make check          Run cargo check"
	@echo "  make check-all      Check all targets including tests"
	@echo "  make clippy         Run locked clippy across all feature combinations"
	@echo "  make fmt            Check formatting"
	@echo "  make fmt-fix        Auto-fix formatting"
	@echo ""
	@printf "$(BLUE)Test:$(RESET)\n"
	@echo "  make test           Run all tests"
	@echo "  make test-core      Test core crate"
	@echo "  make test-ui        Test UI crate"
	@echo "  make test-tray      Test tray crate"
	@echo "  make test-process   Test process crate"
	@echo "  make test-subscription Test subscription crate"
	@echo "  make test-netctl    Test netctl crate"
	@echo "  make test-run       Test run crate"
	@echo "  make test-tun-session Test tun-session crate"
	@echo "  make test-antidpi   Test antidpi crate"
	@echo "  make test-protocol  Test protocol crate"
	@echo "  make test-daemon    Test daemon crate"
	@echo "  make test-cli       Test cli crate"
	@echo "  make test-services  Test service assets"
	@echo "  make test-sysv-init Test SysV init script"
	@echo "  make test-installers Test release installers"
	@echo "  make test-qualification Test release qualification gate"
	@echo "  make test-watch     Run tests in watch mode"
	@echo ""
	@printf "$(BLUE)Run:$(RESET)\n"
	@echo "  make run            Run the UI application"
	@echo "  make run-dev        Run in dev mode (no tray, separate data)"
	@echo ""
	@printf "$(BLUE)Documentation:$(RESET)\n"
	@echo "  make doc            Generate documentation"
	@echo "  make doc-open       Generate and open docs"
	@echo ""
	@printf "$(BLUE)Quality:$(RESET)\n"
	@echo "  make lint           Run clippy + fmt check"
	@echo "  make fix            Auto-fix clippy and fmt issues"
	@echo "  make clean          Clean build artifacts"
	@echo ""
	@printf "$(BLUE)Release:$(RESET)\n"
	@echo "  make release        Build optimized release"
	@echo "  make dist           Build the release tarball + checksum into dist/"
	@echo "  make deb            Build the Debian amd64 package + checksum into dist/"
	@echo ""
	@printf "$(BLUE)Help:$(RESET)\n"
	@echo "  make help           Show this help message"
	@echo ""
	@printf "$(YELLOW)Environment Variables:$(RESET)\n"
	@echo "  CARGO_FLAGS         Additional flags for cargo"
	@echo "  RUSTFLAGS           Additional flags for rustc"
	@echo "  TEST_TIMEOUT        Timeout per cargo test invocation (default: 5m)"
	@echo "  TEST_THREADS        Test thread cap (default: 4)"
