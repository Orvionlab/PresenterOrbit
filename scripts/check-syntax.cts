const { createHash } = require("node:crypto");
const { existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");
const { spawnSync } = require("node:child_process");

const roots = ["scripts"];
const files = [];

function walk(dir) {
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    const stat = statSync(path);

    if (stat.isDirectory()) {
      walk(path);
      continue;
    }

    if (/\.(?:cts|mts)$/.test(path)) {
      files.push(path);
    }
  }
}

for (const root of roots) {
  walk(root);
}

// Only reuse successful local checks with the same parser, flags, path and source.
const cache = join("node_modules", ".cache", "orbit-syntax");
const reuse = !process.env.CI;
if (reuse) mkdirSync(cache, { recursive: true });

for (const file of files) {
  const marker = join(cache, createHash("sha256").update(file).digest("hex"));
  const fingerprint = createHash("sha256")
    .update(JSON.stringify([process.version, process.env.NODE_OPTIONS, file]))
    .update(readFileSync(file))
    .digest("hex");
  if (reuse && existsSync(marker) && readFileSync(marker, "utf8") === fingerprint) continue;

  const result = spawnSync(process.execPath, ["--check", file], {
    encoding: "utf8",
  });

  if (result.error) throw result.error;
  if (result.status !== 0) {
    process.stderr.write(result.stderr);
    process.exit(result.status ?? 1);
  }
  if (reuse) writeFileSync(marker, fingerprint);
}

console.log(`Syntax OK (${files.length} files)`);
