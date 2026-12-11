// Verify a Lookout webhook in Node.js (18+). Pass the raw header values and
// the raw body as a Buffer, before any JSON parsing.
import { createHmac, timingSafeEqual } from "node:crypto";

const TOLERANCE_SECS = 300;

export function verifyLookoutWebhook(
  secret,
  timestamp,
  signature,
  body,
  now = Math.floor(Date.now() / 1000),
) {
  if (!/^\d{1,15}$/.test(timestamp ?? "")) return false;
  if (Math.abs(now - Number(timestamp)) > TOLERANCE_SECS) return false; // possible replay
  const expected = Buffer.from(
    "v1=" + createHmac("sha256", secret).update(`${timestamp}.`).update(body).digest("hex"),
  );
  const given = Buffer.from(signature ?? "");
  // Constant-time comparison.
  return given.length === expected.length && timingSafeEqual(given, expected);
}
