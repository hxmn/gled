# Development shortcuts for gled. Each target wraps a cargo command or script from AGENTS.md.
# Usage: make <target> [ARGS="..."] [PREFIX=/usr/local] [COMPLETIONS_SHELL=zsh] [NO_COMPLETIONS=1]

CARGO  ?= cargo
ARGS   ?= --help
PREFIX ?=
BIN    := $(if $(PREFIX),$(PREFIX)/bin,$(or $(CARGO_HOME),$(HOME)/.cargo)/bin)/gled

.DEFAULT_GOAL := help
.PHONY: help build install completions run test lint fmt check e2e e2e-stop clean

help: ## List targets
	@grep -E '^[a-z0-9-]+:.*## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*## "}; {printf "  %-12s %s\n", $$1, $$2}'

build: ## Build the release binary (target/release/gled)
	$(CARGO) build --release --locked

install: ## Install gled into ~/.cargo/bin (or PREFIX/bin) and its completions for your shell
	$(CARGO) install --path . --locked $(if $(PREFIX),--root $(PREFIX))
	@$(if $(NO_COMPLETIONS),true,scripts/install-completions.sh "$(BIN)")

completions: ## Install shell completions for your login shell (or COMPLETIONS_SHELL=bash|zsh|fish)
	@scripts/install-completions.sh "$(if $(wildcard $(BIN)),$(BIN),gled)"

run: ## Run gled from source: make run ARGS="status --offline"
	$(CARGO) run --quiet -- $(ARGS)

test: ## Run the test suite (offline; e2e excluded)
	$(CARGO) test --all-features

lint: ## Check formatting and run clippy with warnings as errors
	$(CARGO) fmt --all --check
	$(CARGO) clippy --all-targets --all-features -- -D warnings

fmt: ## Format the code
	$(CARGO) fmt --all

check: ## Everything that must pass before a commit (scripts/check.sh)
	scripts/check.sh

e2e: ## Start the throwaway GitLab and run the e2e tests (needs Docker, ~4 GB RAM)
	scripts/e2e-gitlab.sh up
	@test -f target/e2e/gitlab.env || scripts/e2e-gitlab.sh token
	GLED_E2E=1 $(CARGO) test --test e2e -- --ignored --test-threads=1

e2e-stop: ## Stop the e2e GitLab and runner containers (data kept)
	scripts/e2e-gitlab.sh stop

clean: ## Remove build artifacts
	$(CARGO) clean
