# Lookout developer and self-hosting shortcuts.
# Run `make help` for the list.

SHELL := bash
.SHELLFLAGS := -euo pipefail -c
.DEFAULT_GOAL := help

COMPOSE ?= docker compose
WEB_PORT ?= $(or $(LOOKOUT_WEB_PORT),8080)
SMOKE_URL ?= http://localhost:$(WEB_PORT)

.PHONY: help env up down logs ps build pull smoke clean dev backup restore \
        test test-backend test-frontend test-helm test-env test-env-down e2e e2e-cli contract-test load-test ai-eval \
        lint lint-backend lint-frontend lint-ci lint-shell lint-docker lint-docs audit \
        config-reference openapi ts-client changelog check-hardening docs

TEST_COMPOSE ?= $(COMPOSE) -f docker-compose.yml -f docker-compose.test.yml
DEV_COMPOSE ?= $(COMPOSE) -f docker-compose.yml -f docker-compose.dev.yml --profile dev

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

check-hardening: ## Check running api, worker and web are non-root, read-only and capability-free
	scripts/check-hardening.sh api worker web

backup: ## Back up the Postgres database to ./backups/ (see scripts/backup.sh)
	scripts/backup.sh

restore: ## Restore the Postgres database: make restore FILE=backups/lookout-....dump
	@test -n "$(FILE)" || { echo "usage: make restore FILE=backups/lookout-....dump"; exit 1; }
	scripts/restore.sh $(FILE)

# --- development -----------------------------------------------------------------

dev: ## Stack with Vite hot reload (:5173), api on 127.0.0.1:8081, backend rebuild on change
	$(DEV_COMPOSE) up --build --watch

test: test-backend test-frontend ## Run all unit and integration tests

test-backend: ## cargo test (integration tests need DATABASE_URL)
	cd backend && cargo test --locked

test-frontend: ## Vitest suite
	cd frontend && pnpm test

load-test: ## 10,000-watch scheduling load test (needs DATABASE_URL)
	cd backend && cargo run --release --example load_test

test-helm: ## Lint and validate the Helm chart with helm and kubeconform
	scripts/test-helm-chart.sh deploy/helm/lookout

ai-eval: ## Run on-demand AI prompt regression eval (excluded from default CI)
	cd backend && DATABASE_URL=$${DATABASE_URL:-postgres://unused} cargo run --example ai_eval -- --all-prompts

test-env: ## Start the stack plus the test services (webhook-echo, Mailpit, db on :55432)
	$(TEST_COMPOSE) up -d --build --wait

test-env-down: ## Stop the test stack and DELETE its volumes
	$(TEST_COMPOSE) down --volumes --remove-orphans

e2e: ## Smoke and alerting end-to-end checks (a fresh `make test-env`, or with LOOKOUT_TOKEN set)
	@if [ -n "$${LOOKOUT_TOKEN:-}" ]; then \
		scripts/smoke.sh $(SMOKE_URL) && scripts/e2e-alerting.sh $(SMOKE_URL); \
	else \
		SMOKE_SETUP=1 SMOKE_TOKEN_FILE=.e2e-token scripts/smoke.sh $(SMOKE_URL) && \
		LOOKOUT_TOKEN=$$(cat .e2e-token) scripts/e2e-alerting.sh $(SMOKE_URL); \
	fi

e2e-cli: ## CLI lookoutctl end-to-end checks against the test stack (needs LOOKOUT_TOKEN)
	scripts/e2e-cli.sh $(SMOKE_URL)

contract-test: ## OpenAPI 3.1 contract tests with Schemathesis against the test stack (needs LOOKOUT_TOKEN)
	scripts/contract-test.sh $(SMOKE_URL)

lint: lint-backend lint-frontend lint-ci lint-shell lint-docker ## Run every linter

lint-backend: ## rustfmt and clippy
	cd backend && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings

lint-frontend: ## eslint, prettier and tsc
	cd frontend && pnpm lint && pnpm typecheck

lint-ci: ## actionlint on GitHub workflows
	actionlint

lint-docker: ## hadolint on all Dockerfiles
	hadolint backend/Dockerfile frontend/Dockerfile browser/Dockerfile

lint-shell: ## shellcheck on scripts
	shellcheck scripts/*.sh
	shellcheck -s sh frontend/nginx/*.sh

audit: ## cargo-deny and pnpm audit
	cd backend && cargo deny --locked check
	cd frontend && pnpm audit --prod

# --- docs and releases -----------------------------------------------------------

config-reference: ## Regenerate docs/configuration.md from backend/src/config_reference.rs
	cd backend && LOOKOUT_UPDATE_CONFIG_REFERENCE=1 cargo test --locked --test config_reference

openapi: ## Regenerate docs/openapi.json from backend/src/api/openapi.rs
	cd backend && LOOKOUT_UPDATE_OPENAPI=1 cargo test --locked --test openapi

ts-client: ## Regenerate frontend/src/api/generated.ts from docs/openapi.json
	cd frontend && pnpm api:generate

changelog: ## Prepare a release: make changelog VERSION=0.2.0 (see docs/releasing.md)
	@test -n "$(VERSION)" || { echo "usage: make changelog VERSION=x.y.z"; exit 1; }
	scripts/release-prep.sh $(VERSION)

docs: ## Build the mdBook documentation site into ./book
	mdbook build

lint-docs: ## Build docs, check links (lychee) and en-AU spelling (cspell)
	mdbook build
	lychee --offline --config lychee.toml README.md SECURITY.md CONTRIBUTING.md CODE_OF_CONDUCT.md docs/ book/
	pnpm dlx --package=cspell@10.7.0 --package=@cspell/dict-en-au@1.1.34 cspell lint --no-progress --config cspell.json README.md SECURITY.md CONTRIBUTING.md CODE_OF_CONDUCT.md 'docs/**/*.md'
