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

  it("validates and serialises email channels", () => {
    const empty = { ...channelValues(), kind: "email" as const };
    expect(validateChannel(empty, true).to).toMatch(/recipient/i);
    expect(validateChannel({ ...empty, to: "not-an-email" }, true).to).toMatch(/valid email/i);
    const valid = {
      ...empty,
      to: "ops@example.test, sec@example.test",
      min_severity: "high" as const,
    };
    expect(validateChannel(valid, true)).toEqual({});
    expect(toChannelInput(valid)).toEqual({
      kind: "email",
      to: ["ops@example.test", "sec@example.test"],
      min_severity: "high",
      enabled: true,
    });
    const existing = makeChannel({
      kind: "email",
      name: "Ops mail",
      config: { to: ["ops@example.test"] },
      secret_set: false,
    });
    const edited = { ...channelValues(existing), to: "ops@example.test, oncall@example.test" };
    expect(toChannelInput(edited, existing)).toEqual({
      to: ["ops@example.test", "oncall@example.test"],
    });
  });

  it("generates 64 hex characters", () => {
    const s = generateSecret();
    expect(s).toMatch(/^[0-9a-f]{64}$/);
    expect(generateSecret()).not.toBe(s);
  });

  it.each(["slack", "teams", "discord"] as const)(
    "validates and serialises %s incoming webhook channels without a separate secret",
    (kind) => {
      const empty = { ...channelValues(), kind };
      expect(validateChannel(empty, true).url).toBeDefined();
      expect(validateChannel(empty, true).secret).toBeUndefined();
      expect(validateChannel({ ...empty, url: "http://hooks.example.com/a" }, true).url).toMatch(
        /https:\/\//,
      );
      const valid = {
        ...empty,
        url: " https://hooks.example.com/incoming/token ",
        min_severity: "medium" as const,
      };
      expect(validateChannel(valid, true)).toEqual({});
      expect(toChannelInput(valid)).toEqual({
        kind,
        url: "https://hooks.example.com/incoming/token",
        min_severity: "medium",
        enabled: true,
      });
      const existing = makeChannel({
        kind,
        name: "Chat",
        config: { host: "hooks.example.com" },
        secret_set: true,
      });
      const kept = channelValues(existing);
      expect(kept.url).toBe("");
      expect(validateChannel(kept, false)).toEqual({});
      expect(toChannelInput(kept, existing)).toEqual({});
      expect(toChannelInput({ ...kept, url: "https://hooks.example.com/new" }, existing)).toEqual({
        url: "https://hooks.example.com/new",
      });
    },
  );
});
