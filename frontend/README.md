# Lookout web UI

React, Vite and strict TypeScript. See [docs/frontend.md](../docs/frontend.md) for the architecture, runtime config, tokens and testing approach, and [docs/accessibility.md](../docs/accessibility.md) for the accessibility checklist.

```sh
corepack enable
pnpm install
pnpm dev        # http://localhost:5173, proxies /api to http://localhost:8080
pnpm lint && pnpm typecheck && pnpm test && pnpm build
```

The production build goes to `dist/`. The container image (nginx) and its `/config.json` generation are defined in the frontend Dockerfile.
