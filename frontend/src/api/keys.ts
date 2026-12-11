/** Query keys in one place so invalidation stays consistent. */
export const keys = {
  watches: () => ["watches"] as const,
  watchList: (offset: number, limit: number) => ["watches", "list", { offset, limit }] as const,
  watch: (id: string) => ["watches", "detail", id] as const,
  watchChanges: (id: string) => ["changes", "watch", id] as const,
  watchSnapshots: (id: string) => ["snapshots", "watch", id] as const,
  changes: () => ["changes"] as const,
  changeQueue: (reviewed: boolean | undefined) => ["changes", "queue", { reviewed }] as const,
  change: (id: string) => ["changes", "detail", id] as const,
  session: () => ["auth", "session"] as const,
  me: () => ["auth", "me"] as const,
  sessions: () => ["auth", "sessions"] as const,
  tokens: () => ["auth", "tokens"] as const,
  members: () => ["auth", "members"] as const,
};
