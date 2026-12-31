// The macOS and Linux halves of scripts/package-gpui.mts. Written but untested on those systems.
import { chmod, cp, mkdir, readFile, symlink, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";
import { createInterface } from "node:readline/promises";
import { verifyMacAdHocBundle, verifyMacDiskImage, verifyOsSignature } from "./os-code-signing.mts";
import { preparePackageFfmpeg, verifyBundledFfmpeg } from "./package-ffmpeg.mts";

const bridgeName = "Presenter Orbit - MCP bridge";

type Context = {
  projectRoot: string;
  packaging: string;
  version: string;
  architecture: "x64" | "arm64";
  updater: boolean;
  osSigning: { signer: string } | undefined;
  outputRoot: string;
  staging: string;
  productName: string;
  binary: string;
  bridge: string;
  stageApplication: (
    root: string,
    layout: { resources: string; ffmpegDirectory?: string; ffmpegSources?: string },
  ) => Promise<void>;
  record: (path: string) => Promise<void>;
  run: (command: string, args: string[], cwd?: string, env?: NodeJS.ProcessEnv) => Promise<void>;
  writeUpdateRelease: (artifact: string, fileName: string) => Promise<void>;
};

// ---------------------------------------------------------------- macOS (untested)

async function confirmNotarization(submission: string, payload: string) {
  const terminal = createInterface({ input: process.stdin, output: process.stdout });
  try {
    console.log(`In another terminal, submit with xcrun notarytool submit --wait: ${submission}`);
    console.log(`After acceptance, run xcrun stapler staple on: ${payload}`);
    if ((await terminal.question("Type 'stapled' to verify and continue: ")).trim() !== "stapled")
      throw new Error("Manual notarization was not confirmed.");
  } finally {
    terminal.close();
  }
}

export async function packageMacos(context: Context) {
  const {
    packaging,
    version,
    architecture,
    osSigning,
    staging,
    productName,
    outputRoot,
    binary,
    stageApplication,
    record,
    run,
    updater,
    writeUpdateRelease,
  } = context;
  const app = join(staging, `${productName}.app`);
  const contents = join(app, "Contents");
  const resources = join(contents, "Resources");
  const macos = join(contents, "MacOS");
  await mkdir(macos, { recursive: true });
  await stageApplication(app, { resources, ffmpegDirectory: macos, ffmpegSources: join(resources, "ffmpeg-source") });
  await cp(binary, join(macos, productName));
  await cp(context.bridge, join(macos, bridgeName));
  await chmod(join(macos, bridgeName), 0o755);
  await chmod(join(macos, productName), 0o755);
  await cp(join(packaging, "icons", "icon.icns"), join(resources, "icon.icns"));
  const plist = (await readFile(join(packaging, "macos", "Info.plist"), "utf8"))
    .replaceAll("__VERSION__", version.replace(/-.*$/u, ""))
    .replaceAll("__FULL_VERSION__", version);
  await writeFile(join(contents, "Info.plist"), plist);

  const entitlements = join(packaging, "macos", "Entitlements.plist");
  const identity = osSigning?.signer ?? "-";
  await run("codesign", [
    "--force",
    "--deep",
    "--sign",
    identity,
    "--entitlements",
    entitlements,
    ...(osSigning ? ["--options", "runtime", "--timestamp"] : []),
    app,
  ]);
  if (osSigning) {
    const submission = join(staging, "notarization.zip");
    await run("ditto", ["-c", "-k", "--keepParent", app, submission]);
    await confirmNotarization(submission, app);
    await verifyOsSignature("macos", app, osSigning.signer);
  } else await verifyMacAdHocBundle(app);

  const dmgRoot = join(staging, "dmg");
  await mkdir(dmgRoot, { recursive: true });
  await run("ditto", [app, join(dmgRoot, `${productName}.app`)]);
  await symlink("/Applications", join(dmgRoot, "Applications"));
  const dmg = join(outputRoot, `${productName}_${version}_${architecture}.dmg`);
  await run("hdiutil", ["create", "-volname", productName, "-srcfolder", dmgRoot, "-ov", "-format", "UDZO", dmg]);
  if (osSigning) {
    await run("codesign", ["--sign", identity, "--timestamp", dmg]);
    await confirmNotarization(dmg, dmg);
  }
  await verifyMacDiskImage(dmg, osSigning?.signer);
  await record(dmg);
  if (updater) {
    const archive = join(outputRoot, `${productName}.app.tar.gz`);
    await run("tar", ["-czf", archive, "-C", staging, `${productName}.app`]);
    await writeUpdateRelease(archive, basename(archive));
  }
}

// ---------------------------------------------------------------- Linux (untested)

export async function packageLinux(context: Context) {
  const {
    projectRoot,
    packaging,
    version,
    architecture,
    staging,
    productName,
    outputRoot,
    binary,
    stageApplication,
    record,
    run,
    updater,
    writeUpdateRelease,
  } = context;
  const name = "presenter-orbit";
  const documents = [
    ["orbitpackage", "Shared content"],
    ["orbitworkspace", "Workspace backup"],
    ["orbitbundle", "Presentation bundle"],
  ] as const;
  const mime = (ext: string) => `application/x-${ext}`;
  const installTypes = async (directory: string) => {
    const packages = join(directory, "usr", "share", "mime", "packages");
    await mkdir(packages, { recursive: true });
    await writeFile(
      join(packages, `${name}.xml`),
      `<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
${documents.map(([ext, title]) => `  <mime-type type="${mime(ext)}"><comment>Presenter Orbit - ${title}</comment><glob pattern="*.${ext}"/></mime-type>`).join("\n")}
</mime-info>
`,
    );
  };
  const desktop = `[Desktop Entry]\nType=Application\nName=${productName}\nComment=Presentation control and live output\nExec=${name} %f\nMimeType=${documents.map(([ext]) => mime(ext)).join(";")};\nIcon=${name}\nCategories=AudioVideo;Video;\nTerminal=false\n`;
  const target = architecture === "arm64" ? "aarch64-unknown-linux-gnu" : "x86_64-unknown-linux-gnu";
  const ffmpeg = await preparePackageFfmpeg(projectRoot, "linux", architecture, target);
  const stageLinux = async (directory: string) => {
    await stageApplication(directory, { resources: directory });
    for (const tool of ["ffmpeg", ffmpeg.videoLibrary]) await cp(join(ffmpeg.output, tool), join(directory, tool));
    const sources = join(directory, "ffmpeg-source");
    await cp(ffmpeg.source, sources, { recursive: true });
    await verifyBundledFfmpeg(join(directory, "ffmpeg"), "linux", architecture, sources);
    await cp(binary, join(directory, name));
    await cp(context.bridge, join(directory, bridgeName));
    await chmod(join(directory, bridgeName), 0o755);
    await chmod(join(directory, name), 0o755);
  };
  // AppImage: the executable and its data share usr/bin, where the application looks for them.
  const appDir = join(staging, `${productName}.AppDir`);
  const bin = join(appDir, "usr", "bin");
  await stageLinux(bin);
  await cp(join(packaging, "icons", "128x128.png"), join(appDir, `${name}.png`));
  await installTypes(appDir);
  await writeFile(join(appDir, `${name}.desktop`), desktop);
  await writeFile(
    join(appDir, "AppRun"),
    `#!/bin/sh
bin="$(dirname "$(readlink -f "$0")")/usr/bin"
if [ "$1" = "--mcp" ]; then
  shift
  exec "$bin/${bridgeName}" "$@"
fi
exec "$bin/${name}" "$@"
`,
    { mode: 0o755 },
  );
  const appimagetool = process.env.PRESENTER_ORBIT_APPIMAGETOOL ?? "appimagetool";
  const runtime = process.env.PRESENTER_ORBIT_APPIMAGE_RUNTIME;
  const appImage = join(outputRoot, `${productName}_${version}_${architecture}.AppImage`);
  await run(appimagetool, [...(runtime ? ["--runtime-file", runtime] : []), appDir, appImage], projectRoot, {
    ...process.env,
    ARCH: architecture === "arm64" ? "aarch64" : "x86_64",
  });
  await record(appImage);

  // .deb: the application in /usr/lib/presenter-orbit, started through a /usr/bin symlink.
  const root = join(staging, "deb");
  const library = join(root, "usr", "lib", name);
  await stageLinux(library);
  await mkdir(join(root, "usr", "bin"), { recursive: true });
  await symlink(`../lib/${name}/${name}`, join(root, "usr", "bin", name));
  await mkdir(join(root, "usr", "share", "applications"), { recursive: true });
  await installTypes(root);
  await writeFile(join(root, "usr", "share", "applications", `${name}.desktop`), desktop);
  await mkdir(join(root, "usr", "share", "icons", "hicolor", "128x128", "apps"), { recursive: true });
  await cp(
    join(packaging, "icons", "128x128.png"),
    join(root, "usr", "share", "icons", "hicolor", "128x128", "apps", `${name}.png`),
  );
  await mkdir(join(root, "usr", "share", "doc", name), { recursive: true });
  await cp(join(projectRoot, "LICENSE"), join(root, "usr", "share", "doc", name, "copyright"));
  await mkdir(join(root, "DEBIAN"), { recursive: true });
  const debArch = architecture === "arm64" ? "arm64" : "amd64";
  await writeFile(
    join(root, "DEBIAN", "control"),
    `Package: ${name}\nVersion: ${version.replace("-", "~")}\nSection: video\nPriority: optional\nArchitecture: ${debArch}\nMaintainer: Orvion Lab\nDepends: libwebkit2gtk-4.1-0, libgtk-3-0, libasound2, libstdc++6\nDescription: Presentation control and live output\n Presenter Orbit is a desktop presentation controller with cue editing, media playback, screen routing, and optional NDI output.\n`,
  );
  const deb = join(outputRoot, `${name}_${version}_${debArch}.deb`);
  await run("dpkg-deb", ["--build", "--root-owner-group", root, deb]);
  await record(deb);
  if (updater) await writeUpdateRelease(appImage, basename(appImage));
}
