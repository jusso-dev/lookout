import type {
  AiStatusInfo,
  Channel,
  ChangeDetail,
  Delivery,
  ImportReport,
  PaletteColour,
  RetentionPolicy,
  Snapshot,
  Tag,
  Watch,
} from "../api/types";

const T0 = "2026-12-01T10:00:00Z";

export const TAG_PALETTE: PaletteColour[] = [
  { name: "slate", hex: "#475569" },
  { name: "red", hex: "#B91C1C" },
  { name: "orange", hex: "#C2410C" },
  { name: "amber", hex: "#A16207" },
  { name: "green", hex: "#15803D" },
  { name: "teal", hex: "#0F766E" },
  { name: "cyan", hex: "#0E7490" },
  { name: "blue", hex: "#1D4ED8" },
  { name: "violet", hex: "#6D28D9" },
  { name: "pink", hex: "#BE185D" },
];

export const DEFAULT_RETENTION_POLICY: RetentionPolicy = {
  days: 90,
  snapshots: 200,
  errors_days: 30,
  deliveries_days: 90,
  audit_days: 365,
};

export function makeAiStatus(overrides: Partial<AiStatusInfo> = {}): AiStatusInfo {
  return {
    enabled: true,
    provider: "openai-compatible",
    model: "gpt-4o-mini",
    prompt_version: "v1",
    daily_call_budget: 200,
    calls_today: 14,
    tokens_today: 18420,
    budget_remaining: 186,
    budget_exhausted: false,
    resets_at: "2026-12-13T00:00:00Z",
    ...overrides,
  };
}

export function makeTag(overrides: Partial<Tag> = {}): Tag {
  return {
    id: "ttttttt1-tttt-4ttt-8ttt-ttttttttttt1",
    name: "Production",
    colour: "#0F766E",
    created_at: T0,
    watch_count: 1,
    ...overrides,
  };
}

export function makeWatch(overrides: Partial<Watch> = {}): Watch {
  return {
    id: "11111111-1111-4111-8111-111111111111",
    name: "Example home page",
    url: "https://example.com/",
    interval_secs: 300,
    enabled: true,
    ignore_selectors: [],
    include_selectors: [],
    exclude_selectors: [],
    baseline_snapshot_id: null,
    severity_overrides: {},
    script_allowlist: [],
    ignore_robots: false,
    alert_min_severity: null,
    ai_enabled: false,
    extract_mode: "html",
    json_path: null,
    ignore_text: [],
    ignore_regex: [],
    ignore_whitespace: false,
    ignore_case: false,
    trigger_rules: {},
    request: {
      method: "GET",
      user_agent: null,
      timeout_secs: null,
      header_names: [],
      body_set: false,
    },
    schedule: {},
    retention_days: null,
    retention_snapshots: null,
    render_mode: "http",
    viewport_width: 1280,
    viewport_height: 800,
    wait_until: "networkidle",
    visual_threshold_pct: 1,
    mask_selectors: [],
    last_render_fallback_reason: null,
    include_empty_checks: 0,
    selector_warning: false,
    unreviewed_count: 0,
    tags: [],
    last_checked_at: "2026-12-11T09:55:00Z",
    next_check_at: "2026-12-11T10:00:00Z",
    last_changed_at: "2026-12-10T08:00:00Z",
    consecutive_failures: 0,
    last_error: null,
    created_at: T0,
    updated_at: T0,
    ...overrides,
  };
}

export const SAMPLE_DIFF = `--- a
+++ b
@@ -1,4 +1,4 @@
 <title>Example</title>
-<h1>Welcome</h1>
+<h1>Hacked by nobody</h1>
+<script src="https://evil.example/x.js"></script>
 <p>Footer</p>
`;

