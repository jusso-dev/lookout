/**
 * Guess a starting selector from the changed text: a tag name, id or class
 * in a changed line of normalised HTML. Users always review it before saving.
 */
export function suggestSelector(changedText: string): string {
  const id = /\sid=["']([A-Za-z][\w-]*)["']/.exec(changedText);
  if (id) return `#${id[1] ?? ""}`;
  const cls = /\sclass=["']([A-Za-z][\w-]*)/.exec(changedText);
  if (cls) return `.${cls[1] ?? ""}`;
  return "";
}
