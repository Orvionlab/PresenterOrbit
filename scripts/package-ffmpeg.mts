import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { cp, mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

type Platform = "windows" | "macos" | "linux";
type Architecture = "x64" | "arm64";
function videoLibraryName(platform: Platform) {
  return "orbit-video." + { windows: "dll", macos: "dylib", linux: "so" }[platform];
}
const ffmpegSources = {
  ffmpeg: {
    archive: "ffmpeg-8.1.1.tar.xz",
    version: "8.1.1",
    url: "https://ffmpeg.org/releases/ffmpeg-8.1.1.tar.xz",
    sha256: "b6863adde98898f42602017462871b5f6333e65aec803fdd7a6308639c52edf3",
  },
  x264: {
    archive: "x264.tar",
    commit: "b35605ace3ddf7c1a5d67a2eb553f034aef41d55",
    url: "https://github.com/mirror/x264.git",
    upstream: "https://code.videolan.org/videolan/x264.git",
    sha256: "e92edc35efe3f8c3effb0c04854de0f8428cc09a218b2062ec3fe44f8ad2aa4e",
  },
  dav1d: {
    archive: "dav1d-1.5.4.tar.xz",
    version: "1.5.4",
    url: "https://downloads.videolan.org/pub/videolan/dav1d/1.5.4/dav1d-1.5.4.tar.xz",
    sha256: "686616b7c69eb88d44459391ab25cac13b6647a3b288835c5784e71c1514a5c5",
  },
  aom: {
    archive: "libaom-3.13.1.tar.gz",
    version: "3.13.1",
    url: "https://storage.googleapis.com/aom-releases/libaom-3.13.1.tar.gz",
    sha256: "19e45a5a7192d690565229983dad900e76b513a02306c12053fb9a262cbeca7d",
  },
  nvCodecHeaders: {
    archive: "nv-codec-headers-13.0.19.0.tar.gz",
    version: "13.0.19.0",
    url: "https://codeload.github.com/FFmpeg/nv-codec-headers/tar.gz/refs/tags/n13.0.19.0",
    sha256: "86d15d1a7c0ac73a0eafdfc57bebfeba7da8264595bf531cf4d8db1c22940116",
  },
  zlib: {
    archive: "zlib-1.3.1.tar.gz",
    version: "1.3.1",
    url: "https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz",
    sha256: "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23",
  },
  x265: {
    archive: "x265_4.3.tar.gz",
    version: "4.3",
    url: "https://github.com/Multicorewareinc/x265/releases/download/4.3/x265_4.3.tar.gz",
    sha256: "83c53e4c8bbb8f1e33ed59e10a7d621d1d7801ca853910c3eb41f038b8ffb121",
  },
  snappy: {
    archive: "snappy-1.3.1.tar.gz",
    version: "1.3.1",
    url: "https://codeload.github.com/google/snappy/tar.gz/refs/tags/1.3.1",
    sha256: "893f708a0bf4b5529d555ffcee390e940e932fcf90261f682604475a76cd0247",
  },
} as const;

async function run(command: string, args: string[], cwd?: string) {
  return await new Promise<string>((accept, reject) => {
    const child = spawn(command, args, { cwd, shell: false, windowsHide: true, stdio: ["ignore", "pipe", "inherit"] });
    let output = "";
    child.stdout.on("data", (chunk) => {
      output += String(chunk);
    });
    child.once("error", reject);
    child.once("exit", (code) =>
      code === 0 ? accept(output) : reject(new Error(`${command} exited with ${code}.\n${output.slice(-16000)}`)),
    );
  });
}

async function downloadSource(name: string, url: string) {
  const maxAttempts = 3;
  for (let attempt = 1; ; attempt++) {
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(120_000) });
      if (response.ok) return Buffer.from(await response.arrayBuffer());
      await response.body?.cancel();
      if (response.status !== 408 && response.status !== 429 && response.status < 500) {
        throw new Error(`Source download failed for ${name}: HTTP ${response.status}.`);
      }
      throw new TypeError(`HTTP ${response.status}`);
    } catch (cause) {
      const retryable = cause instanceof TypeError || (cause instanceof Error && cause.name === "TimeoutError");
      if (!retryable) throw cause;
      if (attempt === maxAttempts) {
        throw new Error(`Source download failed for ${name} after ${maxAttempts} attempts.`, { cause });
      }
      console.warn(`Source download interrupted for ${name} (attempt ${attempt}/${maxAttempts}): ${cause.message}`);
      await delay(attempt * 1_000);
    }
  }
}

