import { t } from "../i18n";

export interface SkeletonProps {
  /** Number of placeholder rows. */
  rows?: number;
  label?: string;
}

/** Loading placeholder. Announced once via role=status; the bars are decorative. */
export function Skeleton({ rows = 3, label = t("common.loading") }: SkeletonProps) {
  return (
    <div role="status" className="skeleton" aria-busy="true">
      <span className="visually-hidden">{label}</span>
      {Array.from({ length: rows }, (_, i) => (
        <span key={i} className="skeleton-bar" aria-hidden="true" />
      ))}
    </div>
  );
}
