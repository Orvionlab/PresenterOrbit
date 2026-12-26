import { spawnSync } from "node:child_process";
import { join } from "node:path";

// CI runs the gate sequentially and can reuse dev artifacts between steps.
const profile = process.env.CI ? [] : ["--profile", "lint"];
const result = spawnSync("cargo", ["clippy", ...profile, "--workspace", "--all-targets", "--", "-D", "warnings"], {
  cwd: join(import.meta.dirname, ".."),
  stdio: "inherit",
  shell: false,
});
if (result.error) throw result.error;
if (result.status !== 0) process.exitCode = result.status ?? 1;
