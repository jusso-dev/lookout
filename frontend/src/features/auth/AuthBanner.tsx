import { useContext } from "react";
import { SessionContext } from "./session-context";

/** Shown on every page while `LOOKOUT_AUTH_MODE=none`. */
export function AuthBanner() {
  const session = useContext(SessionContext);
  if (session?.auth_mode !== "none") return null;
  return (
    <div className="banner banner-danger auth-off-banner" role="note">
      <p>
        <strong>Authentication is off.</strong> Anyone who can reach this Lookout can read and
        change everything. Only run it like this on localhost or a trusted network.
      </p>
    </div>
  );
}
