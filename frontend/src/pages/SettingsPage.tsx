import { useContext } from "react";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { SessionContext } from "../features/auth/session-context";
import { useConfig } from "../config";
import { useTheme, type ThemePreference } from "../theme/theme-context";
import { Select } from "../components/Select";
import { useDocumentTitle } from "../lib/useDocumentTitle";

const THEME_OPTIONS = [
  { value: "system", label: "Match system" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
] as const;

export function SettingsPage() {
  useDocumentTitle("Settings");
  const config = useConfig();
  const session = useContext(SessionContext);
  const { preference, setPreference } = useTheme();
  return (
    <>
      <PageHeader title="Settings" />
      <div className="stack">
        <section className="card stack-sm" aria-labelledby="appearance-h">
          <h2 id="appearance-h" className="section-title">
            Appearance
          </h2>
          <Select
            label="Theme"
            hint="Stored in this browser only."
            value={preference}
            options={THEME_OPTIONS}
            onChange={(e) => {
              setPreference(e.target.value as ThemePreference);
            }}
          />
        </section>
        <section className="card" aria-labelledby="runtime-h">
          <h2 id="runtime-h" className="section-title">
            Runtime configuration
          </h2>
          <dl className="dl">
            <dt>API base</dt>
            <dd className="mono">{config.apiBaseUrl}</dd>
            <dt>Authentication</dt>
            <dd>{session?.auth_mode ?? config.authMode}</dd>
            <dt>AI analysis</dt>
            <dd>{config.aiEnabled ? "Enabled" : "Disabled"}</dd>
            <dt>UI version</dt>
            <dd className="mono">
              {__APP_VERSION__} ({__BUILD_ID__})
            </dd>
          </dl>
        </section>
        <section className="card stack-sm" aria-labelledby="dev-h">
          <h2 id="dev-h" className="section-title">
            For contributors
          </h2>
          <p>
            <Link to="/catalogue">Component catalogue</Link>: every shared component and state.
          </p>
        </section>
      </div>
    </>
  );
}
