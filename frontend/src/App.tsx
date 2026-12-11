import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import { useMemo } from "react";
import { RouterProvider, type createBrowserRouter } from "react-router";
import { createApiClient } from "./api/client";
import { ApiContext } from "./api/context";
import { createEndpoints } from "./api/endpoints";
import { ToastProvider } from "./components/Toast";
import { ConfigContext, type RuntimeConfig } from "./config";
import { ThemeProvider } from "./theme/ThemeProvider";

export interface AppProps {
  config: RuntimeConfig;
  queryClient: QueryClient;
  router: ReturnType<typeof createBrowserRouter>;
}

export function App({ config, queryClient, router }: AppProps) {
  const api = useMemo(
    () => createEndpoints(createApiClient(config.apiBaseUrl)),
    [config.apiBaseUrl],
  );
  return (
    <ConfigContext value={config}>
      <ApiContext value={api}>
        <QueryClientProvider client={queryClient}>
          <ThemeProvider>
            <ToastProvider>
              <RouterProvider router={router} />
            </ToastProvider>
          </ThemeProvider>
        </QueryClientProvider>
      </ApiContext>
    </ConfigContext>
  );
}
