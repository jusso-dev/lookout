import { useContext } from "react";
import { t } from "../../i18n";
import { SessionContext } from "./session-context";

/** Shown on every page while `LOOKOUT_AUTH_MODE=none`. */
export function AuthBanner() {
  const session = useContext(SessionContext);
  if (session?.auth_mode !== "none") return null;
  return (
    <div className="banner banner-danger auth-off-banner" role="note">
      <p>
        <strong>{t("auth.offBannerLead")}</strong> {t("auth.offBannerBody")}
      </p>
    </div>
  );
}
