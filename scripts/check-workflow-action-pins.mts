import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import workflowActionPins from "./maintenance/workflow-action-pins.cts";

const workflowDirectory = join(import.meta.dirname, "..", ".github", "workflows");
const actionDirectory = join(import.meta.dirname, "..", ".github", "actions");
const files = readdirSync(workflowDirectory)
  .filter((name) => /\.ya?ml$/i.test(name))
  .map((name) => `.github/workflows/${name}`);
for (const name of readdirSync(actionDirectory, { recursive: true })) {
  if (/action\.ya?ml$/i.test(name)) files.push(`.github/actions/${name}`);
}
const violations = files.flatMap((workflowPath) => {
  return workflowActionPins.findUnpinnedWorkflowActions(
    readFileSync(join(import.meta.dirname, "..", workflowPath), "utf8"),
    workflowPath,
  );
});

if (violations.length > 0) {
  console.error(`Unpinned GitHub Actions:\n${violations.join("\n")}`);
  process.exitCode = 1;
} else {
  console.log("GitHub Actions use immutable commit SHAs.");
}
