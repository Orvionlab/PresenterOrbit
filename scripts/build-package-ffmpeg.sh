#!/usr/bin/env bash
set -euo pipefail

# Inputs are verified by package-ffmpeg.mts before this build starts.
source_dir=$1
output_dir=$2
platform=$3
architecture=$4
for tool in pkg-config meson ninja cmake; do command -v "$tool" >/dev/null; done
mkdir -p "$source_dir/toolchain-licenses"
build_dir=$(mktemp -d "${TMPDIR:-/tmp}/orbit-ffmpeg.XXXXXXXX")
cleanup() {
  status=$?
  if [[ $status != 0 ]]; then
    [[ ! -f "$build_dir/ffmpeg/ffbuild/config.log" ]] || cp "$build_dir/ffmpeg/ffbuild/config.log" "$source_dir/build-failure.log"
  fi
  rm -rf -- "$build_dir"
  exit "$status"
}
trap cleanup EXIT
mkdir "$build_dir/ffmpeg" "$build_dir/x264" "$build_dir/zlib" "$build_dir/dav1d" "$build_dir/aom" "$build_dir/nv-codec-headers" "$build_dir/install"
tar -xf "$source_dir/ffmpeg-8.1.1.tar.xz" -C "$build_dir/ffmpeg" --strip-components=1
tar -xf "$source_dir/x264.tar" -C "$build_dir/x264"
tar -xf "$source_dir/zlib-1.3.1.tar.gz" -C "$build_dir/zlib" --strip-components=1
tar -xf "$source_dir/dav1d-1.5.4.tar.xz" -C "$build_dir/dav1d" --strip-components=1
prefix="$build_dir/install"
jobs=${PRESENTER_ORBIT_FFMPEG_JOBS:-4}
ffmpeg_flags=(--disable-autodetect --enable-libsnappy --enable-libdav1d --enable-zlib --enable-static --disable-shared --disable-debug --disable-doc --disable-ffplay --disable-nonfree --disable-version3)
encoder_flags=(--enable-gpl --enable-libx264 --enable-libx265 --enable-libaom --disable-decoder=libaom_av1)
x264_flags=(--enable-static --disable-cli --disable-opencl)
x265_flags=(-DENABLE_SHARED=OFF -DENABLE_CLI=OFF)
cmake_target=()
aom_flags=(-DENABLE_TESTS=OFF -DENABLE_EXAMPLES=OFF -DENABLE_TOOLS=OFF -DENABLE_DOCS=OFF -DCONFIG_AV1_DECODER=0)
cflags=("-I$prefix/include")
ldflags=("-L$prefix/lib")
dav1d_flags=(--buildtype=release --default-library=static --prefix="$prefix" --libdir=lib -Denable_tools=false -Denable_tests=false)
if [[ "$platform" == windows ]]; then
  if [[ "$architecture" == x64 ]]; then
    cross_prefix=${PRESENTER_ORBIT_FFMPEG_MINGW_PREFIX:-x86_64-w64-mingw32-}
    export CC="${cross_prefix}gcc" CXX="${cross_prefix}g++"
    cpu=x86_64
  else
    cross_prefix=${PRESENTER_ORBIT_FFMPEG_MINGW_PREFIX:-aarch64-w64-mingw32-}
    export CC="${cross_prefix}clang" CXX="${cross_prefix}clang++"
    cpu=aarch64
    x265_flags+=(-DENABLE_ASSEMBLY=OFF -DENABLE_NEON=OFF)
    dav1d_flags+=(-Denable_asm=false)
    x264_flags+=(--disable-asm)
    aom_flags+=(-DAOM_TARGET_CPU=generic)
  fi
  export AR="${cross_prefix}ar" RANLIB="${cross_prefix}ranlib"
  cat > "$build_dir/dav1d-cross.ini" <<EOF
[binaries]
c = '$CC'
ar = '$AR'
strip = '${cross_prefix}strip'

