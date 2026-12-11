import { useTheme, type ThemePreference } from "../theme/theme-context";

const OPTIONS: { value: ThemePreference; label: string }[] = [
  { value: "system", label: "System" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];

/** Compact theme override in the header. Native select keeps it keyboard friendly. */
export function ThemeMenu() {
  const { preference, setPreference } = useTheme();
  return (
    <label className="theme-menu">
      <span className="theme-menu-label">Theme</span>
      <select
        className="select select-compact"
        value={preference}
        onChange={(e) => {
          setPreference(e.target.value as ThemePreference);
        }}
      >
        {OPTIONS.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
    </label>
  );
}
