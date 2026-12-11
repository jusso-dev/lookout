import { makeChannel } from "../../test/fixtures";
import { channelValues, generateSecret, toChannelInput, validateChannel } from "./validation";

describe("channel validation", () => {
  it("requires url and a secret on create", () => {
    const e = validateChannel(channelValues(), true);
    expect(e.url).toBeDefined();
    expect(e.secret).toBe("Enter a signing secret");
  });

  it("keeps the stored secret when the field is left empty on edit", () => {
    const c = makeChannel();
    const v = channelValues(c);
    expect(v.secret).toBe("");
    expect(validateChannel(v, false)).toEqual({});
    expect(toChannelInput(v, c)).toEqual({});
  });

  it("rejects short or spaced secrets", () => {
    const v = { ...channelValues(makeChannel()), secret: "short" };
    expect(validateChannel(v, false).secret).toMatch(/16 to 512/);
    v.secret = "has a space in it, long enough";
    expect(validateChannel(v, false).secret).toMatch(/spaces/);
  });

  it("sends only changed fields on update", () => {
    const c = makeChannel();
    const v = { ...channelValues(c), min_severity: "high" as const, secret: "x".repeat(20) };
    expect(toChannelInput(v, c)).toEqual({ min_severity: "high", secret: "x".repeat(20) });
  });

  it("builds a full body on create", () => {
    const v = { ...channelValues(), url: " https://h.example/x ", secret: "s".repeat(16) };
    expect(toChannelInput(v)).toEqual({
      kind: "webhook",
      url: "https://h.example/x",
      secret: "s".repeat(16),
      min_severity: "none",
      enabled: true,
    });
  });

  it("generates 64 hex characters", () => {
    const s = generateSecret();
    expect(s).toMatch(/^[0-9a-f]{64}$/);
    expect(generateSecret()).not.toBe(s);
  });
});
