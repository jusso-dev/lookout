/** Stable sort: unreviewed first, original (newest-first) order kept within each group. */
export function unreviewedFirst<T extends { reviewed_at?: string | null }>(
  items: readonly T[],
): T[] {
  return [...items.filter((c) => !c.reviewed_at), ...items.filter((c) => c.reviewed_at)];
}