async function verifyFfmpegSource(sourceDirectory: string) {
  for (const { archive, sha256 } of Object.values(ffmpegSources)) {
    const actual = createHash("sha256")
      .update(await readFile(join(sourceDirectory, archive)))
      .digest("hex");
    if (actual !== sha256) throw new Error(`Bundled ${archive} source checksum does not match the pinned source.`);
  }
}

export function verifyBinaryArchitecture(binary: Buffer, platform: Platform, architecture: Architecture) {
  if (platform === "windows") {
    if (binary.toString("ascii", 0, 2) !== "MZ") throw new Error("FFmpeg must be a PE executable.");
    const header = binary.readUInt32LE(0x3c);
    if (
      binary.readUInt32LE(header) !== 0x4550 ||
      binary.readUInt16LE(header + 4) !== (architecture === "x64" ? 0x8664 : 0xaa64)
    )
      throw new Error("FFmpeg PE architecture does not match the package architecture.");
  } else if (platform === "linux") {
    if (
      binary.readUInt32BE(0) !== 0x7f454c46 ||
      binary[4] !== 2 ||
      binary[5] !== 1 ||
      binary.readUInt16LE(18) !== (architecture === "x64" ? 62 : 183)
    )
      throw new Error("FFmpeg ELF architecture does not match the package architecture.");
  } else if (
    binary.readUInt32LE(0) !== 0xfeedfacf ||
    binary.readUInt32LE(4) !== (architecture === "x64" ? 0x01000007 : 0x0100000c)
  ) {
    throw new Error("FFmpeg Mach-O architecture does not match the package architecture.");
  }
}

// Windows imports are read directly so verifying a package needs no compiler or SDK.
export function windowsImports(binary: Buffer) {
  const pe = binary.readUInt32LE(0x3c);
  const sections = binary.readUInt16LE(pe + 6);
  const optional = pe + 24;
  if (binary.readUInt16LE(optional) !== 0x20b) throw new Error("Expected a 64-bit FFmpeg PE executable.");
  const sectionOffset = optional + binary.readUInt16LE(pe + 20);
  const offset = (rva: number) => {
    for (let i = 0; i < sections; i++) {
      const row = sectionOffset + i * 40;
      const start = binary.readUInt32LE(row + 12);
      if (rva >= start && rva < start + Math.max(binary.readUInt32LE(row + 8), binary.readUInt32LE(row + 16)))
        return rva - start + binary.readUInt32LE(row + 20);
    }
    throw new Error("Invalid FFmpeg PE import address.");
  };
  const importRva = binary.readUInt32LE(optional + 112 + 8);
  if (!importRva) return [];
  const names: string[] = [];
  for (let row = offset(importRva); binary.readUInt32LE(row + 12); row += 20) {
    const name = offset(binary.readUInt32LE(row + 12));
    names.push(binary.toString("ascii", name, binary.indexOf(0, name)).toLowerCase());
  }
  return names;
}

