import type { ReactNode } from "react";

export type BadgeTone = "neutral" | "success" | "warning" | "danger" | "info";

export interface BadgeProps {
  tone?: BadgeTone;
  children: ReactNode;
  /** Extra text for screen readers, e.g. "Status:". */
  srPrefix?: string;
}

/** Status chip. Always carries text, so meaning never depends on colour alone. */
export function Badge({ tone = "neutral", children, srPrefix }: BadgeProps) {
  return (
    <span className={`badge badge-${tone}`}>
      {srPrefix ? <span className="visually-hidden">{srPrefix} </span> : null}
      {children}
    </span>
  );
}
