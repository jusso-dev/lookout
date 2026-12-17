/** Query keys in one place so invalidation stays consistent. */
export const keys = {
  watches: () => ["watches"] as const,
  watchList: (offset: number, limit: number, tag?: string | null) =>
    ["watches", "list", { offset, limit, tag: tag ?? null }] as const,
  watch: (id: string) => ["watches", "detail", id] as const,
  watchChanges: (id: string) => ["changes", "watch", id] as const,
  watchSnapshots: (id: string) => ["snapshots", "watch", id] as const,
  watchRetention: (id: string) => ["watches", "retention", id] as const,
  watchStorage: (id: string) => ["watches", "storage", id] as const,
  changes: () => ["changes"] as const,
  changeQueue: (reviewed: boolean | undefined) => ["changes", "queue", { reviewed }] as const,
  change: (id: string) => ["changes", "detail", id] as const,
  changeDeliveries: (id: string) => ["deliveries", "change", id] as const,
  snapshotBody: (id: string) => ["snapshots", "body", id] as const,
  channels: () => ["channels"] as const,
  channelList: () => ["channels", "list"] as const,
  channel: (id: string) => ["channels", "detail", id] as const,
  watchChannels: (id: string) => ["channels", "watch", id] as const,
  rules: () => ["rules"] as const,
  tags: () => ["tags"] as const,
  aiStatus: () => ["ai", "status"] as const,
  retentionSettings: () => ["settings", "retention"] as const,
  storage: () => ["storage"] as const,
  importJobs: () => ["import", "jobs"] as const,
  importJob: (id: string) => ["import", "job", id] as const,
  session: () => ["auth", "session"] as const,
  me: () => ["auth", "me"] as const,
  sessions: () => ["auth", "sessions"] as const,
  tokens: () => ["auth", "tokens"] as const,
  members: () => ["auth", "members"] as const,
  audit: (
    scope: { userId?: string | null; workspaceId?: string | null },
    filter: {
      action?: string | null;
      target_type?: string | null;
      since?: string | null;
      until?: string | null;
      cursor?: string | null;
      limit?: number;
    },
  ) =>
    [
      "auth",
      "audit",
      { userId: scope.userId ?? null, workspaceId: scope.workspaceId ?? null },
      filter,
    ] as const,
};
