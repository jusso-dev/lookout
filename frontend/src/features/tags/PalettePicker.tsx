import type { PaletteColour } from "../../api/types";
import { t } from "../../i18n";

export interface PalettePickerProps {
  palette: readonly PaletteColour[];
  value: string;
  onChange: (hex: string) => void;
  label?: string;
}

/**
 * Accessible colour swatch selector for tag palette colours.
 * Every button meets >= 24px target size, exposes `aria-pressed`, and shows a visible mark.
 */
export function PalettePicker({
  palette,
  value,
  onChange,
  label = t("tags.colourLabel"),
}: PalettePickerProps) {
  const selectedHex = value.toLowerCase();
  return (
    <div role="group" aria-label={label} className="palette-picker">
      {palette.map((c) => {
        const selected =
          c.hex.toLowerCase() === selectedHex || c.name.toLowerCase() === selectedHex;
        return (
          <button
            key={c.hex}
            type="button"
            className={selected ? "palette-swatch palette-swatch-selected" : "palette-swatch"}
            style={{ backgroundColor: c.hex }}
            aria-label={t("tags.colourAria", { name: c.name })}
            aria-pressed={selected}
            title={c.name}
            onClick={() => {
              onChange(c.hex);
            }}
          >
            {selected ? <span aria-hidden="true">✓</span> : null}
          </button>
        );
      })}
    </div>
  );
}
