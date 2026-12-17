import { useId, type ReactNode } from "react";
import { t } from "../i18n";

export interface FieldRenderProps {
  id: string;
  "aria-describedby": string | undefined;
  "aria-invalid": true | undefined;
}

export interface FieldProps {
  label: ReactNode;
  /** Stable id so the error summary can link to the control. */
  id?: string;
  hint?: ReactNode;
  error?: string | undefined;
  required?: boolean;
  children: (props: FieldRenderProps) => ReactNode;
  className?: string;
}

/** Label, hint and inline error wiring shared by every form control. */
export function Field({ label, id, hint, error, required, children, className }: FieldProps) {
  const autoId = useId();
  const controlId = id ?? autoId;
  const hintId = hint ? `${controlId}-hint` : undefined;
  const errorId = error ? `${controlId}-error` : undefined;
  const describedBy = [hintId, errorId].filter(Boolean).join(" ") || undefined;
  return (
    <div className={["field", error ? "field-invalid" : "", className ?? ""].join(" ").trim()}>
      <label className="field-label" htmlFor={controlId}>
        {label}
        {required ? <span className="field-required"> {t("common.requiredSuffix")}</span> : null}
      </label>
      {hint ? (
        <p className="field-hint" id={hintId}>
          {hint}
        </p>
      ) : null}
      {error ? (
        <p className="field-error" id={errorId}>
          <span className="visually-hidden">{t("common.errorPrefix")}</span> {error}
        </p>
      ) : null}
      {children({
        id: controlId,
        "aria-describedby": describedBy,
        "aria-invalid": error ? true : undefined,
      })}
    </div>
  );
}
