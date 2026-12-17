import { t, type MessageKey } from "../i18n";
import { useTheme, type ThemePreference } from "../theme/theme-context";

const OPTIONS: { value: ThemePreference; key: MessageKey }[] = [
  { value: "system", key: "app.themeSystem" },
  { value: "light", key: "app.themeLight" },
  { value: "dark", key: "app.themeDark" },
];

/** Compact theme override in the header. Native select keeps it keyboard friendly. */
export function ThemeMenu() {
  const { preference, setPreference } = useTheme();
  return (
    <label className="theme-menu">
      <span className="theme-menu-label">{t("app.themeLabel")}</span>
      <select
        className="select select-compact"
        value={preference}
        onChange={(e) => {
          setPreference(e.target.value as ThemePreference);
        }}
      >
        {OPTIONS.map((o) => (
          <option key={o.value} value={o.value}>
            {t(o.key)}
          </option>
        ))}
      </select>
    </label>
  );
}
