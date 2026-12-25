// Waits for Presenter Orbit CI on a commit and fails unless it passed.
// Usage: node scripts/require-green-ci.mts <commit SHA>
import { execFileSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";

const sha = process.argv[2];
const repository = process.env.GITHUB_REPOSITORY;
if (!sha || !/^[0-9a-f]{40}$/.test(sha) || !repository) throw new Error("Pass a commit SHA and set GITHUB_REPOSITORY.");

type Run = { id: number; event: string; status: string; html_url: string };
type Job = { name: string; conclusion: string | null; steps: unknown[] };

function api(path: string) {
  return JSON.parse(execFileSync("gh", ["api", `repos/${repository}/actions/${path}`], { encoding: "utf8" }));
}

const started = Date.now();
let run: Run | undefined;
while (true) {
  const { workflow_runs } = api(`workflows/gpui-ci.yml/runs?head_sha=${sha}&per_page=100`) as { workflow_runs: Run[] };
  // Pull request runs test a merge commit instead of this one.
  run = workflow_runs.find(({ event }) => event !== "pull_request");
  if (run?.status === "completed") break;
  if (!run && Date.now() - started > 5 * 60_000)
    throw new Error(`No CI run exists for ${sha}. Start Presenter Orbit CI on the release tag, then rerun this job.`);
  console.log(run ? `Waiting for ${run.html_url} (${run.status}).` : `Waiting for a CI run on ${sha}.`);
  await sleep(30_000);
}

const { jobs } = api(`runs/${run.id}/jobs?per_page=100`) as { jobs: Job[] };
const failures = ["GPUI Windows x64", "GPUI Linux x64", "GPUI macOS arm64"].flatMap((name) => {
  const job = jobs.find((candidate) => candidate.name === name);
  if (job?.conclusion === "success") return [];
  // GitHub cancels a job without any steps when it has no macOS runner available.
  if (name === "GPUI macOS arm64" && job?.conclusion === "cancelled" && job.steps.length === 0) {
    console.log(`::warning::${name} never got a runner, so this release was not tested on macOS.`);
    return [];
  }
  return [`${name}: ${job?.conclusion ?? "missing"}`];
});
if (failures.length) throw new Error(`CI did not pass for ${sha} (${run.html_url}):\n${failures.join("\n")}`);
console.log(`CI passed for ${sha}: ${run.html_url}`);
