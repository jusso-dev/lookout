import type { TagRef } from "../../api/types";

export interface TagBadgeProps {
  tag: Pick<TagRef, "name" | "colour">;
}

/**
 * Tag pill. Every palette colour is verified >= 4.5:1 against white text.
 * Forced-colours mode overrides background/text cleanly via CSS.
 */
export function TagBadge({ tag }: TagBadgeProps) {
  return (
    <span className="tag-badge" style={{ backgroundColor: tag.colour }}>
      {tag.name}
    </span>
  );
}
