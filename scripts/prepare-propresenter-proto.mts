import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, renameSync, rmSync } from "node:fs";
import { join } from "node:path";

const upstream = "https://github.com/greyshirtguy/ProPresenter7-Proto.git";
const reference = "ab67c6ad9c52e7dacba191044239296330fa309e"; // ProPresenter 22.0.1
const cache = join(import.meta.dirname, "..", "vendor", "ProPresenter7-Proto");
const mode = process.argv[2];
if (process.argv.length > 3 || ![undefined, "--latest", "--check-latest", "--report-latest"].includes(mode)) {
  throw new Error("Usage: npm run proto:prepare -- [--latest | --check-latest | --report-latest]");
}

function git(...args: string[]) {
  return execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], timeout: 60_000 }).trim();
}

function prepare(revision: string) {
  if (!/^[0-9a-f]{40}$/.test(revision)) {
    throw new Error("Expected an immutable ProPresenter schema commit.");
  }
  const directory = join(cache, revision);
  if (existsSync(directory)) return directory;

  mkdirSync(cache, { recursive: true });
  const staged = mkdtempSync(join(cache, ".prepare-"));
  try {
    git("-C", staged, "init", "--quiet");
    git("-C", staged, "fetch", "--quiet", "--depth=1", upstream, revision);
    git("-C", staged, "checkout", "--quiet", "--detach", revision);
    try {
      renameSync(staged, directory);
    } catch (error) {
      if (!existsSync(directory)) throw error;
    }
  } finally {
    rmSync(staged, { recursive: true, force: true });
  }
  return directory;
}

const revision = mode ? git("ls-remote", "--exit-code", upstream, "HEAD").split("\t")[0] : reference;
const directory = prepare(revision);
const version = git("-C", directory, "show", `${revision}:autogen-proto/version.txt`);
const release = /^(\d+)(?:\.(\d+))?(?:\.(\d+))?,\d+$/.exec(version);
if (!release) throw new Error("Unrecognized ProPresenter version metadata.");
console.log(`ProPresenter autogen-proto ${version} (${revision}) prepared in ${directory}.`);

if ((mode === "--check-latest" || mode === "--report-latest") && revision !== reference) {
  git("-C", directory, "fetch", "--quiet", "--depth=1", upstream, reference);
  const diff = spawnSync(
    "git",
    ["-C", directory, "diff", "--exit-code", "--name-status", reference, revision, "--", ":(glob)**/*.proto"],
    { stdio: "inherit", timeout: 60_000 },
  );
  if (diff.error) throw diff.error;
  if (diff.status === 1) {
    const message = `Upstream ProPresenter ${version} has changed .proto files. Review the changes and run the importer E2E suite before updating the reference.`;
    if (mode === "--check-latest") throw new Error(message);
    console.log(`::warning title=ProPresenter schemas changed::${message}`);
  } else if (diff.status === 0) {
    console.log("The latest upstream commit has the same .proto files as the importer's reference.");
  } else {
    throw new Error(`ProPresenter schema comparison failed (${diff.signal ?? diff.status}).`);
  }
}

if (mode === "--check-latest" && process.env.GITHUB_OUTPUT) {
  const [, major, minor = "0", patch = "0"] = release;
  appendFileSync(process.env.GITHUB_OUTPUT, `version=${major}.${minor}.${patch}\n`);
}
