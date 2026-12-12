import type { ApiClient } from "./client";
import type {
  AiStatusInfo,
  ApiToken,
  BulkImportInput,
  ChangeDetail,
  Channel,
  ChannelInput,
  ChannelTestResult,
  CreatedToken,
  Delivery,
  FilterPreview,
  FilterPreviewInput,
  ImportJobSummary,
  ImportReport,
  Items,
  Me,
  Member,
  PruneReport,
  RetentionOverrides,
  RetentionSettings,
  Role,
  RuleList,
  SchedulePreview,
  SchedulePreviewInput,
  SessionInfo,
  SessionState,
  StorageSummary,
  Tag,
  TagList,
  WatchRetention,
  WatchStorageUsage,
  Workspace,
  ChangeSummary,
  CursorPage,
  OffsetPage,
  Snapshot,
  Watch,
  WatchInput,
  WatchPatch,
} from "./types";

type Signal = AbortSignal | undefined;

const enc = encodeURIComponent;

/** Typed endpoint functions. One per route in the shared API contract. */
export function createEndpoints(client: ApiClient) {
  const r = client.request.bind(client);
  return {
    baseUrl: client.baseUrl,
    listWatches: (p: { limit: number; offset: number; tag?: string | null }, signal?: Signal) =>
      r<OffsetPage<Watch>>("GET", "/watches", { query: p, signal }),
    getWatch: (id: string, signal?: Signal) => r<Watch>("GET", `/watches/${enc(id)}`, { signal }),
    createWatch: (body: WatchInput) => r<Watch>("POST", "/watches", { body }),
    updateWatch: (id: string, body: WatchPatch) =>
      r<Watch>("PATCH", `/watches/${enc(id)}`, { body }),
    deleteWatch: (id: string) => r<undefined>("DELETE", `/watches/${enc(id)}`),
    /** Queue a check now. */
    checkWatch: (id: string) => r<unknown>("POST", `/watches/${enc(id)}/check`),
    setWatchBaseline: (id: string, snapshotId: string) =>
      r<Watch>("PUT", `/watches/${enc(id)}/baseline`, { body: { snapshot_id: snapshotId } }),
    clearWatchBaseline: (id: string) => r<Watch>("DELETE", `/watches/${enc(id)}/baseline`),
    setWatchTags: (id: string, tagIds: string[]) =>
      r<Watch>("PUT", `/watches/${enc(id)}/tags`, { body: { tag_ids: tagIds } }),
    getWatchRetention: (id: string, signal?: Signal) =>
      r<WatchRetention>("GET", `/watches/${enc(id)}/retention`, { signal }),
    getWatchStorage: (id: string, signal?: Signal) =>
      r<WatchStorageUsage>("GET", `/watches/${enc(id)}/storage`, { signal }),

    listWatchChanges: (id: string, p: { cursor?: string | null; limit: number }, signal?: Signal) =>
      r<CursorPage<ChangeSummary>>("GET", `/watches/${enc(id)}/changes`, { query: p, signal }),
    listWatchSnapshots: (
      id: string,
      p: { cursor?: string | null; limit: number; errors?: boolean },
      signal?: Signal,
    ) => r<CursorPage<Snapshot>>("GET", `/watches/${enc(id)}/snapshots`, { query: p, signal }),

    listChanges: (
      p: { cursor?: string | null; limit: number; reviewed?: boolean },
      signal?: Signal,
    ) => r<CursorPage<ChangeSummary>>("GET", "/changes", { query: p, signal }),
    getChange: (id: string, signal?: Signal) =>
      r<ChangeDetail>("GET", `/changes/${enc(id)}`, { signal }),
    reviewChange: (id: string) => r<unknown>("POST", `/changes/${enc(id)}/review`),
    unreviewChange: (id: string) => r<unknown>("DELETE", `/changes/${enc(id)}/review`),
    /** Epic 5: re-run AI analysis. Ships with the AI backend. */
    analyseChange: (id: string) => r<unknown>("POST", `/changes/${enc(id)}/analyse`),
    getAiStatus: (signal?: Signal) => r<AiStatusInfo>("GET", "/ai/status", { signal }),
    listChangeDeliveries: (id: string, signal?: Signal) =>
      r<{ items: Delivery[] }>("GET", `/changes/${enc(id)}/deliveries`, { signal }),

    /** Snapshot text, served as text/plain. Never parsed or rendered as HTML. */
    getSnapshotBody: (id: string, signal?: Signal) =>
      r<string>("GET", `/snapshots/${enc(id)}/body`, { signal, responseType: "text" }),

    listChannels: (p: { limit: number; offset: number }, signal?: Signal) =>
      r<OffsetPage<Channel>>("GET", "/channels", { query: p, signal }),
    getChannel: (id: string, signal?: Signal) =>
      r<Channel>("GET", `/channels/${enc(id)}`, { signal }),
    createChannel: (body: ChannelInput) => r<Channel>("POST", "/channels", { body }),
    updateChannel: (id: string, body: ChannelInput) =>
      r<Channel>("PATCH", `/channels/${enc(id)}`, { body }),
    deleteChannel: (id: string) => r<undefined>("DELETE", `/channels/${enc(id)}`),
    testChannel: (id: string) => r<ChannelTestResult>("POST", `/channels/${enc(id)}/test`),
    getWatchChannels: (id: string, signal?: Signal) =>
      r<{ channel_ids: string[] }>("GET", `/watches/${enc(id)}/channels`, { signal }),
    setWatchChannels: (id: string, channelIds: string[]) =>
      r<{ channel_ids: string[] }>("PUT", `/watches/${enc(id)}/channels`, {
        body: { channel_ids: channelIds },
      }),

    listRules: (signal?: Signal) => r<RuleList>("GET", "/rules", { signal }),
    previewFilters: (body: FilterPreviewInput, signal?: Signal) =>
      r<FilterPreview>("POST", "/filters/preview", { body, signal }),
    previewSchedule: (body: SchedulePreviewInput, signal?: Signal) =>
      r<SchedulePreview>("POST", "/schedules/preview", { body, signal }),

    listTags: (signal?: Signal) => r<TagList>("GET", "/tags", { signal }),
    createTag: (body: { name: string; colour?: string }) => r<Tag>("POST", "/tags", { body }),
    updateTag: (id: string, body: { name?: string; colour?: string }) =>
      r<Tag>("PATCH", `/tags/${enc(id)}`, { body }),
    deleteTag: (id: string) => r<undefined>("DELETE", `/tags/${enc(id)}`),

    getRetentionSettings: (signal?: Signal) =>
      r<RetentionSettings>("GET", "/settings/retention", { signal }),
    updateRetentionSettings: (body: RetentionOverrides) =>
      r<RetentionSettings>("PUT", "/settings/retention", { body }),
    prune: (dryRun: boolean) =>
      r<PruneReport>("POST", "/admin/prune", { query: dryRun ? { dry_run: true } : undefined }),
    getStorage: (signal?: Signal) => r<StorageSummary>("GET", "/storage", { signal }),

    bulkImportWatches: (body: BulkImportInput, dryRun: boolean) =>
      r<ImportReport>("POST", "/watches/bulk", {
        query: dryRun ? { dry_run: true } : undefined,
        body,
      }),
    listImportJobs: (signal?: Signal) =>
      r<Items<ImportJobSummary>>("GET", "/import/jobs", { signal }),
    getImportJob: (id: string, signal?: Signal) =>
      r<ImportReport>("GET", `/import/jobs/${enc(id)}`, { signal }),

    getSession: (signal?: Signal) => r<SessionState>("GET", "/auth/session", { signal }),
    setup: (body: {
      email: string;
      password: string;
      display_name?: string;
      workspace_name?: string;
    }) => r<SessionState>("POST", "/auth/setup", { body }),
    login: (body: { email: string; password: string }) =>
      r<SessionState>("POST", "/auth/login", { body }),
    logout: () => r<undefined>("POST", "/auth/logout"),
    getMe: (signal?: Signal) => r<Me>("GET", "/me", { signal }),
    changePassword: (body: { current_password: string; new_password: string }) =>
      r<undefined>("POST", "/me/password", { body }),
    listSessions: (signal?: Signal) => r<Items<SessionInfo>>("GET", "/me/sessions", { signal }),
    endSession: (id: string) => r<undefined>("DELETE", `/me/sessions/${enc(id)}`),
    switchWorkspace: (workspace_id: string) =>
      r<SessionState>("POST", "/me/workspace", { body: { workspace_id } }),
    createWorkspace: (name: string) => r<Workspace>("POST", "/workspaces", { body: { name } }),
    listTokens: (signal?: Signal) => r<Items<ApiToken>>("GET", "/tokens", { signal }),
    createToken: (body: { name: string; role: Role; expires_in_days?: number }) =>
      r<CreatedToken>("POST", "/tokens", { body }),
    revokeToken: (id: string) => r<undefined>("DELETE", `/tokens/${enc(id)}`),
    listMembers: (signal?: Signal) => r<Items<Member>>("GET", "/members", { signal }),
    addMember: (body: { email: string; role: Role; display_name?: string; password?: string }) =>
      r<Member>("POST", "/members", { body }),
    updateMember: (userId: string, role: Role) =>
      r<Member>("PATCH", `/members/${enc(userId)}`, { body: { role } }),
    removeMember: (userId: string) => r<undefined>("DELETE", `/members/${enc(userId)}`),
  };
}

export type Endpoints = ReturnType<typeof createEndpoints>;
