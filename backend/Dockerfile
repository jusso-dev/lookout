# syntax=docker/dockerfile:1
#
# Lookout backend image: one binary (`lookout`) with `serve`, `worker`,
# `migrate` and `healthcheck` subcommands.
#
# Build context is `backend/`:
#   docker build -t lookout-backend backend/
#
# Base images are pinned by digest and updated by Dependabot. The Rust
# toolchain comes from the pinned builder image; rust-toolchain.toml is kept
# out of the build context (see .dockerignore) so rustup never downloads a
# different toolchain mid-build.

# ---- chef: Rust toolchain plus cargo-chef --------------------------------
FROM docker.io/lukemathwalker/cargo-chef:latest-rust-1.100.1-trixie@sha256:1bebc79cf26788bd85a5c38e202cd116427ef486257a2d1000c910bec777bcdd AS chef
WORKDIR /app
ENV CARGO_TERM_COLOR=never \
    CARGO_INCREMENTAL=0

# ---- planner: dependency recipe (changes only when manifests change) -----
FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

# ---- builder ---------------------------------------------------------------
FROM chef AS builder
# tini gives the runtime a proper PID 1 (signal forwarding, zombie reaping).
# The static build is copied into the distroless runtime below. The builder
# base is digest-pinned, which fixes the apt snapshot well enough here.
# hadolint ignore=DL3008
RUN apt-get update \
    && apt-get install -y --no-install-recommends tini \
    && rm -rf /var/lib/apt/lists/*
# Lower this on small hosts (for example a Raspberry Pi) to limit memory use:
#   docker build --build-arg CARGO_BUILD_JOBS=2 ...
# Must be `default` or a number: cargo rejects an empty CARGO_BUILD_JOBS.
ARG CARGO_BUILD_JOBS=default
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}
# Dependency layer: rebuilt only when Cargo.toml / Cargo.lock change.
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
# Application layer.
COPY . .
RUN cargo build --release --locked --bin lookout --bin lookoutctl \
    && install -D -m 0755 target/release/lookout /out/lookout \
    && install -D -m 0755 target/release/lookoutctl /out/lookoutctl \
    && install -d -m 0750 /out/screenshots

# ---- cli: distroless image for lookoutctl (#126) ---------------------------
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS cli

LABEL org.opencontainers.image.title="lookout-cli" \
      org.opencontainers.image.description="Lookout command-line client (lookoutctl)" \
      org.opencontainers.image.source="https://github.com/jusso-dev/lookout" \
      org.opencontainers.image.licenses="MIT"

COPY --from=builder /out/lookoutctl /usr/local/bin/lookoutctl

USER 10001:10001

ENTRYPOINT ["/usr/local/bin/lookoutctl"]

# ---- runtime ---------------------------------------------------------------
# distroless/cc: glibc, libgcc, CA certificates and tzdata. No shell, no
# package manager, no curl (health checks use `lookout healthcheck`).
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS runtime

LABEL org.opencontainers.image.title="lookout-backend" \
      org.opencontainers.image.description="Lookout API and worker (website change and defacement monitor)" \
      org.opencontainers.image.source="https://github.com/jusso-dev/lookout" \
      org.opencontainers.image.licenses="MIT"

COPY --from=builder /usr/bin/tini-static /usr/bin/tini
COPY --from=builder /out/lookout /usr/local/bin/lookout
COPY --from=builder --chown=10001:10001 /out/screenshots /data/screenshots

ENV LOOKOUT_BIND=0.0.0.0:8080 \
    LOOKOUT_LOG_FORMAT=json

# Image contract (Epic 17): uid/gid 10001, port 8080.
USER 10001:10001
EXPOSE 8080

# Checks the local HTTP listener. Compose overrides this to use /readyz for
# the api and disables it for the worker, which serves no HTTP.
HEALTHCHECK --interval=15s --timeout=5s --start-period=30s --retries=3 \
    CMD ["/usr/local/bin/lookout", "healthcheck"]

ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/lookout"]
CMD ["serve"]
