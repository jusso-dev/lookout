import { createContext, useContext } from "react";
import type { SessionState } from "../../api/types";

/** The signed-in session, provided by <RequireAuth>. */
export const SessionContext = createContext<SessionState | null>(null);

export function useCurrentSession(): SessionState {
  const session = useContext(SessionContext);
  if (!session) throw new Error("useCurrentSession must be used inside <RequireAuth>");
  return session;
}

export function isOwner(session: SessionState): boolean {
  return session.role === "owner";
}
