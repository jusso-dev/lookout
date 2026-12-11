import { useId, type InputHTMLAttributes, type ReactNode } from "react";

export interface CheckboxProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "type"> {
  label: ReactNode;
  hint?: ReactNode;
}

export function Checkbox({ label, hint, id, className, ...rest }: CheckboxProps) {
  const autoId = useId();
  const controlId = id ?? autoId;
  const hintId = hint ? `${controlId}-hint` : undefined;
  return (
    <div className={["checkbox", className ?? ""].join(" ").trim()}>
      <input {...rest} type="checkbox" id={controlId} aria-describedby={hintId} />
      <label htmlFor={controlId}>{label}</label>
      {hint ? (
        <p className="field-hint checkbox-hint" id={hintId}>
          {hint}
        </p>
      ) : null}
    </div>
  );
}
