// Creates the synthetic Orbit data folder for the acceptance runners. The app itself creates the workspace, so
// this script only adds its fixture records and never duplicates the database schema.
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const fs = require("node:fs");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");

const argument = process.argv.slice(2).find((value) => value.startsWith("--app="));
assert.ok(argument, "Use --app=PATH to select the orbit-app executable.");
const app = path.resolve(argument.slice("--app=".length));
assert.ok(fs.statSync(app).isFile(), `Not an executable: ${app}`);
const folder = path.resolve(__dirname, "../../../.tmp/ctl14");
const data = path.join(folder, "data");
const password = "ctl14-synthetic-test-only";
const port = 5194;

async function createWorkspace() {
  const child = spawn(app, ["--data-dir", data], { stdio: "inherit" });
  const exited = once(child, "exit");
  exited.catch(() => {});
  const authorization = `Basic ${Buffer.from(`presenter-orbit:${password}`).toString("base64")}`;
  try {
    const deadline = Date.now() + 60000;
    let answer = "no response";
    while (Date.now() < deadline) {
      if (child.exitCode !== null) throw new Error(`Orbit exited with ${child.exitCode}.`);
      try {
        const response = await fetch(`http://127.0.0.1:${port}/api/v1/status`, {
          headers: { authorization },
          signal: AbortSignal.timeout(2000),
        });
        const status = await response.json();
        if (status.workspacePath) return path.resolve(status.workspacePath);
        answer = `${response.status} ${JSON.stringify(status)}`.slice(0, 500);
      } catch (error) {
        if (error.cause?.code !== "ECONNREFUSED" && error.name !== "TimeoutError") throw error;
      }
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
    throw new Error(`Orbit did not report a workspace within 60 seconds: ${answer}`);
  } finally {
    child.kill();
    await exited;
  }
}

function addFixture(workspace) {
  const database = new DatabaseSync(workspace);
  try {
    database.exec("BEGIN IMMEDIATE");
    const metadata = JSON.parse(database.prepare("SELECT payload FROM workspace_metadata WHERE id = 1").get().payload);
    metadata.title = "Companion Acceptance";
    metadata.countdownTimers = [
      { id: "ctl14-timer", name: "Companion Timer", durationSeconds: 60, allowsOverrun: false, type: "countdown" },
    ];
    metadata.macros = [
      {
        id: "ctl14-macro",
        title: "Companion Clear",
        actions: [{ id: "clear-props", type: "clear", targetLayer: "prop", enabled: true }],
      },
    ];
    database.prepare("UPDATE workspace_metadata SET payload = ? WHERE id = 1").run(JSON.stringify(metadata));
    const insert = (table, value) =>
      database
        .prepare(`INSERT INTO ${table} (id, position, payload) VALUES (?, 0, ?)`)
        .run(value.id, JSON.stringify(value));
    insert("presentations", {
      id: "ctl14-presentation",
      title: "Companion Presentation",
      slides: [
        { id: "ctl14-slide-1", label: "First", content: "Companion first cue" },
        { id: "ctl14-slide-2", label: "Second", content: "Companion second cue" },
      ],
    });
    database.exec("DELETE FROM libraries");
    insert("libraries", { id: "ctl14-library", title: "Companion Test", itemIds: ["ctl14-presentation"] });
    database.exec("COMMIT");
  } finally {
    database.close();
  }
}

(async () => {
  fs.rmSync(data, { recursive: true, force: true });
  fs.mkdirSync(data, { recursive: true });
  fs.writeFileSync(
    path.join(data, "settings.json"),
    JSON.stringify({
      audioSettings: { main: { enabled: false }, sdiNdi: { enabled: false } },
      remoteSettings: {
        enabled: true,
        port,
        apiEnabled: true,
        apiPassword: password,
        mcpEnabled: false,
        proPresenterEnabled: false,
        stageEnabled: false,
        midiEnabled: false,
      },
    }),
  );
  fs.writeFileSync(path.join(folder, "password.txt"), password);
  const workspace = await createWorkspace();
  const inside = path.relative(fs.realpathSync.native(data), fs.realpathSync.native(workspace));
  assert.ok(inside.startsWith(`Workspaces${path.sep}`), `Orbit opened a workspace outside the fixture: ${workspace}`);
  addFixture(workspace);
  console.log(`Fixture ready. Start Orbit with:\n"${app}" --data-dir "${data}"`);
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
