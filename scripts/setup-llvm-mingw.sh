#!/usr/bin/env bash
set -euo pipefail

toolchain_root=$(mktemp -d "$RUNNER_TEMP/orbit-llvm-mingw.XXXXXXXX")
archive="$toolchain_root/llvm-mingw.tar.xz"
curl --fail --show-error --location --output "$archive" https://github.com/mstorsjo/llvm-mingw/releases/download/20261006/llvm-mingw-20261006-ucrt-ubuntu-22.04-x86_64.tar.xz
printf '%s  %s\n' '5f9c6ed95b2d4bdb2869a488c5fd5857fbdabcf288a0aa3eb1da43f6a08d8ab4' "$archive" | sha256sum --check -
tar -xf "$archive" -C "$toolchain_root"
sdk="$toolchain_root/llvm-mingw-20261006-ucrt-ubuntu-22.04-x86_64"
echo "$sdk/bin" >> "$GITHUB_PATH"
mkdir "$toolchain_root/licenses"
cp "$sdk/LICENSE.TXT" "$toolchain_root/licenses/LLVM-LICENSE.TXT"
cp -R "$sdk/x86_64-w64-mingw32/share/mingw32" "$toolchain_root/licenses/mingw-x64"
cp -R "$sdk/aarch64-w64-mingw32/share/mingw32" "$toolchain_root/licenses/mingw-arm64"
echo "PRESENTER_ORBIT_FFMPEG_TOOLCHAIN_LICENSES=$toolchain_root/licenses" >> "$GITHUB_ENV"
