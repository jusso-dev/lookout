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
  changeDeliveries: (id: string) => ["deliveries", "change", id] as const,
  snapshotBody: (id: string) => ["snapshots", "body", id] as const,
  channels: () => ["channels"] as const,
  channelList: () => ["channels", "list"] as const,
  channel: (id: string) => ["channels", "detail", id] as const,
  watchChannels: (id: string) => ["channels", "watch", id] as const,
  rules: () => ["rules"] as const,
};
