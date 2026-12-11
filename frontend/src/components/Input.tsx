import type { InputHTMLAttributes, ReactNode } from "react";
import { Field } from "./Field";

export interface InputProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "id"> {
  label: ReactNode;
  id?: string;
  hint?: ReactNode;
  error?: string | undefined;
}

export function Input({ label, id, hint, error, required, className, ...rest }: InputProps) {
  return (
    <Field label={label} id={id} hint={hint} error={error} required={required}>
      {(a11y) => (
        <input
          {...rest}
          {...a11y}
          required={required}
          className={["input", className ?? ""].join(" ").trim()}
        />
      )}
    </Field>
  );
}
