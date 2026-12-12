// Print the Vitest coverage totals as a Markdown table (for the CI job summary).
import { readFileSync } from "node:fs";

const { total } = JSON.parse(readFileSync("coverage/coverage-summary.json", "utf8"));
const rows = ["statements", "branches", "functions", "lines"].map(
  (k) => `| ${k} | ${total[k].pct}% | ${total[k].covered}/${total[k].total} |`,
);
console.log(
  ["### Frontend coverage", "", "| Metric | % | Covered |", "| --- | --- | --- |", ...rows].join(
    "\n",
  ),
);
