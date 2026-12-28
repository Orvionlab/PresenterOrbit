import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";

const { GITHUB_REF, GITHUB_SHA, GITHUB_REPOSITORY, GITHUB_OUTPUT, PACKAGE_RUN_ID } = process.env;
if (!GITHUB_OUTPUT || !GITHUB_REPOSITORY || !GITHUB_SHA) throw new Error("Missing GitHub release context.");
const tag = `v${JSON.parse(readFileSync("package.json", "utf8")).version}`;
// `next` is the runner of every second attempt, for when GitHub has none of the first kind.
const targets = [
  { runner: "macos-15", next: "macos-26", platform: "macos", arch: "arm64" },
  { runner: "macos-15-intel", next: "macos-26-intel", platform: "macos", arch: "x64" },
  { runner: "ubuntu-24.04", platform: "linux", arch: "x64" },
];
function api(path: string) {
  return JSON.parse(execFileSync("gh", ["api", `repos/${GITHUB_REPOSITORY}/${path}`], { encoding: "utf8" }));
}

let sha = GITHUB_SHA;
const reuse: string[] = [];
if (PACKAGE_RUN_ID) {
  if (!/^\d+$/.test(PACKAGE_RUN_ID) || GITHUB_REF !== `refs/heads/${tag}-publish`)
    throw new Error("Recovery requires a numeric run ID and the matching publish branch.");
  sha = api(`commits/${tag}`).sha;
  const run = api(`actions/runs/${PACKAGE_RUN_ID}`);
  if (
    run.path !== ".github/workflows/release.yml" ||
    run.event !== "push" ||
    run.head_branch !== tag ||
    run.head_sha !== sha ||
    run.status !== "completed"
  )
    throw new Error("The original run does not match the release tag.");
  const { artifacts } = api(`actions/runs/${PACKAGE_RUN_ID}/artifacts`);
  for (const target of ["windows-x64", ...targets.map((t) => `${t.platform}-${t.arch}`)]) {
    const asset = artifacts.find((a: { name: string }) => a.name === `release-package-${target}`);
    if (asset?.expired) throw new Error(`The signed package for ${target} has expired.`);
    if (asset) reuse.push(target);
  }
} else if (GITHUB_REF !== `refs/tags/${tag}`) {
  throw new Error("Release tag does not match package.json.");
}
const pending = targets.filter((t) => !reuse.includes(`${t.platform}-${t.arch}`));
const outputs = {
  sha,
  tag,
  reuse: reuse.join(" "),
  windows: !reuse.includes("windows-x64"),
  targets: JSON.stringify(pending),
};
for (const [name, value] of Object.entries(outputs)) appendFileSync(GITHUB_OUTPUT, `${name}=${value}\n`);
