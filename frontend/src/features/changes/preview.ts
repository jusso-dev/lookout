/**
 * Policy for the rendered preview. It is the first element of the frame
 * document, and CSP can only be tightened by later content, so the page
 * cannot load scripts, styles from the network, images, fonts or frames.
 */
export const PREVIEW_CSP =
  "default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action 'none'; base-uri 'none'";

/**
 * Wrap untrusted snapshot text for `srcdoc`. Combined with `sandbox=""`
 * (no scripts, forms, popups, top navigation or same-origin access) and the
 * app's own CSP, which srcdoc frames inherit, nothing in it can run.
 */
export function previewDocument(body: string): string {
  return `<!doctype html><meta http-equiv="Content-Security-Policy" content="${PREVIEW_CSP}"><meta name="referrer" content="no-referrer">${body}`;
}