async function verifyRecordingEncoders(executable: string, ffprobe: string) {
  const directory = await mkdtemp(join(tmpdir(), "orbit-ffmpeg-recording-"));
  try {
    for (const [file, args, expectedTag] of [
      [
        "hevc.mp4",
        ["-c:v", "libx265", "-pix_fmt", "yuv420p", "-tag:v", "hvc1", "-x265-params", "log-level=error:pools=none"],
        "hvc1",
      ],
      ["av1.mp4", ["-c:v", "libaom-av1", "-usage", "realtime", "-cpu-used", "8", "-pix_fmt", "yuv420p"], "av01"],
      ["hap.mov", ["-c:v", "hap", "-format", "hap"], "Hap1"],
      ["hap-alpha.mov", ["-c:v", "hap", "-format", "hap_alpha"], "Hap5"],
      ["hap-q.mov", ["-c:v", "hap", "-format", "hap_q"], "HapY"],
    ] as const) {
      const path = join(directory, file);
      await run(executable, [
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=s=64x36:r=30,format=bgra",
        "-frames:v",
        "2",
        ...args,
        path,
      ]);
      const tag = await run(ffprobe, [
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=codec_tag_string",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
        path,
      ]);
      if (tag.trim() !== expectedTag) throw new Error(`Bundled FFmpeg produced an unexpected codec for ${file}.`);
    }
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

export async function verifyBundledFfmpeg(
  executablePath: string,
  platform: Platform,
  architecture: Architecture,
  sourceDirectory: string,
  options: { execute?: boolean } = {},
) {
  await verifyFfmpegSource(sourceDirectory);
  const manifest = JSON.parse(await readFile(join(sourceDirectory, "manifest.json"), "utf8"));
  if (
    manifest.platform !== platform ||
    manifest.architecture !== architecture ||
    JSON.stringify(manifest.sources) !== JSON.stringify(ffmpegSources)
  )
    throw new Error("FFmpeg source manifest does not match the package and pinned source versions.");
  const recipe = await readFile(join(sourceDirectory, "build-package-ffmpeg.sh"));
  if (createHash("sha256").update(recipe).digest("hex") !== manifest.recipeSha256)
    throw new Error("FFmpeg build recipe checksum is invalid.");
  for (const license of [
    "FFmpeg-COPYING.GPLv2",
    "FFmpeg-COPYING.LGPLv2.1",
    "FFmpeg-LICENSE.md",
    "x264-COPYING",
    "dav1d-COPYING",
    "libaom-LICENSE",
    "libaom-PATENTS",
    "zlib-LICENSE",
    "x265-COPYING",
    "snappy-COPYING",
    "NOTICE.txt",
  ]) {
    if (!(await readFile(join(sourceDirectory, license), "utf8")).trim())
      throw new Error(`Missing FFmpeg license: ${license}.`);
  }
  const runtimeLicense = await readFile(join(sourceDirectory, "toolchain-licenses", "LLVM-RUNTIME-LICENSE.txt"));
  if (
    createHash("sha256").update(runtimeLicense).digest("hex") !==
    "1a8f1058753f1ba890de984e48f0242a3a5c29a6a8f2ed9fd813f36985387e8d"
  )
    throw new Error("The bundled LLVM runtime license does not match the upstream license.");
  if (platform === "windows" && (await readdir(join(sourceDirectory, "toolchain-licenses"))).length < 3)
    throw new Error("The bundled Windows compiler/runtime license notices are incomplete.");
  if (!(await readFile(join(sourceDirectory, "compiler-version.txt"), "utf8")).trim())
    throw new Error("The FFmpeg compiler version was not recorded.");
  if (
    createHash("sha256")
      .update(await readFile(join(sourceDirectory, "decoder.c")))
      .digest("hex") !== manifest.decoderSha256
  )
    throw new Error("Playback adapter source checksum is invalid.");
  const dependencies: Record<string, string[]> = {};
  for (const name of ["ffmpeg", "ffprobe", videoLibraryName(platform)]) {
    const playback = name === videoLibraryName(platform);
    const path = join(dirname(executablePath), playback ? name : `${name}${platform === "windows" ? ".exe" : ""}`);
    const binary = await readFile(path);
    verifyBinaryArchitecture(binary, platform, architecture);
    for (const option of [
      "--disable-autodetect",
      ...(playback
        ? [
            "--disable-gpl",
            "--disable-encoders",
            "orbit_video_decode_v1",
            "orbit_video_prepare_v1",
            "orbit_video_probe_v1",
          ]
        : ["--enable-gpl", "--enable-libx264", "--enable-libaom", "--enable-libx265"]),
      "--enable-libdav1d",
      "--enable-zlib",
      "--enable-libsnappy",
      "--enable-static",
      "--disable-shared",
      "--disable-nonfree",
      "--disable-version3",
    ])
      if (!binary.includes(Buffer.from(option))) throw new Error(`${name} is missing required build option ${option}.`);
    if (platform === "windows") {
      dependencies[name] = windowsImports(binary);
      const allowed =
        /^(?:advapi32|avicap32|avrt|bcrypt|crypt32|d3d11|d3d12|dbghelp|dxgi|dxva2|gdi32|kernel32|mfplat|mfuuid|msvcrt|ncrypt|ntdll|ole32|oleaut32|psapi|secur32|shell32|shlwapi|ucrtbase|user32|vfw32|winmm|ws2_32|wsock32)\.dll$/u;
      for (const dependency of dependencies[name]!)
        if (!allowed.test(dependency) && !/^api-ms-win-[a-z0-9-]+\.dll$/u.test(dependency))
          throw new Error(`FFmpeg has an unbundled/non-system DLL dependency: ${dependency}.`);
    } else if (platform === "macos") {
      dependencies[name] = (await run("otool", ["-L", path]))
        .split("\n")
        .slice(1)
        .map((line) => line.trim().split(" (")[0]!)
        .filter(Boolean);
      for (const dependency of dependencies[name]!)
        if (
          !(playback && dependency === "@rpath/" + name) &&
          !dependency.startsWith("/System/Library/") &&
          !dependency.startsWith("/usr/lib/")
        )
          throw new Error(`FFmpeg has an unbundled/non-system dylib dependency: ${dependency}.`);
    }
    if (!playback && options.execute !== false) {
      if (name === "ffmpeg" && !/^\s*V\S*\s+libdav1d\s/mu.test(await run(path, ["-hide_banner", "-decoders"])))
        throw new Error("Bundled FFmpeg is missing the AV1 software decoder.");
      if (name === "ffmpeg" && (platform === "linux" || (platform === "windows" && architecture === "x64"))) {
        const encoders = await run(path, ["-hide_banner", "-encoders"]);
        for (const encoder of ["h264_nvenc", "hevc_nvenc", "av1_nvenc"])
          if (!encoders.split(/\r?\n/u).some((line) => line.trim().split(/\s+/u)[1] === encoder))
            throw new Error(`Bundled FFmpeg is missing ${encoder}.`);
      }
      if (name === "ffmpeg" && platform !== "linux") {
        const backend = platform === "windows" ? "d3d11va" : "videotoolbox";
        const accelerators = await run(path, ["-hide_banner", "-hwaccels"]);
        if (!accelerators.split(/\r?\n/u).includes(backend))
          throw new Error("Bundled FFmpeg is missing its platform hardware decoder.");
      }
      const version = await run(path, ["-version"]);
      if (
        !version.startsWith(`${name} version ${ffmpegSources.ffmpeg.version}`) ||
        !version.includes("--enable-libx264") ||
        !version.includes("--enable-gpl") ||
        version.includes("--enable-nonfree") ||
        version.includes("--enable-version3")
      )
        throw new Error(`${name} version or license/build configuration does not match the bundled build contract.`);
    }
  }
  if (options.execute !== false)
    await verifyRecordingEncoders(
      executablePath,
      join(dirname(executablePath), platform === "windows" ? "ffprobe.exe" : "ffprobe"),
    );
  return {
    platform,
    architecture,
    version: ffmpegSources.ffmpeg.version,
    sources: ffmpegSources,
    dependencies,
    executed: options.execute !== false,
  };
}

export async function preparePackageFfmpeg(
  projectRoot: string,
  platform: Platform,
  architecture: Architecture,
  target: string,
) {
  if (process.env.PRESENTER_ORBIT_FFMPEG_PREPARED_ROOT && !isAbsolute(process.env.PRESENTER_ORBIT_FFMPEG_PREPARED_ROOT))
    throw new Error("PRESENTER_ORBIT_FFMPEG_PREPARED_ROOT must be an absolute path.");
  const output = process.env.PRESENTER_ORBIT_FFMPEG_PREPARED_ROOT
    ? resolve(process.env.PRESENTER_ORBIT_FFMPEG_PREPARED_ROOT)
    : join(projectRoot, "artifacts", "package-ffmpeg", `${platform}-${architecture}`);
  const source = join(output, "ffmpeg-source");
  const extension = platform === "windows" ? ".exe" : "";
  const executable = join(output, `ffmpeg${extension}`);
  const recipe = join(projectRoot, "scripts", "build-package-ffmpeg.sh");
  const recipeContents = (await readFile(recipe, "utf8")).replace(/\r\n/gu, "\n");
  const decoder = (await readFile(join(projectRoot, "crates", "orbit-host", "video", "decoder.c"), "utf8")).replace(
    /\r\n/gu,
    "\n",
  );
  const decoderSha256 = createHash("sha256").update(decoder).digest("hex");
  const recipeSha256 = createHash("sha256").update(recipeContents).digest("hex");
  const execute =
    process.platform === { windows: "win32", macos: "darwin", linux: "linux" }[platform] &&
    process.arch === architecture;
  const existing = await stat(join(source, "manifest.json")).catch(() => undefined);
  if (existing) {
    const manifest = JSON.parse(await readFile(join(source, "manifest.json"), "utf8"));
    if (manifest.recipeSha256 !== recipeSha256 || manifest.decoderSha256 !== decoderSha256)
      throw new Error(`FFmpeg build recipe changed; remove only the generated cache ${output} and rebuild.`);
    await verifyBundledFfmpeg(executable, platform, architecture, source, { execute });
  } else {
    await mkdir(source, { recursive: true });
    await mkdir(join(source, "toolchain-licenses"), { recursive: true });
    await writeFile(
      join(source, "toolchain-licenses", "LLVM-RUNTIME-LICENSE.txt"),
      (await readFile(join(projectRoot, "docs", "licenses", "LLVM-RUNTIME-LICENSE.txt"), "utf8")).replace(
        /\r\n/gu,
        "\n",
      ),
    );
    for (const entry of Object.values(ffmpegSources))
      if (!("commit" in entry))
        await writeFile(join(source, entry.archive), await downloadSource(entry.archive, entry.url));
    const checkout = await mkdtemp(join(tmpdir(), "orbit-x264-source-"));
    try {
      await run("git", ["init", "--quiet", checkout]);
      await run("git", [
        "-C",
        checkout,
        "fetch",
        "--quiet",
        "--depth",
        "1",
        ffmpegSources.x264.url,
        ffmpegSources.x264.commit,
      ]);
      await run("git", [
        "-C",
        checkout,
        "-c",
        "core.autocrlf=false",
        "archive",
        "--format=tar",
        `--output=${join(source, ffmpegSources.x264.archive)}`,
        ffmpegSources.x264.commit,
      ]);
    } finally {
      await rm(checkout, { recursive: true, force: true });
    }
    await verifyFfmpegSource(source);
    await writeFile(join(source, "decoder.c"), decoder);
    await writeFile(join(source, "build-package-ffmpeg.sh"), recipeContents);
    if (platform === "windows" && process.platform === "win32") {
      const distribution = process.env.PRESENTER_ORBIT_FFMPEG_WSL_DISTRIBUTION || "Ubuntu-24.04";
      const convert = async (path: string) =>
        (await run("wsl.exe", ["-d", distribution, "--exec", "wslpath", "-u", path])).trim();
      await run("wsl.exe", [
        "-d",
        distribution,
        "--exec",
        "bash",
        await convert(join(source, "build-package-ffmpeg.sh")),
        await convert(source),
        await convert(output),
        platform,
        architecture,
      ]);
    } else await run("bash", [join(source, "build-package-ffmpeg.sh"), source, output, platform, architecture]);
    await writeFile(
      join(source, "NOTICE.txt"),
      "Presenter Orbit loads orbit-video for playback with an LGPL-2.1-or-later FFmpeg build. It invokes FFmpeg and ffprobe as separate processes for other media tasks. These executables include x264, x265, Snappy, dav1d, libaom and zlib and are distributed under GPL-2.0-or-later. Builds with NVENC use nv-codec-headers, whose license notices are in the headers. Their complete corresponding source archives, license texts and build recipe are included in this directory. You may modify and redistribute these separate components under their licenses. See manifest.json for exact upstream revisions and source checksums.\n",
    );
    await writeFile(
      join(source, "manifest.json"),
      `${JSON.stringify({ platform, architecture, license: "GPL-2.0-or-later", sources: ffmpegSources, recipeSha256, decoderSha256, playbackLicense: "LGPL-2.1-or-later" }, null, 2)}\n`,
    );
    await verifyBundledFfmpeg(executable, platform, architecture, source, { execute });
  }
  for (const name of ["ffmpeg", "ffprobe"])
    await cp(join(output, `${name}${extension}`), join(output, `${name}-${target}${extension}`));
  return {
    output,
    source,
    executable,
    videoLibrary: videoLibraryName(platform),
    externalBin: [join(output, "ffmpeg"), join(output, "ffprobe")],
    resources: { [source]: "ffmpeg-source/" },
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const platformIndex = process.argv.indexOf("--platform");
  const platform =
    platformIndex >= 0
      ? (process.argv[platformIndex + 1] as Platform)
      : process.platform === "win32"
        ? "windows"
        : process.platform === "darwin"
          ? "macos"
          : process.platform === "linux"
            ? "linux"
            : undefined;
  if (platform !== "windows" && platform !== "macos" && platform !== "linux")
    throw new Error("Select --platform windows, --platform macos or --platform linux for the FFmpeg package build.");
  if (process.argv.includes("--arm64") && process.argv.includes("--x64"))
    throw new Error("Select one FFmpeg build architecture.");
  const architecture = process.argv.includes("--arm64")
    ? "arm64"
    : process.argv.includes("--x64")
      ? "x64"
      : process.arch === "arm64"
        ? "arm64"
        : "x64";
  const suffix = { windows: "pc-windows-msvc", macos: "apple-darwin", linux: "unknown-linux-gnu" }[platform];
  const target = `${architecture === "x64" ? "x86_64" : "aarch64"}-${suffix}`;
  console.log(
    await preparePackageFfmpeg(resolve(fileURLToPath(new URL("..", import.meta.url))), platform, architecture, target),
  );
}
