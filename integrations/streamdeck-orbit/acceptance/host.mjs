import { WebSocketServer } from "ws";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { fileURLToPath } from "node:url";

export async function launchPlugin(node = process.execPath) {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  await once(server, "listening");
  const messages = [];
  let socket;
  server.on("connection", (connection) => {
    socket = connection;
    socket.on("message", (data) => messages.push(JSON.parse(data)));
  });
  const pluginId = "orbit-test-plugin-instance",
    actionId = "com.presenterorbit.control.command";
  const info = {
    application: { version: "7.0.3", platform: "windows", language: "en" },
    plugin: { uuid: "com.presenterorbit.control", version: "0.1.0.0" },
    devices: [{ id: "virtual-test-device", type: 0, name: "Virtual test device", size: { columns: 5, rows: 3 } }],
  };
  const child = spawn(
    node,
    [
      "bin/plugin.js",
      "-port",
      String(server.address().port),
      "-pluginUUID",
      pluginId,
      "-registerEvent",
      "registerPlugin",
      "-info",
      JSON.stringify(info),
    ],
    {
      cwd: fileURLToPath(new URL("../com.presenterorbit.control.sdPlugin/", import.meta.url)),
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    },
  );
  let output = "";
  child.stdout.on("data", (chunk) => {
    output += chunk;
  });
  child.stderr.on("data", (chunk) => {
    output += chunk;
  });
  const wait = async (predicate, timeout = 7000) => {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      const message = messages.find(predicate);
      if (message) return message;
      if (child.exitCode !== null) throw new Error(`Plugin exited ${child.exitCode}: ${output}`);
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    throw new Error(`Plugin event deadline expired. Events: ${messages.map((message) => message.event).join(", ")}`);
  };
  const send = (event, payload, context = "button-one") =>
    socket.send(JSON.stringify({ event, action: actionId, context, device: "virtual-test-device", payload }));
  const appearance = (settings) => ({
    settings,
    controller: "Keypad",
    coordinates: { column: 0, row: 0 },
    isInMultiAction: false,
    state: 0,
  });
  const close = async () => {
    child.kill();
    for (const client of server.clients) client.terminate();
    await new Promise((resolve) => server.close(resolve));
  };
  try {
    await wait((message) => message.event === "registerPlugin" && message.uuid === pluginId);
    await wait((message) => message.event === "getGlobalSettings" && message.context === pluginId);
  } catch (error) {
    await close();
    throw error;
  }
  return {
    messages,
    wait,
    send,
    appearance,
    close,
    globals: (settings) => send("didReceiveGlobalSettings", { settings }, pluginId),
  };
}
