import { t } from "../i18n";

export interface SpinnerProps {
  size?: "sm" | "md";
  label?: string;
  /** Decorative spinners are hidden from assistive tech (the parent announces state). */
  decorative?: boolean;
}

export function Spinner({
  size = "md",
  label = t("common.loading"),
  decorative = false,
}: SpinnerProps) {
  if (decorative) return <span className={`spinner spinner-${size}`} aria-hidden="true" />;
  return (
    <span role="status" className="spinner-wrap">
      <span className={`spinner spinner-${size}`} aria-hidden="true" />
      <span className="visually-hidden">{label}</span>
    </span>
  );
}
