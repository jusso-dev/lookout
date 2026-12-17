import { useId, useRef, type ReactNode } from "react";
import { t } from "../i18n";
import { Button } from "./Button";

export interface ListInputProps {
  /** Field id; the first input gets this id so labels and the error summary can target it. */
  id: string;
  label: ReactNode;
  /** Singular noun for each entry, used in accessible names ("selector 2"). */
  itemLabel: string;
  hint?: ReactNode;
  error?: string | undefined;
  values: string[];
  onChange: (values: string[]) => void;
  placeholder?: string;
  addLabel?: string;
}

/**
 * Editable list of short strings (CSS selectors). Each entry is a plain text
 * input with a remove button; "Add" appends a row and focuses it.
 */
export function ListInput({
  id,
  label,
  itemLabel,
  hint,
  error,
  values,
  onChange,
  placeholder,
  addLabel = t("common.add"),
}: ListInputProps) {
  const groupId = useId();
  const refs = useRef<(HTMLInputElement | null)[]>([]);
  const hintId = hint ? `${id}-hint` : undefined;
  const errorId = error ? `${id}-error` : undefined;
  const describedBy = [hintId, errorId].filter(Boolean).join(" ") || undefined;

  function focusAt(i: number) {
    requestAnimationFrame(() => refs.current[i]?.focus());
  }

  return (
    <fieldset
      className={["list-input", error ? "field-invalid" : ""].join(" ").trim()}
      aria-describedby={describedBy}
    >
      <legend className="field-label" id={`${groupId}-legend`}>
        {label}
      </legend>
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
      {values.length === 0 ? (
        <p className="muted list-input-empty" id={id} tabIndex={-1}>
          {t("common.none")}
        </p>
      ) : (
        <ul className="list-input-items">
          {values.map((value, i) => (
            // Index keys are fine: rows are plain controlled inputs with no local state.
            <li key={i} className="list-input-row">
              <input
                ref={(el) => {
                  refs.current[i] = el;
                }}
                id={i === 0 ? id : `${id}-${i}`}
                className="input mono"
                aria-label={t("common.listItemAria", { itemLabel, index: i + 1 })}
                aria-invalid={error ? true : undefined}
                aria-describedby={describedBy}
                value={value}
                placeholder={placeholder}
                spellCheck={false}
                autoCapitalize="off"
                autoComplete="off"
                onChange={(e) => {
                  const next = [...values];
                  next[i] = e.target.value;
                  onChange(next);
                }}
              />
              <Button
                size="sm"
                variant="ghost"
                aria-label={t("common.listRemoveAria", { itemLabel, index: i + 1 })}
                onClick={() => {
                  onChange(values.filter((_, k) => k !== i));
                  focusAt(Math.max(0, i - 1));
                }}
              >
                {t("common.remove")}
              </Button>
            </li>
          ))}
        </ul>
      )}
      <div>
        <Button
          size="sm"
          onClick={() => {
            onChange([...values, ""]);
            focusAt(values.length);
          }}
        >
          {addLabel}
        </Button>
      </div>
    </fieldset>
  );
}
