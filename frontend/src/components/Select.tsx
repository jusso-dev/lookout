import type { ReactNode, SelectHTMLAttributes } from "react";
import { Field } from "./Field";

export interface SelectOption {
  /** Must not be empty: use a sentinel such as "all" or "none" instead. */
  value: string;
  label: string;
  disabled?: boolean;
}

export interface SelectProps extends Omit<SelectHTMLAttributes<HTMLSelectElement>, "id"> {
  label: ReactNode;
  id?: string;
  hint?: ReactNode;
  error?: string | undefined;
  options: readonly SelectOption[];
}

/** Native select: fully keyboard and screen reader accessible on every platform. */
export function Select({
  label,
  id,
  hint,
  error,
  options,
  required,
  className,
  ...rest
}: SelectProps) {
  if (import.meta.env.DEV && options.some((o) => o.value === "")) {
    throw new Error("Select options must not use an empty string value; use a sentinel.");
  }
  return (
    <Field label={label} id={id} hint={hint} error={error} required={required}>
      {(a11y) => (
        <select
          {...rest}
          {...a11y}
          required={required}
          className={["select", className ?? ""].join(" ").trim()}
        >
          {options.map((o) => (
            <option key={o.value} value={o.value} disabled={o.disabled}>
              {o.label}
            </option>
          ))}
        </select>
      )}
    </Field>
  );
}
