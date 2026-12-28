# Development tasks for gled. Each target calls a cargo command or a script.
# Usage: make <target> [ARGS="..."] [PREFIX=/usr/local] [COMPLETIONS_SHELL=zsh] [NO_COMPLETIONS=1]

CARGO  ?= cargo
ARGS   ?= --help
PREFIX ?=
BIN    := $(if $(PREFIX),$(PREFIX)/bin,$(or $(CARGO_HOME),$(HOME)/.cargo)/bin)/gled
E2E    := GLED_E2E=1 $(CARGO) test --test e2e -- --ignored --test-threads=1

.DEFAULT_GOAL := help
.PHONY: help setup build format lint test test-all e2e e2e-all e2e-up e2e-stop check run install \
	completions docs docs-build clean

help: ## List targets
	@grep -E '^[a-z0-9-]+:.*## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*## "}; {printf "  %-12s %s\n", $$1, $$2}'

setup: ## Install the development tools (needs rustup and uv; e2e also needs Docker)
	rustup component add rustfmt clippy
	$(CARGO) install --locked cargo-deny cargo-insta
	uv python install 3.15

build: ## Build the release binary (target/release/gled)
	$(CARGO) build --release --locked

format: ## Format the code
	$(CARGO) fmt --all

lint: ## Check formatting and clippy (warnings are errors)
	$(CARGO) fmt --all --check
	$(CARGO) clippy --all-targets --all-features -- -D warnings

test: ## Run the offline test suite (under 1 minute)
	$(CARGO) test --all-features

test-all: ## Run the offline test suite with 40 times as many property test cases
	PROPTEST_CASES=10000 $(CARGO) test --all-features

e2e: e2e-up ## Run the e2e tests against a throwaway GitLab (under 3 minutes once it is up)
	$(E2E)

e2e-all: e2e-up ## Run all e2e tests (today the same ones: the whole suite fits the budget)
	$(E2E)

e2e-up: ## Start the throwaway GitLab (needs Docker and ~4 GB RAM; minutes on first start)
	scripts/e2e-gitlab.py up
	@test -f target/e2e/gitlab.env || scripts/e2e-gitlab.py token

e2e-stop: ## Stop the e2e GitLab and runner containers (data kept)
	scripts/e2e-gitlab.py stop

check: ## Everything that must pass before a commit
	scripts/check.py

run: ## Run gled from source: make run ARGS="status --offline"
	$(CARGO) run --quiet -- $(ARGS)

install: ## Install gled into ~/.cargo/bin (or PREFIX/bin) and its completions for your shell
	$(CARGO) install --path . --locked $(if $(PREFIX),--root $(PREFIX))
	@$(if $(NO_COMPLETIONS),true,scripts/install-completions.py "$(BIN)")

completions: ## Install shell completions for your login shell (or COMPLETIONS_SHELL=bash|zsh|fish)
	@scripts/install-completions.py "$(if $(wildcard $(BIN)),$(BIN),gled)"

docs: ## Build the API docs and open them in a browser
	$(CARGO) doc --no-deps --open

docs-build: ## Build the API docs
	$(CARGO) doc --no-deps

clean: ## Remove build artifacts
	$(CARGO) clean
