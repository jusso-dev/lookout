// Verify src/api/generated.ts matches docs/openapi.json without modifying tracked files.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const GENERATED_PATH = "src/api/generated.ts";
const SPEC_PATH = "../docs/openapi.json";

const dir = mkdtempSync(join(tmpdir(), "lookout-openapi-"));
try {
  const tmpFile = join(dir, "generated.ts");
  execFileSync("pnpm", ["exec", "openapi-typescript", SPEC_PATH, "-o", tmpFile], {
    stdio: ["ignore", "ignore", "inherit"],
  });
  const raw = readFileSync(tmpFile, "utf8");
  const expected = execFileSync("pnpm", ["exec", "prettier", "--stdin-filepath", GENERATED_PATH], {
    input: raw,
    encoding: "utf8",
    stdio: ["pipe", "pipe", "inherit"],
  });
  let actual = "";
  try {
    actual = readFileSync(GENERATED_PATH, "utf8");
  } catch {
    actual = "";
  }
  if (actual !== expected) {
    console.error(
      `${GENERATED_PATH} is out of date with ${SPEC_PATH}.\n` +
        "Run `pnpm api:generate` in frontend/ (or `make ts-client`) to regenerate it.",
    );
    process.exit(1);
  }
  console.log(`${GENERATED_PATH} is up to date with ${SPEC_PATH}.`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
