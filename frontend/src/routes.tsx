import type { RouteObject } from "react-router";
import { AppShell } from "./layout/AppShell";
import { RouteError } from "./layout/RouteError";

/**
 * Route table. Every page is code-split with `lazy`. The pathless child
 * carries its own error boundary so a page error keeps the header and nav.
 */
export const routes: RouteObject[] = [
  {
    path: "/",
    element: <AppShell />,
    errorElement: <RouteError />,
    children: [
      {
        errorElement: <RouteError />,
        children: [
          {
            index: true,
            lazy: async () => ({ Component: (await import("./pages/QueuePage")).QueuePage }),
          },
          {
            path: "watches",
            lazy: async () => ({ Component: (await import("./pages/WatchesPage")).WatchesPage }),
          },
          {
            path: "watches/new",
            lazy: async () => ({ Component: (await import("./pages/WatchFormPage")).NewWatchPage }),
          },
          {
            path: "watches/:id",
            lazy: async () => ({
              Component: (await import("./pages/WatchDetailPage")).WatchDetailPage,
            }),
          },
          {
            path: "watches/:id/edit",
            lazy: async () => ({
              Component: (await import("./pages/WatchFormPage")).EditWatchPage,
            }),
          },
          {
            path: "changes/:id",
            lazy: async () => ({
              Component: (await import("./pages/ChangeDetailPage")).ChangeDetailPage,
            }),
          },
          {
            path: "channels",
            lazy: async () => ({
              Component: (await import("./pages/ChannelsPage")).ChannelsPage,
            }),
          },
          {
            path: "settings",
            lazy: async () => ({ Component: (await import("./pages/SettingsPage")).SettingsPage }),
          },
          {
            path: "catalogue",
            lazy: async () => ({
              Component: (await import("./pages/CataloguePage")).CataloguePage,
            }),
          },
          {
            path: "login",
            lazy: async () => ({ Component: (await import("./pages/PlaceholderPages")).LoginPage }),
          },
          {
            path: "*",
            lazy: async () => ({ Component: (await import("./pages/NotFoundPage")).NotFoundPage }),
          },
        ],
      },
    ],
  },
];
