# Bundled media tools and playback library

Preview and program output each load the sibling orbit-video library once. The library uses libavformat, libavcodec and libswscale for playback, video thumbnails and media metadata. Packaging builds it from a separate FFmpeg source tree with GPL features, encoders, networking and non-file protocols disabled. The adapter source and build recipe ship in ffmpeg-source. Recording and other command-line media tasks keep their separate FFmpeg executable. The package build also makes ffprobe, only to check the recording encoders; it is not bundled.

For development, npm start and the E2E runner prepare the library under target/ffmpeg-dev/bin. Run `node scripts/prepare-video.mts` before using Cargo directly in debug mode. This requires CMake and a C compiler. Windows x64 downloads a checksum-pinned FFmpeg 8.1.1 shared SDK on first use. Other Windows architectures need a matching SDK under target/ffmpeg-dev. On Unix, install pkg-config and development packages for libavformat, libavcodec, libavutil and libswscale. Release builds look beside the application executable. No decoder is downloaded by the application.

`scripts/package-ffmpeg.mts` pins FFmpeg 8.1.1, x264 commit `b35605ace3ddf7c1a5d67a2eb553f034aef41d55`, dav1d 1.5.4, and zlib 1.3.1. The build also pins [x265 4.3](https://github.com/Multicorewareinc/x265/releases/tag/4.3) and [Snappy 1.3.1](https://github.com/google/snappy/releases/tag/1.3.1). The packager checks SHA-256 for each bundled source archive. Git archive is explicitly configured without line-ending conversion so the source hash is identical on Windows and Unix.

The build retains FFmpeg's built-in codecs, demuxers, filters and protocols. It links x264 for H.264 recording, x265 for H.265, Snappy for the Hap variants, libaom for AV1 recording, dav1d for AV1 decoding, and zlib for PNG/deflate support. Windows x64 and Linux builds use the pinned NVIDIA Video Codec headers for H.264, H.265 and AV1 NVENC recording. NVENC uses the locally installed NVIDIA driver. macOS exposes available H.264 and H.265 VideoToolbox encoders. The recipe uses the target C++ driver to select the runtime and adds the WinRT filter's missing C++ header on Windows. External-library autodetection, nonfree options and GPLv3-only options are disabled. These separate FFmpeg executables are distributed under GPL-2.0-or-later. See the bundled license texts and [FFmpeg's licensing information](https://ffmpeg.org/legal.html).

Every NSIS installation and Windows ZIP contains `orbit-video.dll`, `ffmpeg.exe` and `ffmpeg-source/`. A macOS application contains the executable and `orbit-video.dylib` in `Contents/MacOS/` and corresponding sources in `Contents/Resources/ffmpeg-source/`. The source directory contains the complete source archives, license texts, build recipe, configure logs and a version/architecture/source-checksum manifest. Recipients can rebuild and redistribute these separate components under their licenses. Retain this directory when redistributing the executable. A bare Windows application EXE also needs these sibling files; use the ZIP or installer for distribution.

The source materials also retain compiler/runtime license notices and the actual compiler version. GNU MinGW builds include the installed MinGW copyright notices, GCC Runtime Library Exception and referenced license texts. LLVM-MinGW builds require the toolchain's LLVM license and its architecture-specific MinGW runtime notices. The repository retains the official [LLVM compiler-rt license](https://github.com/llvm/llvm-project/blob/llvmorg-20.1.8/compiler-rt/LICENSE.TXT), including LLVM exceptions and legacy notices, for macOS compiler helpers as well.

The packager checks executable architecture and imports. Windows tools may import only explicitly recognized Windows system DLLs. macOS tools may import only `/System/Library` frameworks and `/usr/lib` libraries. Native build hosts also run both tools and verify the pinned version, GPL build configuration and AV1 software decoder. Native verification encodes and probes AV1, H.265, Hap, Hap Alpha and Hap Q samples, and checks the NVENC encoder listing on the platforms that bundle it. Cross builds perform static verification and require later native runtime acceptance.

## Build prerequisites

On macOS, install Xcode command-line tools, CMake, make, nasm, pkg-config, Meson and Ninja. Build on the matching architecture with `npm run package:gpui:macos -- --x64` or `--arm64`. The packager places both tools in `Contents/MacOS` and seals them as part of the selected ad-hoc or optional Developer ID signing route.

On Windows, the local build route uses WSL distro `Ubuntu-24.04`, with `make`, `pkg-config`, `g++-mingw-w64-x86-64-posix`, `cmake`, `nasm`, `meson` and `ninja-build`. `PRESENTER_ORBIT_FFMPEG_WSL_DISTRIBUTION` selects another explicitly provisioned distro. The source is compiled in an owned temporary Linux directory. Completed tools and source materials are written to the ignored `artifacts/package-ffmpeg/windows-x64/` directory.

Linux build workers can prepare Windows binaries directly:

```sh
node scripts/package-ffmpeg.mts --platform windows --x64
node scripts/package-ffmpeg.mts --platform windows --arm64
```

Windows ARM64 requires an LLVM-MinGW toolchain exposing `aarch64-w64-mingw32-clang`, `clang++`, `ar` and `ranlib` on PATH. The optional `PRESENTER_ORBIT_FFMPEG_MINGW_PREFIX` names an explicitly installed cross-toolchain prefix. A matching prepared directory can be transferred to a Windows build worker and selected using absolute `PRESENTER_ORBIT_FFMPEG_PREPARED_ROOT`. Packaging verifies the source, recipe and architecture before using it.

The generated manifest allows an unchanged prepared build to be reused. A changed build recipe requires deliberately removing that generated architecture directory and rebuilding. Hash/configuration failures stop packaging instead of downloading a substitute. Successful preparation alone does not establish installed application startup, recording or persistence: those are verified by the separate package acceptance tests.

The Linux AppImage embeds `orbit-video.so`, FFmpeg and their corresponding sources in `usr/bin/`. The Debian package embeds the same files in `/usr/lib/presenter-orbit/` and depends on the system C++ runtime. Build both on a Linux host of the target architecture with C and C++ compilers, CMake, Make, pkg-config, NASM, Meson and Ninja.
