import { spawnSync } from "node:child_process";
import { join } from "node:path";

const result = spawnSync("cargo", ["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"], {
  cwd: join(import.meta.dirname, ".."),
  stdio: "inherit",
  shell: false,
});
if (result.error) throw result.error;
if (result.status !== 0) process.exitCode = result.status ?? 1;
