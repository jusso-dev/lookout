/**
 * Mask CSS selector regions on a rendered page before screenshot capture (#100).
 *
 * Every selector is validated against `document.querySelectorAll`. Invalid
 * selectors are collected and reported explicitly — never ignored silently.
 * Valid matched elements are blanked with a neutral opaque cover while
 * preserving layout geometry so sibling elements do not shift.
 */

export const MAX_MASK_SELECTORS = 50;
export const MAX_MASK_SELECTOR_LEN = 500;

/**
 * Basic structural validation before handing selectors to the page DOM.
 * @param {unknown} raw
 * @returns {{ ok: true, selectors: string[] } | { ok: false, invalid: string[], message: string }}
 */
export function normaliseMaskSelectors(raw) {
  if (raw === undefined || raw === null) {
    return { ok: true, selectors: [] };
  }
  if (!Array.isArray(raw)) {
    return {
      ok: false,
      invalid: [],
      message: "mask_selectors must be an array of CSS selector strings",
    };
  }
  if (raw.length > MAX_MASK_SELECTORS) {
    return {
      ok: false,
      invalid: [],
      message: `mask_selectors must have at most ${MAX_MASK_SELECTORS} entries`,
    };
  }
  const selectors = [];
  const invalid = [];
  for (const item of raw) {
    if (typeof item !== "string") {
      invalid.push(String(item));
      continue;
    }
    const trimmed = item.trim();
    if (!trimmed || trimmed.length > MAX_MASK_SELECTOR_LEN || /[\x00-\x1f\x7f]/.test(trimmed)) {
      invalid.push(item);
      continue;
    }
    selectors.push(trimmed);
  }
  if (invalid.length > 0) {
    return {
      ok: false,
      invalid,
      message: `Invalid mask selectors: ${invalid.map((s) => JSON.stringify(s)).join(", ")}`,
    };
  }
  return { ok: true, selectors };
}

/**
 * Evaluate and apply masks inside a Playwright `Page`.
 *
 * Returns `{ maskedCount, invalidSelectors }`. Callers must treat any non-empty
 * `invalidSelectors` as an error so invalid selectors are never silently ignored.
 *
 * @param {import("playwright-core").Page} page
 * @param {string[]} selectors
 * @returns {Promise<{ maskedCount: number, invalidSelectors: string[] }>}
 */
export async function applyMasksOnPage(page, selectors) {
  if (!selectors || selectors.length === 0) {
    return { maskedCount: 0, invalidSelectors: [] };
  }
  return page.evaluate((sels) => {
    const invalidSelectors = [];
    const matched = new Set();

    for (const sel of sels) {
      try {
        const nodes = document.querySelectorAll(sel);
        for (const el of nodes) {
          if (el instanceof HTMLElement || el instanceof SVGElement) {
            matched.add(el);
          }
        }
      } catch {
        invalidSelectors.push(sel);
      }
    }

    if (invalidSelectors.length > 0) {
      return { maskedCount: 0, invalidSelectors };
    }

    // Blank matched regions with a neutral cover while keeping their box size.
    for (const el of matched) {
      const htmlEl = /** @type {HTMLElement} */ (el);
      htmlEl.setAttribute("data-lookout-masked", "true");
      htmlEl.style.setProperty("background", "#808080", "important");
      htmlEl.style.setProperty("background-image", "none", "important");
      htmlEl.style.setProperty("color", "transparent", "important");
      htmlEl.style.setProperty("border-color", "#808080", "important");
      htmlEl.style.setProperty("box-shadow", "none", "important");
      htmlEl.style.setProperty("text-shadow", "none", "important");
      // Hide descendants (images, SVGs, nested text) without collapsing the box.
      for (const child of htmlEl.querySelectorAll("*")) {
        if (child instanceof HTMLElement || child instanceof SVGElement) {
          child.style.setProperty("visibility", "hidden", "important");
        }
      }
      if (htmlEl.tagName === "IMG" || htmlEl.tagName === "VIDEO" || htmlEl.tagName === "CANVAS") {
        // Replaced elements draw their own bitmap; hide image content inside a
        // solid box by setting opacity on content or replacing with blank SVG.
        htmlEl.style.setProperty("filter", "brightness(0) invert(0.5)", "important");
      }
    }

    return { maskedCount: matched.size, invalidSelectors: [] };
  }, selectors);
}
