import { CUSTOM_PRESET } from "../../lib/interval";
import { makeWatch } from "../../test/fixtures";
import {
  initialValues,
  mapServerErrors,
  toWatchInput,
  validateUrl,
  validateWatch,
  type WatchFormValues,
} from "./validation";

const base: WatchFormValues = {
  name: "",
  url: "https://example.com",
  interval: { preset: "300", amount: "", unit: "minutes" },
  enabled: true,
  include_selectors: [],
  exclude_selectors: [],
  ignore_selectors: [],
};

describe("validateUrl", () => {
  it.each([
    ["", "Enter the URL to watch"],
    ["example.com", "Enter a full URL, starting with https:// or http://"],
    ["ftp://example.com", "URL must start with https:// or http://"],
    ["javascript:alert(1)", "URL must start with https:// or http://"],
    [`https://e.com/${"a".repeat(2048)}`, "URL must be 2048 characters or fewer"],
  ])("%s is rejected", (url, msg) => {
    expect(validateUrl(url)).toBe(msg);
  });

  it("accepts http and https", () => {
    expect(validateUrl("http://a.test")).toBeUndefined();
    expect(validateUrl(" https://a.test/x?y=1 ")).toBeUndefined();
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

  it("rejects invalid CSS selectors", () => {
    const e = validateWatch({ ...base, ignore_selectors: ["div[", ".ok"] });
    expect(e.ignore_selectors).toBe('"div[" is not a valid CSS selector');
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
    expect(input).toEqual({
      name: null,
      url: "https://example.com",
      interval_secs: 300,
      enabled: true,
      include_selectors: [],
      exclude_selectors: [],
      ignore_selectors: [".clock"],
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
        other: "x",
      }),
    ).toEqual({ interval: "too small", url: "bad", ignore_selectors: "bad selector" });
  });
});

describe("initialValues", () => {
  it("prefills from an existing watch", () => {
    const v = initialValues(makeWatch({ interval_secs: 120, ignore_selectors: [".a"] }));
    expect(v.interval).toEqual({ preset: CUSTOM_PRESET, amount: "2", unit: "minutes" });
    expect(v.ignore_selectors).toEqual([".a"]);
  });
});
