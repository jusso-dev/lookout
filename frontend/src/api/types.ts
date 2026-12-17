// API types derived directly from the OpenAPI 3.1 contract (`docs/openapi.json`
// -> `src/api/generated.ts`). Run `pnpm api:generate` (or `make ts-client`)
// after updating the OpenAPI document.
import type { components } from "./generated";

type Schemas = components["schemas"];

export type Uuid = string;
/** RFC 3339 UTC timestamp. */
export type Timestamp = string;

export type TagRef = Schemas["TagRef"];
export type Tag = Schemas["Tag"];
export type PaletteColour = Schemas["PaletteColour"];
export type TagList = Schemas["TagList"];

export const EXTRACT_MODES = ["html", "text", "json", "feed", "pdf"] as const;
export type ExtractMode = (typeof EXTRACT_MODES)[number];

export const RENDER_MODES = ["http", "browser"] as const;
export type RenderMode = (typeof RENDER_MODES)[number];

export const WAIT_STRATEGIES = ["load", "domcontentloaded", "networkidle"] as const;
export type WaitStrategy = (typeof WAIT_STRATEGIES)[number];

export const REQUEST_METHODS = ["GET", "HEAD", "POST"] as const;
export type RequestMethod = (typeof REQUEST_METHODS)[number];

export type TriggerRules = Schemas["TriggerRules"];
export type WatchRequestView = Schemas["RequestOptions"];
export type WatchRequestInput = Schemas["RequestInput"];
export type ActiveHoursSpec = Schemas["ActiveHours"];
export type ScheduleSpec = Schemas["ScheduleSpec"];
export type SchedulePreviewInput = Schemas["SchedulePreviewRequest"];
export type SchedulePreview = Schemas["SchedulePreviewResponse"];

export type Watch = Schemas["Watch"];
export type WatchInput = Schemas["WatchCreateRequest"];
export type WatchPatch = Schemas["WatchUpdateRequest"];
export type WatchList = Schemas["WatchList"];

export interface OffsetPage<T> {
  items: T[];
  total: number;
  next_cursor?: string | null;
}

export interface CursorPage<T> {
  items: T[];
  next_cursor?: string | null;
}

export const SEVERITIES = ["none", "low", "medium", "high", "critical"] as const;
export type Severity = Schemas["Severity"];

export type SignalComparison = Schemas["Comparison"];
export type Signal = Schemas["Signal"];

export type ChangeSummary = Schemas["ChangeSummary"];
export type ChangeDetail = Schemas["ChangeDetail"];
export type ChangeList = Schemas["ChangeList"];

export const AI_VERDICTS = ["likely_defacement", "benign_churn", "uncertain"] as const;
export type AiVerdict = (typeof AI_VERDICTS)[number];

/** Lifecycle of AI analysis on a change. */
export const AI_STATUSES = ["pending", "done", "failed", "skipped", "budget_exhausted"] as const;
export type AiStatus = (typeof AI_STATUSES)[number];

export type Snapshot = Schemas["Snapshot"];
export type SnapshotList = Schemas["SnapshotList"];

export const CHANNEL_KINDS = ["webhook", "slack", "teams", "discord", "email"] as const;
export type ChannelKind = (typeof CHANNEL_KINDS)[number];

export interface ChannelConfig {
  url?: string;
  host?: string;
  to?: string[];
  [key: string]: unknown;
}

/** Narrow an OpenAPI `Channel.config` JSON value into a readable record. */
export function channelConfig(channel: Pick<Channel, "config">): ChannelConfig {
  const raw = channel.config;
  if (typeof raw === "object" && raw !== null && !Array.isArray(raw)) {
    return raw as ChannelConfig;
  }
  return {};
}

/** Alert channel. Secrets are write-only: only `secret_set` comes back. */
export type Channel = Schemas["Channel"];
export type ChannelList = Schemas["ChannelList"];
export type ChannelCreateInput = Schemas["ChannelCreateRequest"];
export type ChannelUpdateInput = Schemas["ChannelUpdateRequest"];
export type ChannelInput = ChannelCreateInput | ChannelUpdateInput;
export type ChannelTestResult = Schemas["ChannelTestResult"];
export type WatchChannels = Schemas["WatchChannels"];

export const DELIVERY_STATUSES = ["pending", "sent", "failed", "dead"] as const;
export type DeliveryStatus = (typeof DELIVERY_STATUSES)[number];

export type Delivery = Schemas["Delivery"];
export type DeliveryList = Schemas["DeliveryList"];

export type Rule = Schemas["RuleInfo"];
export type RuleWeight = Schemas["RuleWeight"];
export type RuleList = Schemas["RuleList"];

