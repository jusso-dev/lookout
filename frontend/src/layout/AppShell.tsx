import { useContext, useEffect, useRef } from "react";
import { NavLink, Outlet, useLocation, useNavigation } from "react-router";
import { useConfig } from "../config";
import { AccountMenu } from "../features/auth/AccountMenu";
import { AuthBanner } from "../features/auth/AuthBanner";
import { SessionContext } from "../features/auth/session-context";
import { OfflineBanner } from "./OfflineBanner";
import { ThemeMenu } from "./ThemeMenu";
import "./layout.css";

const NAV = [
  { to: "/", label: "Review queue", end: true },
  { to: "/watches", label: "Watches", end: false },
  { to: "/channels", label: "Channels", end: false },
  { to: "/storage", label: "Storage", end: false },
  { to: "/import-export", label: "Import / Export", end: false },
  { to: "/settings", label: "Settings", end: false },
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
        Skip to main content
      </a>
      <header className="shell-header">
        <div className="shell-header-inner">
          <NavLink to="/" className="brand" aria-label="Lookout home">
            <svg viewBox="0 0 16 16" width="18" height="18" aria-hidden="true" focusable="false">
              <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth="1.6" />
              <circle cx="8" cy="8" r="2" fill="currentColor" />
            </svg>
            <span>Lookout</span>
          </NavLink>
          <nav aria-label="Main" className="shell-nav">
            <ul>
              {NAV.map((item) => (
                <li key={item.to}>
                  <NavLink to={item.to} end={item.end}>
                    {item.label}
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
        <div className="route-progress" role="progressbar" aria-label="Loading page" />
      ) : null}
      <main id="main" ref={mainRef} tabIndex={-1} className="shell-main">
        <Outlet />
      </main>
      <footer className="shell-footer">
        <span>
          Lookout UI {__APP_VERSION__}
          <span className="muted"> (build {__BUILD_ID__})</span>
        </span>
        {config.version ? <span>Server {config.version}</span> : null}
        <span>
          API v1 · <a href="/api/docs">API docs</a>
        </span>
        {session?.auth_mode === "none" ? (
          <span className="footer-warn">Authentication is off</span>
        ) : null}
      </footer>
    </div>
  );
}
