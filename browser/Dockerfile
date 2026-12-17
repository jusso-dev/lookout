# syntax=docker/dockerfile:1
#
# Lookout browser sidecar image (#96, #101):
# Headless Chromium service for optional visual & screenshot comparison.
#
# Base image pins Playwright v1.66.0 and its Chromium binary by digest so
# screenshots stay deterministic across deployments. Runs non-root (10001:10001)
# with no shared volumes or host ports.
#
# Build context is `browser/`:
#   docker build -t lookout-browser browser/

FROM mcr.microsoft.com/playwright:v1.66.0-noble@sha256:34fd38488e4367bb217f88795119f8f07eb2822ee8684d7f24d3430945319bbe

LABEL org.opencontainers.image.title="lookout-browser" \
      org.opencontainers.image.description="Lookout optional headless browser sidecar for visual comparison" \
      org.opencontainers.image.source="https://github.com/jusso-dev/lookout" \
      org.opencontainers.image.licenses="MIT"

WORKDIR /app

# Create non-root uid/gid 10001 matching Lookout's image contract and ensure
# the preinstalled Playwright browsers are readable by it.
RUN groupadd --gid 10001 lookout \
    && useradd --uid 10001 --gid 10001 --no-create-home --shell /usr/sbin/nologin lookout \
    && mkdir -p /app \
    && chown -R 10001:10001 /app

# Install only the production dependency matching the pinned base image.
COPY package.json pnpm-lock.yaml ./
RUN corepack enable \
    && pnpm install --prod --frozen-lockfile \
    && rm -rf /root/.local/share/pnpm /root/.cache

COPY src ./src

ENV NODE_ENV=production \
    LOOKOUT_BROWSER_BIND=0.0.0.0:3000 \
    HOME=/tmp \
    XDG_CACHE_HOME=/tmp/.cache \
    XDG_CONFIG_HOME=/tmp/.config

USER 10001:10001
EXPOSE 3000

HEALTHCHECK --interval=15s --timeout=5s --start-period=15s --retries=3 \
    CMD ["node", "-e", "fetch('http://127.0.0.1:3000/healthz').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))"]

CMD ["node", "src/index.mjs"]