export function makeChange(overrides: Partial<ChangeDetail> = {}): ChangeDetail {
  return {
    id: "22222222-2222-4222-8222-222222222222",
    watch_id: "11111111-1111-4111-8111-111111111111",
    watch_name: "Example home page",
    watch_url: "https://example.com/",
    created_at: "2026-12-10T08:00:00Z",
    from_fetched_at: "2026-12-10T07:55:00Z",
    to_fetched_at: "2026-12-10T08:00:00Z",
    from_snapshot_id: "99999999-9999-4999-8999-999999999991",
    to_snapshot_id: "99999999-9999-4999-8999-999999999992",
    added_lines: 2,
    removed_lines: 1,
    reviewed_at: null,
    severity: "high",
    visual_change_pct: null,
    has_visual_diff: false,
    from_has_screenshot: false,
    to_has_screenshot: false,
    to_render_mode: "http",
    to_render_fallback_reason: null,
    watch_render_mode: "http",
    diff: SAMPLE_DIFF,
    signals: [
      {
        rule_id: "defacement_phrase",
        severity: "high",
        message: 'Page contains "hacked by"',
        details: { phrase: "hacked by" },
        compared_to: "previous",
      },
      {
        rule_id: "new_script_src",
        severity: "medium",
        message: "New script from evil.example (https://evil.example/x.js)",
        details: { hosts: ["evil.example"], urls: ["https://evil.example/x.js"] },
        compared_to: "previous",
      },
    ],
    ...overrides,
  };
}

export function makeSnapshot(overrides: Partial<Snapshot> = {}): Snapshot {
  return {
    id: "33333333-3333-4333-8333-333333333333",
    watch_id: "11111111-1111-4111-8111-111111111111",
    fetched_at: "2026-12-11T09:55:00Z",
    status_code: 200,
    content_hash: "abc123",
    final_url: "https://example.com/",
    truncated: false,
    error: null,
    duration_ms: 120,
    render_mode: "http",
    has_screenshot: false,
    render_fallback_reason: null,
    ...overrides,
  };
}

export function makeChannel(overrides: Partial<Channel> = {}): Channel {
  return {
    id: "aaaaaaa1-aaaa-4aaa-8aaa-aaaaaaaaaaa1",
    kind: "webhook",
    name: "Ops webhook",
    config: { url: "https://hooks.example.com/lookout" },
    min_severity: "none",
    enabled: true,
    secret_set: true,
    created_at: T0,
    updated_at: T0,
    ...overrides,
  };
}

export function makeDelivery(overrides: Partial<Delivery> = {}): Delivery {
  return {
    id: "ddddddd1-dddd-4ddd-8ddd-ddddddddddd1",
    change_id: "22222222-2222-4222-8222-222222222222",
    channel_id: "aaaaaaa1-aaaa-4aaa-8aaa-aaaaaaaaaaa1",
    channel_name: "Ops webhook",
    channel_kind: "webhook",
    status: "sent",
    attempts: 1,
    next_attempt_at: null,
    last_status_code: 200,
    last_error: null,
    created_at: "2026-12-10T08:00:01Z",
    sent_at: "2026-12-10T08:00:02Z",
    ...overrides,
  };
}

export function makeImportReport(overrides: Partial<ImportReport> = {}): ImportReport {
  return {
    id: "231c0000-0000-4000-8000-000000000001",
    source: "lookout",
    dry_run: false,
    conflict_policy: "skip",
    created_at: "2026-12-11T10:00:00Z",
    summary: {
      total: 2,
      mapped: 1,
      mapped_with_changes: 0,
      skipped: 1,
      created: 1,
      overwritten: 0,
    },
    report: {
      warnings: [],
      items: [
        {
          kind: "watch",
          index: 0,
          name: "Imported site",
          url: "https://imported.example/",
          status: "mapped",
          action: "create",
          reasons: [],
          id: "11111111-1111-4111-8111-111111111119",
        },
        {
          kind: "watch",
          index: 1,
          name: "Duplicate site",
          url: "https://example.com/",
          status: "skipped",
          action: "none",
          reasons: ["already watched"],
        },
      ],
    },
    ...overrides,
  };
}
