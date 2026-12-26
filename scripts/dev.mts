import "./prepare-video.mts";
import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, renameSync, rmdirSync, statSync, unlinkSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const args = process.argv.slice(2);
if (args[0] === "--") args.shift();

function errorCode(error: unknown) {
  return (error as NodeJS.ErrnoException).code;
}

function isFileInUse(error: unknown) {
  return ["EACCES", "EBUSY", "EPERM"].includes(errorCode(error) ?? "");
}

function removeCopy(path: string) {
  try {
    unlinkSync(path);
  } catch (error) {
    if (isFileInUse(error)) return false;
    if (errorCode(error) !== "ENOENT") throw error;
  }
  return true;
}

function buildDevelopmentApp() {
  const windows = process.platform === "win32";
  const output = spawnSync(
    "cargo",
    [
      "build",
      "-p",
      "orbit-app",
      ...(windows ? ["--target-dir", join(root, "target", "dev-build")] : []),
      "--message-format=json-render-diagnostics",
    ],
    {
      cwd: root,
      env: windows
        ? { ...process.env, CARGO_BUILD_BUILD_DIR: process.env.CARGO_BUILD_BUILD_DIR ?? join(root, "target") }
        : process.env,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      stdio: ["inherit", "pipe", "inherit"],
    },
  );
  if (output.error) throw output.error;
  if (output.status !== 0) process.exit(output.status ?? 1);
  const executable = output.stdout
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line))
    .find(
      (message) => message.reason === "compiler-artifact" && message.target.name === "orbit-app" && message.executable,
    )?.executable;
  if (!executable) throw new Error("Cargo did not report the development executable.");
  return executable as string;
}

function updateMcpCopy(build: string, destination: string, staging: string) {
  const installed = statSync(destination, { throwIfNoEntry: false });
  const source = statSync(build);
  if (installed && installed.size === source.size && installed.mtimeMs >= source.mtimeMs) return;
  copyFileSync(build, staging);
  try {
    renameSync(staging, destination);
  } catch (error) {
    // MCP clients keep the previous bridge loaded until their stdio session ends.
    if (!isFileInUse(error) || !statSync(destination, { throwIfNoEntry: false })?.isFile()) throw error;
  } finally {
    removeCopy(staging);
  }
}

function launch(command: string, args: string[], env: NodeJS.ProcessEnv, cleanUp: () => void = () => {}) {
  const child = spawn(command, args, { cwd: root, env, stdio: "inherit" });
  const interrupt = () => child.kill("SIGINT");
  const terminate = () => child.kill("SIGTERM");
  process.on("SIGINT", interrupt);
  process.on("SIGTERM", terminate);
  child.on("error", (error) => console.error(error.message));
  child.on("close", (code, signal) => {
    process.off("SIGINT", interrupt);
    process.off("SIGTERM", terminate);
    cleanUp();
    process.exitCode = code ?? (signal === "SIGINT" ? 130 : 1);
  });
}

const build = buildDevelopmentApp();
if (process.platform === "win32") {
  const runtime = join(root, "target", "dev-run");
  mkdirSync(runtime, { recursive: true });
  const run = mkdtempSync(join(runtime, "run-"));
  const staged = join(run, "orbit-app.exe");
  const executable = join(runtime, "orbit-app.exe");
  const mcp = join(runtime, "orbit-mcp.exe");
  updateMcpCopy(join(dirname(build), "orbit-mcp.exe"), mcp, join(run, "orbit-mcp-next.exe"));
  const env = { ...process.env, PRESENTER_ORBIT_DEV_MCP_EXECUTABLE: mcp };
  // Windows Firewall remembers the executable path. Keep it stable across development builds.
  copyFileSync(build, staged);
  let command = executable;
  try {
    renameSync(staged, executable);
  } catch (error) {
    // A surviving output process can still hold the previous executable open.
    if (!isFileInUse(error) || !statSync(executable, { throwIfNoEntry: false })?.isFile()) throw error;
    command = staged;
    console.warn("Orbit is still in use. This temporary copy has a separate Windows Firewall path.");
  }
  if (command === executable) rmdirSync(run);
  launch(command, args, env, () => {
    if (command === staged && removeCopy(staged)) rmdirSync(run);
  });
} else {
  const directory = dirname(build);
  const mcp = join(directory, "Presenter Orbit - MCP bridge");
  updateMcpCopy(join(directory, "orbit-mcp"), mcp, join(directory, `orbit-mcp-next-${process.pid}`));
  launch(build, args, { ...process.env, PRESENTER_ORBIT_DEV_MCP_EXECUTABLE: mcp });
}
