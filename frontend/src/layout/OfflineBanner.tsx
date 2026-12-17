import { useSyncExternalStore } from "react";
import { t } from "../i18n";

function subscribe(cb: () => void) {
  window.addEventListener("online", cb);
  window.addEventListener("offline", cb);
  return () => {
    window.removeEventListener("online", cb);
    window.removeEventListener("offline", cb);
  };
}

export function OfflineBanner() {
  const online = useSyncExternalStore(
    subscribe,
    () => navigator.onLine,
    () => true,
  );
  return (
    <div role="status" className="offline-slot">
      {online ? null : (
        <p className="banner banner-warning offline-banner">
          <strong>{t("app.offlineLead")}</strong> {t("app.offlineDetail")}
        </p>
      )}
    </div>
  );
}
