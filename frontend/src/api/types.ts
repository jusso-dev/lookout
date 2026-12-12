// Hand-written API types matching the shared contract. Replace with
// generated types once the OpenAPI document lands (Epic 10).

export type Uuid = string;
/** RFC 3339 UTC timestamp. */
export type Timestamp = string;

export interface TagRef {
  id: Uuid;
  name: string;
  colour: string;
}

export interface Tag extends TagRef {
  created_at: Timestamp;
  watch_count: number;
}

export interface PaletteColour {
  name: string;
  hex: string;
}

export interface TagList {
  items: Tag[];
  palette: PaletteColour[];
}

export const EXTRACT_MODES = ["html", "text", "json"] as const;
export type ExtractMode = (typeof EXTRACT_MODES)[number];

export const REQUEST_METHODS = ["GET", "HEAD", "POST"] as const;
export type RequestMethod = (typeof REQUEST_METHODS)[number];

export interface TriggerRules {
  appears?: string[];
  disappears?: string[];
  regex?: string[];
  min_change_percent?: number | null;
}

export interface WatchRequestView {
  /** Usually a `RequestMethod`. */
  method: string;
  user_agent: string | null;
  timeout_secs: number | null;
  header_names: string[];
  body_set: boolean;
}

export interface WatchRequestInput {
  method?: RequestMethod;
  user_agent?: string | null;
  timeout_secs?: number | null;
  /** `null` keeps the stored value for that header name; string sets/replaces it. */
  headers?: Record<string, string | null>;
  /** String sets/replaces body, `null` clears it, omitted keeps stored body. */
  body?: string | null;
}

export interface ActiveHoursSpec {
  start: string;
  end: string;
  /** ISO weekdays: 1 (Monday) to 7 (Sunday). */
  days: number[];
}

export interface ScheduleSpec {
  kind?: "interval" | "cron";
  cron?: string;
  timezone?: string;
  active_hours?: ActiveHoursSpec;
}

export interface SchedulePreviewInput {
  schedule?: ScheduleSpec | null;
  interval_secs?: number | null;
}

export interface SchedulePreview {
  schedule: ScheduleSpec;
  description: string | null;
  next_runs: Timestamp[];
}

export interface Watch {
  id: Uuid;
  name: string | null;
  url: string;
  interval_secs: number;
  enabled: boolean;
  ignore_selectors: string[];
  include_selectors: string[];
  exclude_selectors: string[];
  baseline_snapshot_id?: Uuid | null;
  severity_overrides?: Record<string, Severity>;
  script_allowlist?: string[];
  ignore_robots?: boolean;
  alert_min_severity?: Severity | null;
  ai_enabled?: boolean;
  extract_mode?: ExtractMode;
  json_path?: string | null;
  ignore_text?: string[];
  ignore_regex?: string[];
  ignore_whitespace?: boolean;
  ignore_case?: boolean;
  trigger_rules?: TriggerRules;
  request?: WatchRequestView;
  schedule?: ScheduleSpec;
  retention_days?: number | null;
  retention_snapshots?: number | null;
  include_empty_checks?: number;
  selector_warning?: boolean;
  tags?: TagRef[];
  last_checked_at: Timestamp | null;
  next_check_at: Timestamp | null;
  last_changed_at: Timestamp | null;
  consecutive_failures: number;
  last_error: string | null;
  created_at: Timestamp;
  updated_at: Timestamp;
  /** Optional: used when the API provides it, otherwise derived client-side. */
  unreviewed_count?: number;
}

export interface WatchInput {
  name: string | null;
  url: string;
  interval_secs: number;
  enabled: boolean;
  ignore_selectors: string[];
  include_selectors: string[];
  exclude_selectors: string[];
  severity_overrides?: Record<string, Severity>;
  script_allowlist?: string[];
  ignore_robots?: boolean;
  alert_min_severity?: Severity | null;
  ai_enabled?: boolean;
  extract_mode?: ExtractMode;
  json_path?: string | null;
  ignore_text?: string[];
  ignore_regex?: string[];
  ignore_whitespace?: boolean;
  ignore_case?: boolean;
  trigger_rules?: TriggerRules;
  request?: WatchRequestInput | null;
  schedule?: ScheduleSpec | null;
  retention_days?: number | null;
  retention_snapshots?: number | null;
}

export type WatchPatch = Partial<WatchInput>;

export interface OffsetPage<T> {
  items: T[];
  total: number;
}

export interface CursorPage<T> {
  items: T[];
  next_cursor: string | null;
}

export const SEVERITIES = ["none", "low", "medium", "high", "critical"] as const;
export type Severity = (typeof SEVERITIES)[number];

export type SignalComparison = "previous" | "baseline";

