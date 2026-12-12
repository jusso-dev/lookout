/**
 * The mock user's password, held apart from the mock `db` on purpose: the
 * e2e build saves `db` to sessionStorage across reloads, and a credential
 * must never be part of that. After a reload it is the default again.
 */
export const MOCK_PASSWORD = "correct horse battery";

let current = MOCK_PASSWORD;

export function passwordMatches(candidate: string): boolean {
  return candidate === current;
}

export function setPassword(next: string) {
  current = next;
}

export function resetPassword() {
  current = MOCK_PASSWORD;
}
