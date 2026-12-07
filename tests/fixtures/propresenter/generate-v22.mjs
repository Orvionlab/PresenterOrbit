// Usage: node generate-v22.mjs <path to loro-crdt/nodejs/index.js>
//        node generate-v22.mjs --registry
import { rmSync } from "node:fs";
import { resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath, pathToFileURL } from "node:url";

const id = (number) => `00000000-0000-0000-0000-${String(number).padStart(12, "0")}`;
if (process.argv[2] === "--registry") {
  const target = fileURLToPath(new URL("registry-v1.sqlite3", import.meta.url));
  rmSync(target, { force: true });
  const registry = new DatabaseSync(target);
  registry.exec(`CREATE TABLE workspaces (
    local_uuid TEXT PRIMARY KEY NOT NULL,
    root_path TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    cloud_uuid TEXT UNIQUE,
    schema_version TEXT NOT NULL,
    availability TEXT NOT NULL
  )`);
  const insert = registry.prepare("INSERT INTO workspaces VALUES (?, ?, ?, NULL, '22.9.0', ?)");
  insert.run(id(1), `/original/Workspaces/${id(1)}`, "Sunday Service", "local");
  insert.run(id(2), `/original/Workspaces/${id(2)}`, "Rehearsal", "local");
  insert.run(id(3), `/original/Workspaces/${id(3)}`, "Cloud Only", "remote");
  registry.close();
  process.exit(0);
}