export interface Signal {
  rule_id: string;
  severity: Severity;
  message: string;
  details?: Record<string, unknown> | null;
  /** Which earlier version this signal compared against ("previous" or "baseline"). */
  compared_to?: SignalComparison;
}

export interface ChangeSummary {
  id: Uuid;
  watch_id: Uuid;
  created_at: Timestamp;
  severity?: Severity | null;
  reviewed_at: Timestamp | null;
  /** Optional extras the API may include. */
  watch_name?: string | null;
  watch_url?: string | null;
  signal_count?: number;
  added_lines?: number;
  removed_lines?: number;
}

export interface ChangeDetail extends ChangeSummary {
  from_snapshot_id?: Uuid | null;
  to_snapshot_id?: Uuid | null;
  from_fetched_at?: Timestamp | null;
  to_fetched_at?: Timestamp | null;
  diff: string;
  signals: Signal[];
  severity: Severity;
  /**
   * AI fields arrive with Epic 5. All optional: older servers omit them and
   * the UI hides the AI panel. Values are untrusted model output.
   */
  ai_summary?: string | null;
  /** Usually an `AiVerdict`; unknown values are shown as text. */
  ai_verdict?: string | null;
  /** 0 to 1. */
  ai_confidence?: number | null;
  ai_reasons?: string[] | null;
  /** Usually an `AiStatus`. */
  ai_status?: string | null;
  ai_model?: string | null;
  ai_error?: string | null;
  prev_id?: Uuid | null;
  next_id?: Uuid | null;
}

export const AI_VERDICTS = ["likely_defacement", "benign_churn", "uncertain"] as const;
export type AiVerdict = (typeof AI_VERDICTS)[number];

/** Lifecycle of AI analysis on a change. */
export const AI_STATUSES = ["pending", "done", "failed", "skipped", "budget_exhausted"] as const;
export type AiStatus = (typeof AI_STATUSES)[number];

export interface Snapshot {
  id: Uuid;
  watch_id: Uuid;
  fetched_at: Timestamp;
  status_code: number | null;
  content_hash: string | null;
  final_url: string | null;
  truncated: boolean;
  error: string | null;
  duration_ms?: number | null;
}

export const CHANNEL_KINDS = ["webhook", "slack", "email"] as const;
export type ChannelKind = (typeof CHANNEL_KINDS)[number];

/** Alert channel. Secrets are write-only: only `secret_set` comes back. */
export interface Channel {
  id: Uuid;
  /** Usually a `ChannelKind`. */
  kind: string;
  name: string;
  config: { url?: string } & Record<string, unknown>;
  min_severity: Severity;
  enabled: boolean;
  secret_set: boolean;
  created_at: Timestamp;
  updated_at: Timestamp;
}

export interface ChannelInput {
  kind?: ChannelKind;
  name?: string;
  url?: string;
  /** Only sent when set or replaced. Never read back. */
  secret?: string;
  min_severity?: Severity;
  enabled?: boolean;
}

export interface ChannelTestResult {
  ok: boolean;
  status_code: number | null;
  error: string | null;
  delivery_id: Uuid;
}

export const DELIVERY_STATUSES = ["pending", "sent", "failed", "dead"] as const;
export type DeliveryStatus = (typeof DELIVERY_STATUSES)[number];

export interface Delivery {
  id: Uuid;
  change_id: Uuid;
  channel_id: Uuid;
  channel_name: string;
  channel_kind: string;
  /** Usually a `DeliveryStatus`. */
  status: string;
  attempts: number;
  next_attempt_at: Timestamp | null;
  last_status_code: number | null;
  last_error: string | null;
  created_at: Timestamp;
  sent_at: Timestamp | null;
}

export interface Rule {
  id: string;
  description: string;
  default_severity: Severity;
}

export interface RuleWeight {
  severity: Severity;
  points: number;
}

export interface RuleList {
  items: Rule[];
  weights?: RuleWeight[];
}

export interface AiStatusInfo {
  enabled: boolean;
  provider: string;
  model: string | null;
  prompt_version: string;
  daily_call_budget: number;
  calls_today: number;
  tokens_today: number;
  budget_remaining: number;
  budget_exhausted: boolean;
  resets_at: Timestamp;
}

export interface RetentionPolicy {
  days: number;
  snapshots: number;
  errors_days: number;
  deliveries_days: number;
  audit_days: number;
}

export interface RetentionOverrides {
  days?: number | null;
  snapshots?: number | null;
  errors_days?: number | null;
  deliveries_days?: number | null;
  audit_days?: number | null;
}

export interface PruneReport {
  dry_run: boolean;
  changes: number;
  snapshots: number;
  error_snapshots: number;
  deliveries: number;
  audit_entries: number;
  bytes: number;
  started_at: Timestamp;
  duration_ms: number;
}

export interface RetentionSettings {
  effective: RetentionPolicy;
  overrides: RetentionOverrides;
  defaults: RetentionPolicy;
  last_prune: PruneReport | null;
}

