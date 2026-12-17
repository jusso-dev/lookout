import { CUSTOM_PRESET } from "../../lib/interval";
import { makeWatch } from "../../test/fixtures";
import {
  initialValues,
  isValidAllowlistHost,
  mapServerErrors,
  toWatchInput,
  validateAllowlistField,
  validateUrl,
  validateWatch,
  type WatchFormValues,
} from "./validation";

const base: WatchFormValues = {
  ...initialValues(),
  url: "https://example.com",
};

describe("validateUrl", () => {
  it.each([
    ["", "Enter the URL to watch"],
    ["example.com", "Enter a full URL, starting with https:// or http://"],
    ["ftp://example.com", "URL must start with https:// or http://"],
    ["javascript:alert(1)", "URL must start with https:// or http://"],
    [`https://e.com/${"a".repeat(2048)}`, "URL must be 2,048 characters or fewer"],
  ])("%s is rejected", (url, msg) => {
    expect(validateUrl(url)).toBe(msg);
  });

  it("accepts http and https", () => {
    expect(validateUrl("http://a.test")).toBeUndefined();
    expect(validateUrl(" https://a.test/x?y=1 ")).toBeUndefined();
  });
});

describe("isValidAllowlistHost / validateAllowlistField", () => {
  it("accepts valid domain hostnames and rejects invalid ones", () => {
    expect(isValidAllowlistHost("cdn.example.com")).toBe(true);
    expect(isValidAllowlistHost("CDN.EXAMPLE.COM.")).toBe(true);
    expect(isValidAllowlistHost("localhost")).toBe(false);
    expect(isValidAllowlistHost("https://cdn.example.com")).toBe(false);
    expect(isValidAllowlistHost("*.example.com")).toBe(false);
    expect(isValidAllowlistHost("127.0.0.1")).toBe(false);
    expect(validateAllowlistField(["cdn.example.com"])).toBeUndefined();
    expect(validateAllowlistField(["not a host"])).toMatch(/is not a host name/);
  });
});

describe("validateWatch", () => {
  it("passes valid input", () => {
    expect(validateWatch(base)).toEqual({});
  });

  it("enforces the 60 second minimum on custom intervals", () => {
    const e = validateWatch({
      ...base,
      interval: { preset: CUSTOM_PRESET, amount: "30", unit: "seconds" },
    });
    expect(e.interval).toBe("Interval must be at least 60 seconds");
  });

  it("rejects invalid CSS selectors but allows XPath prefixes", () => {
    const e = validateWatch({ ...base, ignore_selectors: ["div[", ".ok"] });
    expect(e.ignore_selectors).toBe('"div[" is not a valid CSS selector');
    expect(
      validateWatch({
        ...base,
        include_selectors: ["xpath://main/div", "/html/body/main", "(//section)[1]"],
      }),
    ).toEqual({});
  });

  it("validates cron expressions and active hours", () => {
    expect(validateWatch({ ...base, schedule_kind: "cron", cron: "0 9 * *" }).schedule).toMatch(
      /five fields/,
    );
    expect(validateWatch({ ...base, schedule_kind: "cron", cron: "0 9 * * 1-5" })).toEqual({});
    expect(
      validateWatch({
        ...base,
        active_hours_enabled: true,
        active_hours_start: "09:00",
        active_hours_end: "09:00",
      }).schedule,
    ).toMatch(/differ/);
    expect(
      validateWatch({
        ...base,
        active_hours_enabled: true,
        active_hours_days: [],
      }).schedule,
    ).toMatch(/at least one day/);
  });

  it("validates request options, triggers, allowlist and retention", () => {
    expect(
      validateWatch({
        ...base,
        extract_mode: "json",
        request_method: "HEAD",
      }).request,
    ).toMatch(/HEAD returns no body/);

    expect(
      validateWatch({
        ...base,
        request_timeout_secs: "999",
      }).request,
    ).toMatch(/1 to 120/);

    expect(
      validateWatch({
        ...base,
        trigger_min_change_percent: "150",
      }).trigger_rules,
    ).toMatch(/0 and 100/);

    const multi = validateWatch({
      ...base,
      script_allowlist: ["bad_host"],
      retention_days: "-1",
      retention_snapshots: "abc",
    });
    expect(multi.script_allowlist).toMatch(/is not a host name/);
    expect(multi.retention_days).toMatch(/whole number/);
    expect(multi.retention_snapshots).toMatch(/whole number/);
  });
});

describe("toWatchInput", () => {
  it("trims, drops blank selectors and nulls an empty name", () => {
    const input = toWatchInput({
      ...base,
      url: "  https://example.com  ",
      name: "  ",
      ignore_selectors: [" .clock ", "", "  "],
    });
    expect(input).toMatchObject({
      name: null,
      url: "https://example.com",
      interval_secs: 300,
      enabled: true,
      include_selectors: [],
      exclude_selectors: [],
      ignore_selectors: [".clock"],
      extract_mode: "html",
      ai_enabled: false,
    });
  });

  it("preserves stored headers as null when unchanged and sends replaced values", () => {
    const watch = makeWatch({
      request: {
        method: "POST",
        user_agent: "Bot/1",
        timeout_secs: 30,
        header_names: ["authorization", "x-api-key"],
        body_set: true,
      },
    });
    const vals = initialValues(watch);
    vals.request_headers[1]!.value = "new-key";
    vals.request_body_mode = "clear";
    const input = toWatchInput(vals, watch);
    expect(input.request).toEqual({
      method: "POST",
      user_agent: "Bot/1",
      timeout_secs: 30,
      headers: { authorization: null, "x-api-key": "new-key" },
      body: null,
    });
  });
});

describe("mapServerErrors", () => {
  it("maps API field names onto form fields", () => {
    expect(
      mapServerErrors({
        interval_secs: "too small",
        url: "bad",
        "ignore_selectors[2]": "bad selector",
        schedule: "bad cron",
        script_allowlist: "bad host",
        other: "x",
      }),
    ).toEqual({
      interval: "too small",
      url: "bad",
      ignore_selectors: "bad selector",
      schedule: "bad cron",
      script_allowlist: "bad host",
    });
  });
});

describe("initialValues", () => {
  it("prefills from an existing watch", () => {
    const v = initialValues(
      makeWatch({
        interval_secs: 120,
        ignore_selectors: [".a"],
        schedule: { kind: "cron", cron: "0 9 * * 1-5", timezone: "Australia/Sydney" },
        ai_enabled: true,
        retention_days: 30,
      }),
    );
    expect(v.interval).toEqual({ preset: CUSTOM_PRESET, amount: "2", unit: "minutes" });
    expect(v.ignore_selectors).toEqual([".a"]);
    expect(v.schedule_kind).toBe("cron");
    expect(v.cron).toBe("0 9 * * 1-5");
    expect(v.timezone).toBe("Australia/Sydney");
    expect(v.ai_enabled).toBe(true);
    expect(v.retention_days).toBe("30");
  });
});
