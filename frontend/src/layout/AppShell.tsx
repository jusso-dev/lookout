import { useContext, useEffect, useRef } from "react";
import { NavLink, Outlet, useLocation, useNavigation } from "react-router";
import { useConfig } from "../config";
import { t } from "../i18n";
import { AccountMenu } from "../features/auth/AccountMenu";
import { AuthBanner } from "../features/auth/AuthBanner";
import { SessionContext } from "../features/auth/session-context";
import { OfflineBanner } from "./OfflineBanner";
import { ThemeMenu } from "./ThemeMenu";
import "./layout.css";

const NAV = [
  { to: "/", key: "nav.queue", end: true },
  { to: "/watches", key: "nav.watches", end: false },
  { to: "/channels", key: "nav.channels", end: false },
  { to: "/storage", key: "nav.storage", end: false },
  { to: "/import-export", key: "nav.importExport", end: false },
  { to: "/settings", key: "nav.settings", end: false },
] as const;

/**
 * Move focus to <main> after client-side navigation so screen reader and
 * keyboard users start at the new content, not the link they clicked.
 * Also clears any stuck `pointer-events: none` an overlay library might
 * leave on <body> if a route changes mid-close.
 */
function useRouteChangeFocus(mainRef: React.RefObject<HTMLElement | null>) {
  const location = useLocation();
  const first = useRef(true);
  useEffect(() => {
    if (document.body.style.pointerEvents === "none") document.body.style.pointerEvents = "";
    if (first.current) {
      first.current = false;
      return;
    }
    mainRef.current?.focus({ preventScroll: false });
  }, [location.pathname, mainRef]);
}

export function AppShell() {
  const config = useConfig();
  const session = useContext(SessionContext);
  const mainRef = useRef<HTMLElement>(null);
  const navigation = useNavigation();
  useRouteChangeFocus(mainRef);

  return (
    <div className="shell">
      <a className="skip-link" href="#main">
        {t("app.skipToMain")}
      </a>
      <header className="shell-header">
        <div className="shell-header-inner">
          <NavLink to="/" className="brand" aria-label={t("app.homeAria")}>
            <svg viewBox="0 0 16 16" width="18" height="18" aria-hidden="true" focusable="false">
              <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth="1.6" />
              <circle cx="8" cy="8" r="2" fill="currentColor" />
            </svg>
            <span>{t("app.name")}</span>
          </NavLink>
          <nav aria-label={t("app.mainNavAria")} className="shell-nav">
            <ul>
              {NAV.map((item) => (
                <li key={item.to}>
                  <NavLink to={item.to} end={item.end}>
                    {t(item.key)}
                  </NavLink>
                </li>
              ))}
            </ul>
          </nav>
          <AccountMenu />
          <ThemeMenu />
        </div>
      </header>
      <AuthBanner />
      <OfflineBanner />
      {navigation.state === "loading" ? (
        <div className="route-progress" role="progressbar" aria-label={t("app.loadingPage")} />
      ) : null}
      <main id="main" ref={mainRef} tabIndex={-1} className="shell-main">
        <Outlet />
      </main>
      <footer className="shell-footer">
        <span>
          {t("app.footerVersion", { version: __APP_VERSION__ })}
          <span className="muted"> {t("app.footerBuild", { buildId: __BUILD_ID__ })}</span>
        </span>
        {config.version ? <span>{t("app.footerServer", { version: config.version })}</span> : null}
        <span>
          {t("app.footerApiPrefix")} <a href="/api/docs">{t("app.footerApiDocs")}</a>
        </span>
        {session?.auth_mode === "none" ? (
          <span className="footer-warn">{t("app.footerAuthOff")}</span>
        ) : null}
      </footer>
    </div>
  );
}