[host_machine]
system = 'windows'
cpu_family = '$cpu'
cpu = '$cpu'
endian = 'little'
EOF
  dav1d_flags+=(--cross-file "$build_dir/dav1d-cross.ini")
  if [[ -n ${PRESENTER_ORBIT_FFMPEG_TOOLCHAIN_LICENSES:-} ]]; then
    cp -R "$PRESENTER_ORBIT_FFMPEG_TOOLCHAIN_LICENSES/." "$source_dir/toolchain-licenses/"
  elif [[ "$architecture" == x64 && -f /usr/share/doc/gcc-mingw-w64-x86-64-posix/copyright ]]; then
    cp /usr/share/doc/gcc-mingw-w64-x86-64-posix/copyright "$source_dir/toolchain-licenses/GCC-copyright.txt"
    cp /usr/share/doc/mingw-w64-common/copyright "$source_dir/toolchain-licenses/MinGW-w64-copyright.txt"
    for license in GPL-2 GPL-3 LGPL-2 LGPL-2.1 LGPL-3 GFDL-1.2 Artistic; do
      cp "/usr/share/common-licenses/$license" "$source_dir/toolchain-licenses/$license.txt"
    done
  else
    echo 'Set PRESENTER_ORBIT_FFMPEG_TOOLCHAIN_LICENSES to the complete runtime license directory for the installed MinGW toolchain.' >&2
    exit 1
  fi
  x264_flags+=(--host="${cross_prefix%-}" --cross-prefix="$cross_prefix" --extra-ldflags=-static)
  ffmpeg_flags+=(--target-os=mingw32 --enable-d3d11va --arch="$cpu"
    --enable-cross-compile --cross-prefix="$cross_prefix" --disable-pthreads --enable-w32threads)
  cmake_target=(-DCMAKE_SYSTEM_NAME=Windows "-DCMAKE_SYSTEM_PROCESSOR=$cpu"
    "-DCMAKE_AR=$(command -v "$AR")" "-DCMAKE_RANLIB=$(command -v "$RANLIB")")
  ldflags+=(-static)
  # The WinRT filter uses std::system_error, which libc++ does not include here transitively.
  sed -i '/^#include <string>$/a #include <system_error>' "$build_dir/ffmpeg/libavfilter/vsrc_gfxcapture_winrt.cpp"
elif [[ "$platform" == macos ]]; then
  [[ $(uname -s) == Darwin ]] || { echo 'macOS FFmpeg must be built on macOS.' >&2; exit 1; }
  export CC=clang CXX=clang++
  if [[ "$architecture" == arm64 ]]; then
    export MACOSX_DEPLOYMENT_TARGET=11.0
    mac_arch=arm64
    ffmpeg_cpu=aarch64
  else
    export MACOSX_DEPLOYMENT_TARGET=10.15
    mac_arch=x86_64
    ffmpeg_cpu=x86_64
  fi
  ffmpeg_flags+=(--enable-videotoolbox "--arch=$ffmpeg_cpu")
  cmake_target=("-DCMAKE_OSX_ARCHITECTURES=$mac_arch")
  cflags+=(-arch "$mac_arch")
  ldflags+=(-arch "$mac_arch")
  x264_flags+=("--host=$ffmpeg_cpu-apple-darwin" "--extra-cflags=-arch $mac_arch" "--extra-ldflags=-arch $mac_arch")
elif [[ "$platform" == linux ]]; then
  case "$architecture:$(uname -m)" in
    x64:x86_64|arm64:aarch64) ;;
    *) echo 'Linux FFmpeg must be built on the target architecture.' >&2; exit 1 ;;
  esac
  export CC=${CC:-cc} CXX=${CXX:-c++}
  x265_flags+=(-DENABLE_LIBNUMA=OFF)
else
  echo "Unsupported FFmpeg platform: $platform" >&2; exit 1
fi
if [[ "$platform" != windows ]]; then
  cflags+=(-fPIC)
  ffmpeg_flags+=(--enable-pic)
fi
{ "$CC" --version; "$CXX" --version; } > "$source_dir/compiler-version.txt"
ffmpeg_flags+=("--cc=$CC" "--cxx=$CXX" "--ld=$CXX" "--extra-cflags=${cflags[*]}" "--extra-ldflags=${ldflags[*]}")
# Link C++ dependencies with the target compiler's runtime (libstdc++ or libc++).
sed -e '/^enabled libsnappy /s/ -lstdc++$//' -e '/^gfxcapture_filter_extralibs="-lstdc++"$/d' \
  "$build_dir/ffmpeg/configure" > "$build_dir/configure"
cat "$build_dir/configure" > "$build_dir/ffmpeg/configure"

mkdir "$build_dir/x265" "$build_dir/snappy"
tar -xf "$source_dir/x265_4.3.tar.gz" -C "$build_dir/x265" --strip-components=1
tar -xf "$source_dir/snappy-1.3.1.tar.gz" -C "$build_dir/snappy" --strip-components=1
cmake_flags=(-G Ninja "-DCMAKE_C_COMPILER=$CC" "-DCMAKE_CXX_COMPILER=$CXX"
  -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_BUILD_TYPE=Release "-DCMAKE_INSTALL_PREFIX=$prefix" -DBUILD_SHARED_LIBS=OFF "${cmake_target[@]}")
cmake -S "$build_dir/x265/source" -B "$build_dir/x265-build" "${cmake_flags[@]}" "${x265_flags[@]}"
cmake --build "$build_dir/x265-build" --parallel "$jobs"
cmake --install "$build_dir/x265-build"
cmake -S "$build_dir/snappy" -B "$build_dir/snappy-build" "${cmake_flags[@]}" \
  -DCMAKE_INSTALL_LIBDIR=lib -DSNAPPY_BUILD_TESTS=OFF -DSNAPPY_BUILD_BENCHMARKS=OFF
