import { readDiffMode, writeDiffMode } from "./mode";

describe("diff mode storage", () => {
  it("defaults to inline and remembers split", () => {
    expect(readDiffMode()).toBe("inline");
    writeDiffMode("split");
    expect(readDiffMode()).toBe("split");
    writeDiffMode("inline");
    expect(window.localStorage.getItem("lookout.diffMode")).toBeNull();
  });

  it("falls back to inline when storage throws", () => {
    vi.spyOn(window.localStorage, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    vi.spyOn(window.localStorage, "setItem").mockImplementation(() => {
      throw new Error("denied");
    });
    expect(readDiffMode()).toBe("inline");
    expect(() => {
      writeDiffMode("split");
    }).not.toThrow();
  });
});
