// Queues a release run again when its only failures are jobs that GitHub cancelled for lack of a runner.
// Usage: node scripts/retry-release-runners.mts <run ID> <attempt> [--check]
import { execFileSync } from "node:child_process";

const [run, attempt, check] = process.argv.slice(2);
const repository = process.env.GITHUB_REPOSITORY;
if (!/^\d+$/.test(run ?? "") || !/^\d+$/.test(attempt ?? "") || !repository)
  throw new Error("Pass a run ID and attempt, and set GITHUB_REPOSITORY.");

type Job = { id: number; name: string; conclusion: string | null };

function api(path: string) {
  return JSON.parse(execFileSync("gh", ["api", `repos/${repository}/${path}`], { encoding: "utf8" }));
}

const { jobs } = api(`actions/runs/${run}/attempts/${attempt}/jobs?per_page=100`) as { jobs: Job[] };
const stopped = jobs.filter(({ conclusion }) => conclusion !== "success" && conclusion !== "skipped");
// A real failure or a manual cancellation needs a person.
const other = stopped.find(({ id }) => {
  const annotations = api(`check-runs/${id}/annotations`) as { message: string }[];
  return !annotations.some(({ message }) => message.includes("was not acquired by Runner"));
});
if (!stopped.length) {
  console.log("No job stopped.");
} else if (other) {
  console.log(`Nothing is retried: ${other.name} did not stop for lack of a runner.`);
} else {
  console.log(`Without a runner: ${stopped.map(({ name }) => name).join(", ")}.`);
  if (check !== "--check")
    execFileSync("gh", ["run", "rerun", run, "--failed", "--repo", repository], { stdio: "inherit" });
}
