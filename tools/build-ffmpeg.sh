#!/usr/bin/env bash
# Compila um FFmpeg mínimo e estático: tools/build-ffmpeg.sh linux|windows|android|android-x86_64
# (android-x86_64 serve só para o emulador)
# Resultado em third_party/ffmpeg/<alvo>. Rode em Linux (o alvo Windows é cruzado com mingw-w64).
set -euo pipefail
T=${1:?alvo: linux, windows ou android}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
W=${NEXUS_BUILD_DIR:-$ROOT/target/native}; OUT=$ROOT/third_party/ffmpeg/$T
FFVER=9.1
mkdir -p "$W" "$OUT"; cd "$W"
[ -d ffmpeg-$FFVER ] || curl -fsSL https://ffmpeg.org/releases/ffmpeg-$FFVER.tar.xz | tar xJ
COMMON=(--prefix="$OUT" --enable-static --disable-shared --disable-programs --disable-doc --disable-debug
  --disable-everything --disable-autodetect --disable-network --disable-avformat --disable-avdevice
  --disable-swresample --enable-gpl --enable-version3 --enable-pic
  --enable-avcodec --enable-avfilter --enable-swscale
  --enable-decoder=h264,hevc --enable-parser=h264,hevc
  --enable-filter=scale,format,fps,hwdownload,hwupload,null,buffer,buffersink,testsrc2,crop)

x264() { # $1 = argumentos extras do configure
  [ -d x264 ] || git clone -q --depth 1 -b stable https://code.videolan.org/videolan/x264.git
  rm -rf "x264-$T"; mkdir "x264-$T"; (cd "x264-$T" && ../x264/configure --prefix="$OUT" --enable-static --enable-pic \
    --disable-cli --disable-opencl --bit-depth=8 "$@" >/dev/null && make -j"$(nproc)" >/dev/null && make install >/dev/null)
}
ff() {
  rm -rf "ff-$T"; mkdir "ff-$T"; cd "ff-$T"
  PKG_CONFIG_LIBDIR="$OUT/lib/pkgconfig" ../ffmpeg-$FFVER/configure "${COMMON[@]}" "$@" > configure.log 2>&1 || { tail -30 configure.log; exit 1; }
  make -j"$(nproc)" > make.log 2>&1 || { grep -iE 'error|undefined' make.log | head -30; exit 1; }
  make install >/dev/null
}

case $T in
linux)
  x264
  ff --pkg-config-flags=--static --enable-libx264 --enable-encoder=libx264;;
windows)
  P=x86_64-w64-mingw32
  # Cabeçalhos novos do mingw-w64: a captura Windows.Graphics.Capture precisa deles.
  if [ ! -d mingw-inc ]; then
    [ -d mingw-w64 ] || git clone -q --depth 1 -b v14.x https://github.com/mingw-w64/mingw-w64
    mkdir -p mh && (cd mh && ../mingw-w64/mingw-w64-headers/configure --host=$P --prefix="$W/mingw-inc" --with-default-msvcrt=msvcrt >/dev/null && make install >/dev/null)
  fi
  [ -d nv-codec-headers ] || git clone -q --depth 1 https://github.com/FFmpeg/nv-codec-headers
  make -s -C nv-codec-headers install PREFIX="$OUT" >/dev/null
  if [ ! -d AMF ]; then git clone -q --depth 1 --filter=blob:none --sparse https://github.com/GPUOpen-LibrariesAndSDKs/AMF; (cd AMF && git sparse-checkout set amf/public/include); fi
  mkdir -p "$OUT/include"; rm -rf "$OUT/include/AMF"; cp -r AMF/amf/public/include "$OUT/include/AMF"
  x264 --host=$P --cross-prefix=$P-
  ff --arch=x86_64 --target-os=mingw32 --cross-prefix=$P- --pkg-config=pkg-config --pkg-config-flags=--static \
     --extra-cflags="-isystem $W/mingw-inc/include -I$OUT/include -D_WIN32_WINNT=0x0A00 -DNTDDI_VERSION=0x0A00000C" \
     --extra-cxxflags="-isystem $W/mingw-inc/include -I$OUT/include -D_WIN32_WINNT=0x0A00 -DNTDDI_VERSION=0x0A00000C" \
     --enable-w32threads --enable-d3d11va --enable-dxva2 --enable-ffnvcodec --enable-nvenc --enable-amf --enable-mediafoundation \
     --enable-libx264 --enable-encoder=libx264,h264_nvenc,hevc_nvenc,h264_amf,hevc_amf,h264_mf,hevc_mf \
     --enable-hwaccel=h264_d3d11va,h264_d3d11va2,hevc_d3d11va,hevc_d3d11va2 --enable-filter=gfxcapture,ddagrab,scale_d3d11
  grep -E 'CONFIG_(GFXCAPTURE|DDAGRAB|SCALE_D3D11)_FILTER' config_components.h ;;
android|android-x86_64)
  if [ "$T" = android ]; then A=aarch64; X=(); else A=x86_64; X=(--disable-x86asm); fi
  NDK=${ANDROID_NDK_HOME:?defina ANDROID_NDK_HOME}; B=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin
  ff --arch=$A "${X[@]}" --target-os=android --enable-cross-compile --cc="$B/$A-linux-android26-clang" \
     --cxx="$B/$A-linux-android26-clang++" --ar="$B/llvm-ar" --nm="$B/llvm-nm" --ranlib="$B/llvm-ranlib" --strip="$B/llvm-strip" \
     --enable-jni --enable-mediacodec --enable-decoder=h264_mediacodec,hevc_mediacodec ;;
*) echo "alvo desconhecido: $T"; exit 1 ;;
esac
ls -la "$OUT/lib"/*.a
