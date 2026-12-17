import type { ReactNode } from "react";
import { Navigate, useLocation } from "react-router";
import { ErrorState } from "../../components/ErrorState";
import { Skeleton } from "../../components/Skeleton";
import { t } from "../../i18n";
import { useSession } from "./hooks";
import { SessionContext } from "./session-context";
import "./auth.css";

/**
 * Gate for the signed-in app. Sends visitors to first-run setup when no
 * account exists, otherwise to sign-in with a `next` link back here. With
 * `LOOKOUT_AUTH_MODE=none` the API reports everyone as signed in.
 */
export function RequireAuth({ children }: { children: ReactNode }) {
  const session = useSession();
  const location = useLocation();
  if (session.isPending) {
    return (
      <main className="auth-page">
        <Skeleton rows={3} label={t("auth.checkingSession")} />
      </main>
    );
  }
  if (session.isError) {
    return (
      <main className="auth-page">
        <ErrorState
          title={t("auth.unreachableTitle")}
          error={session.error}
          onRetry={() => void session.refetch()}
          retrying={session.isFetching}
        />
      </main>
    );
  }
  if (!session.data.authenticated) {
    if (session.data.setup_required) return <Navigate to="/setup" replace />;
    const next = location.pathname + location.search;
    const to = next === "/" ? "/login" : `/login?next=${encodeURIComponent(next)}`;
    return <Navigate to={to} replace />;
  }
  return <SessionContext value={session.data}>{children}</SessionContext>;
}
