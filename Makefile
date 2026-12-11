# Lookout developer and self-hosting shortcuts.
# Run `make help` for the list.

SHELL := bash
.SHELLFLAGS := -euo pipefail -c
.DEFAULT_GOAL := help

COMPOSE ?= docker compose
WEB_PORT ?= $(or $(LOOKOUT_WEB_PORT),8080)
SMOKE_URL ?= http://localhost:$(WEB_PORT)

.PHONY: help env up down logs ps build pull smoke clean \
        test test-backend test-frontend lint lint-backend lint-frontend \
        lint-ci lint-shell audit

help: ## Show this help
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z_-]+:.*## / {printf "  \033[36m%-15s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

env: ## Create .env from .env.example with a random Postgres password and secret key (never overwrites)
	@if [ -f .env ]; then echo ".env already exists; leaving it alone"; exit 0; fi; \
	pw=$$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n'); \
	key=$$(head -c 32 /dev/urandom | base64 | tr -d '\n'); \
	umask 077; \
	sed -e "s|^POSTGRES_PASSWORD=.*|POSTGRES_PASSWORD=$$pw|" \
	    -e "s|^LOOKOUT_SECRET_KEY=.*|LOOKOUT_SECRET_KEY=$$key|" .env.example > .env; \
	echo "wrote .env (mode 600) with a random POSTGRES_PASSWORD and LOOKOUT_SECRET_KEY"

# --- stack ---------------------------------------------------------------------

up: ## Build and start the stack, waiting until healthy
	$(COMPOSE) up -d --build --wait

down: ## Stop the stack (keeps the database volume)
	$(COMPOSE) down

logs: ## Follow logs from all services
	$(COMPOSE) logs -f --tail=200

ps: ## Show service status and health
	$(COMPOSE) ps

build: ## Build both images
	$(COMPOSE) build

pull: ## Pull published images for LOOKOUT_VERSION
	$(COMPOSE) pull

smoke: ## Smoke test the running stack (see scripts/smoke.sh)
	scripts/smoke.sh $(SMOKE_URL)

clean: ## Stop the stack and DELETE the database volume
	@read -r -p "This deletes all Lookout data in the pgdata volume. Type 'yes' to continue: " ans; \
	if [ "$$ans" = yes ]; then $(COMPOSE) down -v --remove-orphans; else echo "aborted"; fi

# --- development -----------------------------------------------------------------

test: test-backend test-frontend ## Run all unit and integration tests

test-backend: ## cargo test (integration tests need DATABASE_URL)
	cd backend && cargo test --locked

test-frontend: ## Vitest suite
	cd frontend && pnpm test

lint: lint-backend lint-frontend lint-ci lint-shell ## Run every linter

lint-backend: ## rustfmt and clippy
	cd backend && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings

lint-frontend: ## eslint, prettier and tsc
	cd frontend && pnpm lint && pnpm typecheck

lint-ci: ## actionlint on GitHub workflows
	actionlint

lint-shell: ## shellcheck on scripts
	shellcheck scripts/*.sh
	shellcheck -s sh frontend/nginx/*.sh

audit: ## cargo-deny and pnpm audit
	cd backend && cargo deny --locked check
	cd frontend && pnpm audit --prod
