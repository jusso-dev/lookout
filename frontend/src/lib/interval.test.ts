import { CUSTOM_PRESET, partsToSecs, secsToParts } from "./interval";

describe("interval presets", () => {
  it("maps preset seconds to the preset and back", () => {
    const parts = secsToParts(300);
    expect(parts.preset).toBe("300");
    expect(partsToSecs(parts)).toBe(300);
  });

  it.each([
    [120, "2", "minutes"],
    [36000, "10", "hours"],
    [75, "75", "seconds"],
  ])("non-preset %i seconds round-trips through custom", (secs, amount, unit) => {
    const parts = secsToParts(secs);
    expect(parts).toEqual({ preset: CUSTOM_PRESET, amount, unit });
    expect(partsToSecs(parts)).toBe(secs);
  });

  it("rejects non-integer custom amounts", () => {
    for (const amount of ["", "1.5", "-3", "abc", "0"]) {
      expect(partsToSecs({ preset: CUSTOM_PRESET, amount, unit: "minutes" })).toBeNull();
    }
  });

  it("returns null for an unknown preset", () => {
    expect(partsToSecs({ preset: "42", amount: "", unit: "minutes" })).toBeNull();
  });
});
