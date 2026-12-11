import type { Channel, ChangeDetail, Delivery, Snapshot, Watch } from "../api/types";

const T0 = "2026-12-01T10:00:00Z";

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
    created_at: "2026-12-10T08:00:00Z",
    from_fetched_at: "2026-12-10T07:55:00Z",
    to_fetched_at: "2026-12-10T08:00:00Z",
    from_snapshot_id: "99999999-9999-4999-8999-999999999991",
    to_snapshot_id: "99999999-9999-4999-8999-999999999992",
    reviewed_at: null,
    severity: "high",
    diff: SAMPLE_DIFF,
    signals: [
      {
        rule_id: "defacement_phrase",
        severity: "high",
        message: 'Page contains "hacked by"',
        details: { phrase: "hacked by" },
      },
      {
        rule_id: "new_script_source",
        severity: "medium",
        message: "New script host evil.example",
        details: null,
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
