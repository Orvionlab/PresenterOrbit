import "./prepare-video.mts";
import { spawnSync } from "node:child_process";

for (const executable of ["ffmpeg", "ffprobe"]) {
  const result = spawnSync(executable, ["-version"], { stdio: "ignore", timeout: 5000 });
  if (result.status !== 0) {
    const detail = result.error?.message ?? `exit status ${result.status ?? result.signal}`;
    console.error(`End-to-end tests require a working ${executable} on PATH (${detail}).`);
    process.exit(1);
  }
}

// Cargo links the app for the integration tests. Pass that path to the GPUI harness too.
const command = ["test", "-p", "orbit-app"];
const build = spawnSync("cargo", [...command, "--no-run", "--message-format=json-render-diagnostics"], {
  encoding: "utf8",
  maxBuffer: 64 * 1024 * 1024,
  stdio: ["inherit", "pipe", "inherit"],
});
if (build.error) throw build.error;
if (build.status !== 0) process.exit(build.status ?? 1);

const artifacts = build.stdout
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
const app = artifacts.find(
  (artifact) =>
    artifact.reason === "compiler-artifact" &&
    artifact.target.name === "orbit-app" &&
    artifact.target.kind.includes("bin") &&
    !artifact.profile.test &&
    artifact.executable,
)?.executable;
if (!app) throw new Error("Cargo did not report the orbit-app executable for end-to-end tests.");

// Count the compiled scenarios. The crash test also launches an ignored helper as a child process.
let scenarios = 0;
for (const artifact of artifacts) {
  if (artifact.reason !== "compiler-artifact" || !artifact.profile.test || !artifact.executable) continue;
  const list = spawnSync(artifact.executable, ["--list", "--format", "terse"], { encoding: "utf8" });
  if (list.error) throw list.error;
  if (list.status !== 0) throw new Error(`Could not list E2E tests: ${list.stderr}`);
  scenarios += list.stdout
    .split(/\r?\n/)
    .filter((line) => line.endsWith(": test") && line !== "stand_in_controller: test").length;
}
if (scenarios !== 5) {
  throw new Error(
    `Expected the five core E2E workflows, found ${scenarios}. See docs/e2e-testing.md before changing the suite.`,
  );
}

const tests = spawnSync("cargo", [...command, "--", "--test-threads=1"], {
  stdio: "inherit",
  env: { ...process.env, PRESENTER_ORBIT_E2E_EXECUTABLE: app },
});
if (tests.error) throw tests.error;
process.exitCode = tests.status ?? 1;
