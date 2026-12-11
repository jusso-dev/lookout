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
  ai_summary?: string | null;
  ai_verdict?: string | null;
  prev_id?: Uuid | null;
  next_id?: Uuid | null;
}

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

export interface ApiErrorBody {
  error: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}
