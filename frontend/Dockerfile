# syntax=docker/dockerfile:1
#
# Lookout web image: the Vite build served by unprivileged nginx on port 8080,
# with SPA fallback, security headers, a /api/ and /healthz proxy to the api
# service, and /config.json rendered from env at start.
#
# Build context is `frontend/`:
#   docker build -t lookout-web frontend/
#
# Base images are pinned by digest and updated by Dependabot.

# ---- deps: install from the lockfile only --------------------------------
FROM docker.io/library/node:24.24.0-alpine@sha256:deb5d6677935319519001805859a80efb24b45a7e9e291f574809f3b938eba6f AS deps
WORKDIR /app
ENV PNPM_HOME=/pnpm \
    PATH=/pnpm:$PATH \
    CI=true
COPY package.json pnpm-lock.yaml ./
# Install the exact pnpm named in package.json's packageManager field.
RUN npm install -g --no-fund --no-audit \
      "pnpm@$(node -p "require('./package.json').packageManager.split('@')[1].split('+')[0]")"
RUN --mount=type=cache,id=lookout-pnpm-store,target=/pnpm/store \
    pnpm config set store-dir /pnpm/store \
    && pnpm install --frozen-lockfile

# ---- build ------------------------------------------------------------------
FROM deps AS build
ARG LOOKOUT_BUILD_ID=docker
ENV LOOKOUT_BUILD_ID=${LOOKOUT_BUILD_ID}
COPY . .
RUN pnpm build \
    && find dist -name '*.map' -delete

# ---- runtime ----------------------------------------------------------------
FROM docker.io/nginxinc/nginx-unprivileged:1.31.7-alpine-slim@sha256:a8cb0f33d51fa107c96fd2bd3a71aaf564ec131e9d2bdf8700944f0ed8b170d7 AS runtime

LABEL org.opencontainers.image.title="lookout-web" \
      org.opencontainers.image.description="Lookout web UI (website change and defacement monitor)" \
      org.opencontainers.image.source="https://github.com/jusso-dev/lookout" \
      org.opencontainers.image.licenses="MIT"

USER root
# Pick up Alpine security fixes released after the base image was built, so
# the Trivy gate (fixable HIGH/CRITICAL) does not wait on an upstream rebuild.
# The layer cache keys this step on the base digest and the instruction text
# only, so without a changing stamp a cached layer keeps stale packages forever
# (#262). CI passes a per-run APK_UPGRADE_STAMP; locally, pass any new value
# (for example --build-arg APK_UPGRADE_STAMP="$(date +%s)") to refresh it.
# Drop the stock site and the stock template hooks: our own render script
# writes everything under /tmp so the root filesystem can be read-only.
ARG APK_UPGRADE_STAMP=""
# hadolint ignore=DL3017
RUN echo "apk upgrade stamp: ${APK_UPGRADE_STAMP:-none}" \
    && apk upgrade --no-cache \
    && rm -f /etc/nginx/conf.d/default.conf \
          /docker-entrypoint.d/10-listen-on-ipv6-by-default.sh \
          /docker-entrypoint.d/20-envsubst-on-templates.sh
COPY nginx/nginx.conf /etc/nginx/nginx.conf
COPY nginx/templates/ /etc/lookout/templates/
COPY --chmod=0755 nginx/40-lookout-render.sh /docker-entrypoint.d/40-lookout-render.sh
COPY --from=build /app/dist/ /usr/share/nginx/html/
RUN chmod -R a+rX /etc/nginx /etc/lookout /usr/share/nginx/html

# Runtime config defaults (see docs/self-hosting.md).
ENV LOOKOUT_WEB_API_UPSTREAM=http://api:8080 \
    LOOKOUT_WEB_API_BASE_URL=/api/v1 \
    NGINX_ENTRYPOINT_QUIET_LOGS=1

# Image contract (Epic 17): uid/gid 10001, port 8080. Only /tmp is written.
USER 10001:10001
EXPOSE 8080
STOPSIGNAL SIGQUIT

# nginx's own liveness; the UI handles an unreachable api itself.
HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
    CMD ["wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8080/nginx-health"]