cmake --build "$build_dir/snappy-build" --parallel "$jobs"
cmake --install "$build_dir/snappy-build"
tar -xf "$source_dir/libaom-3.13.1.tar.gz" -C "$build_dir/aom" --strip-components=1
cmake -S "$build_dir/aom" -B "$build_dir/aom-build" "${cmake_flags[@]}" "${aom_flags[@]}" -DCMAKE_INSTALL_LIBDIR=lib
cmake --build "$build_dir/aom-build" --parallel "$jobs"
cmake --install "$build_dir/aom-build"
tar -xf "$source_dir/nv-codec-headers-13.0.19.0.tar.gz" -C "$build_dir/nv-codec-headers" --strip-components=1
if [[ "$platform-$architecture" == windows-x64 || "$platform" == linux ]]; then
  make -C "$build_dir/nv-codec-headers" install PREFIX="$prefix"
  encoder_flags+=(--enable-ffnvcodec --enable-nvenc)
fi
cd "$build_dir/zlib"
CFLAGS="-O3 ${cflags[*]}" ./configure --static --prefix="$prefix"
make -j "$jobs"
make install
cd "$build_dir/x264"
./configure --prefix="$prefix" "${x264_flags[@]}"
make -j "$jobs"
make install-lib-static install-lib-dev
meson setup "$build_dir/dav1d-build" "$build_dir/dav1d" "${dav1d_flags[@]}"
meson compile -C "$build_dir/dav1d-build" -j "$jobs"
meson install -C "$build_dir/dav1d-build" --no-rebuild
cd "$build_dir/ffmpeg"
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig"
./configure --prefix="$prefix" --pkg-config=pkg-config --pkg-config-flags=--static "${ffmpeg_flags[@]}" "${encoder_flags[@]}"
extension=''
[[ "$platform" != windows ]] || extension=.exe
make -j "$jobs" "ffmpeg$extension" "ffprobe$extension"
mkdir -p "$output_dir"
cp "ffmpeg$extension" "ffprobe$extension" "$output_dir/"
# Build playback without the GPL recording encoders, from a clean source tree.
mkdir "$build_dir/playback"
cd "$build_dir/playback"
tar -xf "$source_dir/ffmpeg-8.1.1.tar.xz" --strip-components=1
cat "$build_dir/configure" > configure
./configure --prefix="$prefix" --pkg-config=pkg-config --pkg-config-flags=--static "${ffmpeg_flags[@]}" \
  --disable-gpl --disable-programs --disable-encoders --disable-muxers --disable-avfilter \
  --disable-avdevice --disable-network --disable-protocols --enable-protocol=file
make -j "$jobs" install-libs install-headers
case "$platform" in
  windows) suffix=dll; link=(-shared) ;;
  linux) suffix=so; link=(-shared -Wl,-z,defs -Wl,--exclude-libs,ALL) ;;
  macos) suffix=dylib; link=(-dynamiclib -Wl,-install_name,@rpath/orbit-video.dylib -Wl,-exported_symbol,_orbit_video_decode_v2 -Wl,-exported_symbol,_orbit_video_prepare_v1 -Wl,-exported_symbol,_orbit_video_probe_v1 -Wl,-exported_symbol,_orbit_video_configuration_v1) ;;
esac
"$CC" "${cflags[@]}" -std=c11 -O3 -c "$source_dir/decoder.c" -o decoder.o
libs=$(pkg-config --static --libs libavformat libavcodec libswscale libavutil)
"$CXX" "${ldflags[@]}" "${link[@]}" -o "$output_dir/orbit-video.$suffix" decoder.o $libs
cp COPYING.LGPLv2.1 "$source_dir/FFmpeg-COPYING.LGPLv2.1"
cp ffbuild/config.log "$source_dir/playback-config.log"
cp "$build_dir/ffmpeg/COPYING.GPLv2" "$source_dir/FFmpeg-COPYING.GPLv2"
cp "$build_dir/ffmpeg/LICENSE.md" "$source_dir/FFmpeg-LICENSE.md"
cp "$build_dir/x264/COPYING" "$source_dir/x264-COPYING"
cp "$build_dir/dav1d/COPYING" "$source_dir/dav1d-COPYING"
cp "$build_dir/aom/LICENSE" "$source_dir/libaom-LICENSE"
cp "$build_dir/aom/PATENTS" "$source_dir/libaom-PATENTS"
cp "$build_dir/x265/COPYING" "$source_dir/x265-COPYING"
cp "$build_dir/snappy/COPYING" "$source_dir/snappy-COPYING"
cp "$build_dir/zlib/LICENSE" "$source_dir/zlib-LICENSE"
cp "$build_dir/ffmpeg/ffbuild/config.log" "$source_dir/ffmpeg-config.log"
cp "$build_dir/x264/config.log" "$source_dir/x264-config.log"