const { LoroDoc } = await import(pathToFileURL(resolve(process.argv[2])).href);
const target = fileURLToPath(new URL("workspace-v22.sqlite3", import.meta.url));
rmSync(target, { force: true });
const database = new DatabaseSync(target);
database.exec(`CREATE TABLE workspace_streams (
  document_id BLOB NOT NULL,
  scope INTEGER NOT NULL,
  kind TEXT NOT NULL,
  core_path TEXT,
  availability INTEGER NOT NULL,
  snapshot BLOB,
  PRIMARY KEY(document_id, scope)
)`);
const insert = database.prepare("INSERT INTO workspace_streams VALUES (?, ?, ?, ?, ?, ?)");
function record(number, kind, value, path = null, scope = 0) {
  const document = new LoroDoc();
  document.setPeerId("42");
  for (const [key, field] of Object.entries(value)) document.getMap("root").set(key, field);
  insert.run(Buffer.from(id(number).replaceAll("-", ""), "hex"), scope, kind, path, 0, document.export({ mode: "snapshot" }));
}
const tag = (name, value) => ({ __tag: name, [name]: value });
const url = (path) => ({ RelativeFilePath: tag("local", { root: 10, path }) });
const node = (number, name, kind, fields, children = []) => ({
  meta: { uuid: id(number), name, Kind: tag(kind, fields) },
  children,
});
const color = { red: 1, green: 1, blue: 1, alpha: 1 };
const slide = (number, text) => ({
  uuid: id(number),
  size: { width: 1920, height: 1080 },
  elements: [{
    info: 3,
    element: {
      uuid: id(number + 100),
      name: "Fixture text",
      opacity: 1,
      bounds: { origin: { x: 100, y: 120 }, size: { width: 800, height: 400 } },
      text: {
        rtf_data: Buffer.from(`{\\rtf1\\ansi ${text}}`),
        attributes: { fill: tag("text_solid_fill", color) },
      },
    },
  }],
});
const slideAction = (number, text) => ({
  uuid: id(number), type: 11, isEnabled: true,
  ActionTypeData: tag("slide", { Slide: tag("presentation", { base_slide: slide(number + 20, text) }) }),
});
record(1, "LibraryData", {
  rootLibrary: { ChildType: tag("libraryChildren", { libraries: [
    { url: url("Libraries/Fixture") },
    { url: url("Libraries/Empty") },
  ] }) },
});
record(2, "Presentation", {
  uuid: id(2), name: "Fixture presentation", notes: "Fixture notes",
  cues: {
    [id(3)]: { uuid: id(3), name: "Second cue", isEnabled: false, actions: [slideAction(13, "Second line")] },
    [id(4)]: { uuid: id(4), name: "First cue", isEnabled: true, actions: [slideAction(14, "First line"), {
      uuid: id(25), type: 2, isEnabled: true,
      ActionTypeData: tag("media", {
        element: { uuid: id(26), TypeProperties: tag("image", {
          source: { SourceType: tag("file", { url: url("Media/Assets/orbit-int12-image.png") }) },
        }) },
      }),
    }] },
  },
  cue_group_placements: [node(5, "Verse", "group", { name: "Verse" }, [
    node(4, "First cue", "cue", {}),
    node(3, "Second cue", "cue", {}),
  ])],
}, "Fixture/fixture");
record(6, "PlaylistLibrary", {
  playlists: [node(7, "Services", "group", {}, [node(8, "Sunday", "playlist", {}, [
    node(9, "Fixture presentation", "item", {
      ItemType: tag("presentation", { document_path: url("Libraries/Fixture/fixture.pro") }),
    }),
  ])])],
});
const mediaItem = (number, name, file) => node(number, name, "item", {
  ItemType: tag("cue", { uuid: id(number + 100), name, actions: [{
    uuid: id(number + 200), type: 2, isEnabled: true,
    ActionTypeData: tag("media", {
      element: { uuid: id(number + 300), TypeProperties: tag("image", file) },
    }),
  }] }),
});
const mediaUrl = url("Media/Assets/orbit-int12-image.png");
record(200, "PlaylistMedia", {
  playlists: [node(201, "Graphics", "group", {}, [node(202, "Walk-in", "playlist", {}, [
    mediaItem(203, "Migrated background", {
      source: { SourceType: { __tag: null } },
      file: { local_url: mediaUrl },
    }),
    mediaItem(204, "New background", {
      source: { SourceType: tag("file", { url: mediaUrl }) },
    }),
  ])])],
});
record(10, "Timers", { timers: [{ uuid: id(11), name: "Fixture timer" }] });
record(10, "Timers", { timers: [{
  uuid: id(11), configuration: { TimerType: tag("countdown", { duration: 300 }) },
}] }, null, 1);
const themeSlide = slide(31, "Theme line one\\par Theme line two");
const layer = themeSlide.elements[0];
const gradient = (length) => tag("text_gradient_fill", {
  gradient: { type: 0, angle: 90, length, stops: [{ color }, { color: { ...color, red: 0 } }] },
});
layer.element.text.attributes.fill = gradient(1);
layer.reveal_type = 1;
layer.childBuilds = [
  { index: 0, uuid: id(41), start: 0 },
  { index: 1, uuid: id(42), start: 0 },
];
themeSlide.element_build_order_v2 = [id(41), id(42)];
const zeroLengthSlide = slide(35, "Zero length");
zeroLengthSlide.elements[0].element.text.attributes.fill = gradient(0);
const customLengthSlide = slide(36, "Custom length");
customLengthSlide.elements[0].element.text.attributes.fill = gradient(0.5);
const reveals = [
  ["Mask Reveal", "1F5074C8-6F81-45F6-ABC9-BF6EDBEDF1A2", 2, 128],
  ["Blur Reveal", "8448FC67-6E70-4B7F-AC7A-A423952E69FC", 4, 8],
  ["Blur Random Reveal", "E33DBC2C-502B-4D1E-8C97-95B51D1E9E60", 1, 0],
  ["Fade Reveal", "D455B154-7036-4F88-8242-0D6B9B4F9418", 1, 32],
  ["Zoom Blur Reveal", "FD363A7E-3204-46BD-B2DB-43F8BD842091", 8, 0],
  ["Zoom Reveal", "4CD58DE3-5427-477E-A549-F88B09C025B8", 2, 0],
].map(([name, render_id, grouping, direction], index) => {
  const reveal = slide(50 + index, "\\fs160 Alpha bravo\\par Charlie delta");
  const element = reveal.elements[0];
  const variables = [{ name: "Grouping", Type: tag("grouping", { grouping }) }];
  if (direction) variables.push({ name: "Direction", Type: tag("direction", { direction }) });
  if (index !== 0) {
    variables.push({ name: "Motion", Type: tag("motion", { motion: 8 }) });
    variables.push({ name: "Motion Style", Type: tag("motion_style", { motion_style: 4 }) });
  }
  const transition = { duration: 8, effect: { enabled: true, name, render_id, variables } };
  element.build_in = { uuid: id(60 + index), elementUUID: element.element.uuid, start: 3, transition };
  element.build_out = { uuid: id(70 + index), elementUUID: element.element.uuid, start: 0, transition };
  reveal.element_build_order_v2 = [element.build_in.uuid, element.build_out.uuid];
  return reveal;
});
record(12, "Theme", { slides: [themeSlide, zeroLengthSlide, customLengthSlide, ...reveals].map(base_slide => ({
  name: "Fixture layout", base_slide,
})) }, "Fixture Design/Theme");
record(16, "Stage", { layouts: [{ uuid: id(15), name: "Fixture stage", slide: slide(32, "Stage text") }] });
record(17, "CommunicationDevices", { devices: [] });
record(18, "Messages", { messages: [] });
record(19, "Props", { prop_collections: [{ uuid: id(20), name: "Empty props", cues: [] }] });
record(21, "Workspace", { masks: [], digital_audio_setup: {} });
database.close();
