import type { DiffMode } from "./parse";

const STORAGE_KEY = "lookout.diffMode";

/** The diff layout is remembered per browser. Storage errors fall back to inline. */
export function readDiffMode(): DiffMode {
  try {
    return window.localStorage.getItem(STORAGE_KEY) === "split" ? "split" : "inline";
  } catch {
    return "inline";
  }
}

export function writeDiffMode(mode: DiffMode): void {
  try {
    if (mode === "inline") window.localStorage.removeItem(STORAGE_KEY);
    else window.localStorage.setItem(STORAGE_KEY, mode);
  } catch {
    // Private mode or storage full: the choice lasts for this page only.
  }
}
