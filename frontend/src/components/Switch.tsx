import { useId, type ReactNode } from "react";

export interface SwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: ReactNode;
  disabled?: boolean;
  /** Shown next to the switch so state never relies on colour alone. */
  onText?: string;
  offText?: string;
  id?: string;
}

/** A button with role="switch". Space and Enter toggle it (native button behaviour). */
export function Switch({
  checked,
  onChange,
  label,
  disabled,
  onText = "On",
  offText = "Off",
  id,
}: SwitchProps) {
  const autoId = useId();
  const labelId = `${id ?? autoId}-label`;
  return (
    <div className="switch">
      <span className="switch-label" id={labelId}>
        {label}
      </span>
      <button
        type="button"
        id={id ?? autoId}
        role="switch"
        aria-checked={checked}
        aria-labelledby={labelId}
        disabled={disabled}
        className="switch-control"
        onClick={() => {
          onChange(!checked);
        }}
      >
        <span className="switch-track" aria-hidden="true">
          <span className="switch-thumb" />
        </span>
        <span className="switch-state" aria-hidden="true">
          {checked ? onText : offText}
        </span>
      </button>
    </div>
  );
}
