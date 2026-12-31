import "./prepare-video.mts";
import { spawnSync } from "node:child_process";

for (const executable of ["ffmpeg"]) {
  const result = spawnSync(executable, ["-version"], { stdio: "ignore", timeout: 5000 });
  if (result.status !== 0) {
    const detail = result.error?.message ?? `exit status ${result.status ?? result.signal}`;
    console.error(`End-to-end tests require a working ${executable} on PATH (${detail}).`);
    process.exit(1);
  }
}

// Cargo links the app for the integration tests. Pass that path to the GPUI harness too.
const build = spawnSync("cargo", ["test", "-p", "orbit-app", "--no-run", "--message-format=json-render-diagnostics"], {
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
const harnesses: string[] = [];
let scenarios = 0;
for (const artifact of artifacts) {
  if (artifact.reason !== "compiler-artifact" || !artifact.profile.test || !artifact.executable) continue;
  const listTests = (...args: string[]) => {
    const list = spawnSync(artifact.executable, ["--list", "--format", "terse", ...args], { encoding: "utf8" });
    if (list.error) throw list.error;
    if (list.status !== 0) throw new Error(`Could not list E2E tests: ${list.stderr}`);
    return list.stdout.split(/\r?\n/).filter((line) => line.endsWith(": test"));
  };
  const ignored = listTests("--ignored");
  const controller = artifact.target.name === "output_process";
  if (controller ? ignored.length !== 1 || ignored[0] !== "stand_in_controller: test" : ignored.length !== 0)
    throw new Error(
      `Only the output_process child controller may be ignored. Found in ${artifact.target.name}: ${ignored.join(", ")}`,
    );
  harnesses.push(artifact.executable);
  scenarios += listTests().length - ignored.length;
}
if (scenarios !== 5) {
  throw new Error(
    `Expected the five core E2E workflows, found ${scenarios}. See docs/e2e-testing.md before changing the suite.`,
  );
}

// Run the exact binaries counted above without acquiring the Cargo build lock again.
for (const harness of harnesses) {
  const tests = spawnSync(harness, ["--test-threads=1"], {
    cwd: new URL("../crates/orbit-app/", import.meta.url),
    stdio: "inherit",
    env: { ...process.env, PRESENTER_ORBIT_E2E_EXECUTABLE: app },
  });
  if (tests.error) throw tests.error;
  if (tests.status !== 0) {
    const reason = tests.signal ?? `exit status ${tests.status}`;
    console.error(`E2E harness ${harness} failed (${reason}).`);
    process.exit(tests.status ?? 1);
  }
}
