import { aiState, formatConfidence, verdictInfo } from "./ai";

describe("ai helpers", () => {
  it("labels verdicts with text, never colour alone", () => {
    expect(verdictInfo("likely_defacement")).toEqual({
      label: "Likely defacement",
      tone: "danger",
    });
    expect(verdictInfo("benign_churn").label).toBe("Benign churn");
    expect(verdictInfo("some_new_value")).toEqual({ label: "some new value", tone: "neutral" });
  });

  it("formats and clamps confidence", () => {
    expect(formatConfidence(0.824)).toBe("82%");
    expect(formatConfidence(1.7)).toBe("100%");
    expect(formatConfidence(-1)).toBe("0%");
    expect(formatConfidence(null)).toBeNull();
    expect(formatConfidence(Number.NaN)).toBeNull();
  });

  it("derives state from status or present fields", () => {
    expect(aiState({ ai_status: "pending" })).toBe("pending");
    expect(aiState({ ai_status: "budget_exhausted" })).toBe("budget_exhausted");
    expect(aiState({ ai_summary: "x" })).toBe("done");
    expect(aiState({ ai_status: "weird" })).toBe("none");
    expect(aiState({})).toBe("none");
  });
});
