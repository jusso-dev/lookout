import type { RouteObject } from "react-router";
import { RequireAuth } from "./features/auth/RequireAuth";
import { AppShell } from "./layout/AppShell";
import { RouteError } from "./layout/RouteError";

/**
 * Route table. Every page is code-split with `lazy`. The pathless child
 * carries its own error boundary so a page error keeps the header and nav.
 */
export const routes: RouteObject[] = [
  {
    path: "/login",
    errorElement: <RouteError />,
    lazy: async () => ({ Component: (await import("./pages/auth/LoginPage")).LoginPage }),
  },
  {
    path: "/setup",
    errorElement: <RouteError />,
    lazy: async () => ({ Component: (await import("./pages/auth/SetupPage")).SetupPage }),
  },
  {
    path: "/forgot-password",
    errorElement: <RouteError />,
    lazy: async () => ({
      Component: (await import("./pages/auth/ForgotPasswordPage")).ForgotPasswordPage,
    }),
  },
  {
    path: "/reset-password",
    errorElement: <RouteError />,
    lazy: async () => ({
      Component: (await import("./pages/auth/ResetPasswordPage")).ResetPasswordPage,
    }),
  },
  {
    path: "/",
    element: (
      <RequireAuth>
        <AppShell />
      </RequireAuth>
    ),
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
            path: "storage",
            lazy: async () => ({
              Component: (await import("./pages/StoragePage")).StoragePage,
            }),
          },
          {
            path: "import-export",
            lazy: async () => ({
              Component: (await import("./pages/ImportExportPage")).ImportExportPage,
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
            path: "account",
            lazy: async () => ({
              Component: (await import("./pages/auth/AccountPage")).AccountPage,
            }),
          },
          {
            path: "account/tokens",
            lazy: async () => ({ Component: (await import("./pages/auth/TokensPage")).TokensPage }),
          },
          {
            path: "account/members",
            lazy: async () => ({
              Component: (await import("./pages/auth/MembersPage")).MembersPage,
            }),
          },
          {
            path: "account/audit",
            lazy: async () => ({
              Component: (await import("./pages/auth/AuditLogPage")).AuditLogPage,
            }),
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
