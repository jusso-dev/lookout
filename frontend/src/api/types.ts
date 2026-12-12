// Hand-written API types matching the shared contract. Replace with
// generated types once the OpenAPI document lands (Epic 10).

export type Uuid = string;
/** RFC 3339 UTC timestamp. */
export type Timestamp = string;

export interface Watch {
  id: Uuid;
  name: string | null;
  url: string;
  interval_secs: number;
  enabled: boolean;
  ignore_selectors: string[];
  include_selectors: string[];
  exclude_selectors: string[];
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

export interface Signal {
  rule_id: string;
  severity: Severity;
  message: string;
  details?: Record<string, unknown> | null;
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