export type RetentionSource = "watch" | "settings" | "default";

export interface EffectiveRetentionField {
  value: number;
  source: RetentionSource;
}

export interface WatchRetention {
  days: EffectiveRetentionField;
  snapshots: EffectiveRetentionField;
  errors_days: EffectiveRetentionField;
  summary: string;
}

export interface StorageTotals {
  snapshots: number;
  snapshot_bytes: number;
  changes: number;
  change_bytes: number;
  deliveries: number;
  total_bytes: number;
}

export interface WatchStorageUsage extends StorageTotals {
  watch_id: Uuid;
  name: string;
  url: string;
}

export interface StorageSummary {
  total: StorageTotals;
  database_bytes: number | null;
  top_watches: WatchStorageUsage[];
}

export type ExportSection = "watches" | "channels" | "tags" | "settings" | "history";
export const EXPORT_SECTIONS: readonly ExportSection[] = [
  "watches",
  "channels",
  "tags",
  "settings",
  "history",
];

export type ConflictPolicy = "skip" | "rename" | "overwrite";
export type BulkFormat = "list" | "csv" | "opml";

export interface BulkImportInput {
  format: BulkFormat;
  content: string;
  interval_secs?: number;
  tags?: string[];
}

export type ImportItemKind = "watch" | "channel" | "tag" | "settings";
export type ImportItemStatus = "mapped" | "mapped_with_changes" | "skipped";
export type ImportItemAction = "create" | "overwrite" | "none";

export interface ImportReportItem {
  /** Usually an `ImportItemKind`. */
  kind: string;
  index: number;
  name: string;
  url?: string | null;
  status: ImportItemStatus;
  action: ImportItemAction;
  reasons: string[];
  id?: Uuid | null;
}

export interface ImportSummary {
  total: number;
  mapped: number;
  mapped_with_changes: number;
  skipped: number;
  created: number;
  overwritten: number;
}

export interface ImportJobSummary {
  id: Uuid;
  source: string;
  dry_run: boolean;
  /** Usually a `ConflictPolicy`. */
  conflict_policy: string;
  created_at: Timestamp;
  summary: ImportSummary;
}

export interface ImportReport extends ImportJobSummary {
  report: {
    warnings: string[];
    items: ImportReportItem[];
  };
}

export interface FilterPreviewInput {
  url: string;
  include_selectors: string[];
  exclude_selectors: string[];
  ignore_selectors: string[];
}

export interface FilterPreview {
  text: string;
  warnings: string[];
  /** Elements matched per selector, same order as the input lists. */
  matches?: {
    include_selectors: number[];
    exclude_selectors: number[];
    ignore_selectors: number[];
  };
  final_url?: string;
  status_code?: number;
}

/** RFC 9457 Problem Details object (`application/problem+json`). */
export interface ProblemDetails {
  type: string;
  title: string;
  status: number;
  detail: string;
  request_id?: string;
  code?: string;
  details?: Record<string, unknown>;
}

/** Legacy v0.1 error envelope kept for mock compatibility. */
export interface ApiErrorBody {
  error: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

// --- Accounts (Epic 6) ---------------------------------------------------------

export type Role = "owner" | "editor" | "viewer";
export const ROLES: readonly Role[] = ["owner", "editor", "viewer"];

export interface User {
  id: Uuid;
  email: string;
  display_name: string;
}

export interface WorkspaceRef {
  id: Uuid;
  name: string;
}

export interface Workspace extends WorkspaceRef {
  role: Role;
}

/** `GET /auth/session`, and the body of setup, login and workspace switch. */
export interface SessionState {
  authenticated: boolean;
  auth_mode: "password" | "none";
  setup_required: boolean;
  user: User | null;
  workspace: WorkspaceRef | null;
  role: Role | null;
  csrf_token: string | null;
}

export interface Me {
  auth_mode: "password" | "none";
  user: User | null;
  workspace: WorkspaceRef;
  role: Role;
  workspaces: Workspace[];
}

export interface SessionInfo {
  id: Uuid;
  ip: string | null;
  user_agent: string | null;
  created_at: Timestamp;
  last_seen_at: Timestamp;
  expires_at: Timestamp;
  current: boolean;
}

export interface ApiToken {
  id: Uuid;
  name: string;
  prefix: string;
  role: Role;
  created_at: Timestamp;
  last_used_at: Timestamp | null;
  expires_at: Timestamp | null;
  revoked_at: Timestamp | null;
}

export interface CreatedToken extends ApiToken {
  /** The full token. Only returned once, at creation. */
  secret: string;
}

export interface Member {
  user_id: Uuid;
  email: string;
  display_name: string;
  role: Role;
  joined_at: Timestamp;
}

export interface Items<T> {
  items: T[];
}
