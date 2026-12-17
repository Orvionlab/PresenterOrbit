import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const source = join(root, "crates", "orbit-host", "video");
const sdk = join(root, "target", "ffmpeg-dev");
const build = join(sdk, "build");
const windows = process.platform === "win32";
const extension = windows ? "dll" : process.platform === "darwin" ? "dylib" : "so";
const library = join(sdk, "bin", "orbit-video." + extension);

function run(command: string, args: string[]) {
  const result = spawnSync(command, args, { stdio: "inherit", windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(command + " failed while preparing video playback.");
}

if (windows && !existsSync(join(sdk, "include", "libavcodec", "avcodec.h"))) {
  if (process.arch !== "x64") throw new Error("Install a matching shared FFmpeg SDK in " + sdk);
  mkdirSync(sdk, { recursive: true });
  const archive = join(sdk, "sdk.zip");
  run("curl.exe", [
    "-fL",
    "--retry",
    "3",
    "-o",
    archive,
    "https://github.com/GyanD/codexffmpeg/releases/download/8.1.1/ffmpeg-8.1.1-full_build-shared.zip",
  ]);
  if (
    createHash("sha256").update(readFileSync(archive)).digest("hex") !==
    "4296b396bdfd5fbc3dfc75ab4c8703354a56963232d65c4182993543df2d2f45"
  )
    throw new Error("FFmpeg SDK checksum mismatch.");
  run("tar.exe", ["-xf", archive, "-C", sdk, "--strip-components=1"]);
}

if (
  !existsSync(library) ||
  ["decoder.c", "CMakeLists.txt"].some((file) => statSync(join(source, file)).mtimeMs > statSync(library).mtimeMs)
) {
  run("cmake", ["-S", source, "-B", build, ...(windows ? ["-DSDK=" + sdk] : ["-DCMAKE_BUILD_TYPE=Release"])]);
  run("cmake", ["--build", build, "--config", "Release"]);
  run("cmake", ["--install", build, "--config", "Release", "--prefix", sdk]);
}