export type AiStatusInfo = Schemas["AiStatus"];
export type SelectorSuggestionsInput = Schemas["SelectorSuggestionsRequest"];
export type ValidatedSuggestion = Schemas["ValidatedSuggestion"];
export type SelectorSuggestionsResponse = Schemas["SelectorSuggestionsResponse"];

export type RetentionPolicy = Schemas["RetentionPolicy"];
export type RetentionOverrides = Schemas["RetentionOverrides"];
export type PruneReport = Schemas["PruneReport"];
export type RetentionSettings = Schemas["RetentionSettings"];

export type RetentionSource = "watch" | "settings" | "default";
export type EffectiveRetentionField = Schemas["RetentionResolved"];
export type WatchRetention = Schemas["WatchRetention"];

export type StorageTotals = Schemas["StorageUsage"];
export type WatchStorageUsage = Schemas["WatchStorageUsage"];
export type StorageSummary = Schemas["StorageSummary"];

export type ExportSection = "watches" | "channels" | "tags" | "settings" | "history";

export const CHANGE_EXPORT_FORMATS = ["csv", "json"] as const;
export type ChangeExportFormat = (typeof CHANGE_EXPORT_FORMATS)[number];

export interface ChangeHistoryExportOptions {
  format: ChangeExportFormat;
  watchId?: string;
  since?: string;
  until?: string;
  severity?: Severity;
  reviewed?: boolean;
  includeDiff?: boolean;
}
export const EXPORT_SECTIONS: readonly ExportSection[] = [
  "watches",
  "channels",
  "tags",
  "settings",
  "history",
];

export type ConflictPolicy = "skip" | "rename" | "overwrite";
export type BulkFormat = "list" | "csv" | "opml";

export type BulkImportInput = Schemas["BulkRequest"];

export type ImportItemKind = "watch" | "channel" | "tag" | "settings";
export type ImportItemStatus = "mapped" | "mapped_with_changes" | "skipped";
export type ImportItemAction = "create" | "overwrite" | "none";

export type ImportReportItem = Schemas["ImportItem"];
export type ImportSummary = Schemas["ImportSummary"];
export type ImportJobSummary = Schemas["ImportJobSummary"];
export type ImportJobList = Schemas["ImportJobList"];
export type ImportReport = Schemas["ImportReport"];

export type FilterPreviewInput = Schemas["FilterPreviewRequest"];
export type FilterPreview = Schemas["FilterPreviewResponse"];

/** RFC 9457 Problem Details object (`application/problem+json`). */
export type ProblemDetails = Schemas["ProblemDetails"];

/** Legacy v0.1 error envelope kept for backwards compatibility in `ApiClient`. */
export interface ApiErrorBody {
  error: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

// --- Accounts (Epic 6) ---------------------------------------------------------

export type Role = Schemas["Role"];
export const ROLES: readonly Role[] = ["owner", "editor", "viewer"];

export type AuthMode = Schemas["AuthMode"];
export type User = Schemas["User"];
export type WorkspaceRef = Schemas["WorkspaceRef"];
export type Workspace = Schemas["Workspace"];

/** `GET /auth/session`, and the body of setup, login and workspace switch. */
export type SessionState = Schemas["SessionState"];
export type Me = Schemas["Me"];
export type SessionInfo = Schemas["SessionItem"];
export type SessionList = Schemas["SessionList"];
export type ApiToken = Schemas["ApiToken"];
export type TokenList = Schemas["TokenList"];
export type CreatedToken = Schemas["CreatedToken"];
export type Member = Schemas["Member"];
export type MemberList = Schemas["MemberList"];

export type SetupInput = Schemas["SetupRequest"];
export type LoginInput = Schemas["LoginRequest"];
export type PasswordInput = Schemas["PasswordRequest"];
export type PasswordResetRequestInput = Schemas["PasswordResetRequest"];
export type PasswordResetAccepted = Schemas["PasswordResetAccepted"];
export type PasswordResetConfirmInput = Schemas["PasswordResetConfirmRequest"];
export type CreateTokenInput = Schemas["CreateTokenRequest"];
export type AddMemberInput = Schemas["AddMemberRequest"];
export type AuditEntry = Schemas["AuditEntry"];
export type AuditList = Schemas["AuditList"];

export interface AuditQuery {
  action?: string | null;
  actor_id?: string | null;
  target_type?: string | null;
  target_id?: string | null;
  since?: string | null;
  until?: string | null;
  cursor?: string | null;
  limit?: number;
}

export interface Items<T> {
  items: T[];
  next_cursor?: string | null;
}
