import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, type RenderOptions } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactElement, ReactNode } from "react";
import { createMemoryRouter, MemoryRouter, RouterProvider } from "react-router";
import { createApiClient } from "../api/client";
import { ApiContext } from "../api/context";
import { createEndpoints } from "../api/endpoints";
import { ToastProvider } from "../components/Toast";
import { ConfigContext, DEFAULT_CONFIG, type RuntimeConfig } from "../config";
import { routes } from "../routes";
import { ThemeProvider } from "../theme/ThemeProvider";
import { keys } from "../api/keys";
import { db } from "./db";

/**
 * The session is seeded from the mock db, so pages render without waiting
 * on `/auth/session` (set `db.session` before rendering to change it).
 */
export function testQueryClient() {
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false, staleTime: Infinity, gcTime: Infinity },
      mutations: { retry: false },
    },
  });
  client.setQueryData(keys.session(), structuredClone(db.session));
  return client;
}

interface Providers {
  config?: Partial<RuntimeConfig>;
  queryClient?: QueryClient;
}

function Wrapper({ children, config, queryClient }: Providers & { children: ReactNode }) {
  const cfg = { ...DEFAULT_CONFIG, ...config };
  const api = createEndpoints(createApiClient(cfg.apiBaseUrl));
  return (
    <ConfigContext value={cfg}>
      <ApiContext value={api}>
        <QueryClientProvider client={queryClient ?? testQueryClient()}>
          <ThemeProvider>
            <ToastProvider>{children}</ToastProvider>
          </ThemeProvider>
        </QueryClientProvider>
      </ApiContext>
    </ConfigContext>
  );
}

/** Render a component inside all app providers and a MemoryRouter. */
export function renderWithProviders(
  ui: ReactElement,
  opts: Providers & { route?: string } & Omit<RenderOptions, "wrapper"> = {},
) {
  const { config, queryClient, route = "/", ...rest } = opts;
  const user = userEvent.setup();
  const result = render(
    <Wrapper config={config} queryClient={queryClient}>
      <MemoryRouter initialEntries={[route]}>{ui}</MemoryRouter>
    </Wrapper>,
    rest,
  );
  return { user, ...result };
}

/** Render the full app route tree at a path. */
export function renderApp(path: string, opts: Providers = {}) {
  const router = createMemoryRouter(routes, { initialEntries: [path] });
  const user = userEvent.setup();
  const result = render(
    <Wrapper config={opts.config} queryClient={opts.queryClient}>
      <RouterProvider router={router} />
    </Wrapper>,
  );
  return { user, router, ...result };
}
