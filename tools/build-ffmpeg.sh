#!/usr/bin/env bash
# Compila um FFmpeg mínimo e estático: tools/build-ffmpeg.sh linux|windows|android|android-x86_64
# (android-x86_64 serve só para o emulador)
# Resultado em third_party/ffmpeg/<alvo>. Rode em Linux (o alvo Windows é cruzado com mingw-w64).
set -euo pipefail
T=${1:?alvo: linux, windows ou android}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
W=${NEXUS_BUILD_DIR:-$ROOT/target/native}; OUT=$ROOT/third_party/ffmpeg/$T
FFVER=9.1
# Tudo que entra no executável tem versão fixa: o que foi conferido é o que é compilado.
FFSHA=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
X264=b35605ace3ddf7c1a5d67a2eb553f034aef41d55
MINGW=8acff4e19351ada59baa61f4bbc2bc4f19377410 # v14.x
NVENC=f2053071ea93137255b6dcf42e9b4c9e0965a44e
AMF=57ee0cfb0e1a08d9041f77435653794c1b012be0
mkdir -p "$W" "$OUT"; cd "$W"
# O cache do CI pode devolver estas pastas pela metade: só vale o arquivo conferido, aberto de novo.
ffsum() { echo "$FFSHA  ff.tar.xz" | sha256sum -c --quiet; }
ffsum 2>/dev/null || { curl -fsSL -o ff.tar.xz https://ffmpeg.org/releases/ffmpeg-$FFVER.tar.xz; ffsum; }
rm -rf ffmpeg-$FFVER; tar xJf ff.tar.xz
at() { # pasta, endereço, commit, [parte do repositório]
  [ -d "$1/.git" ] && [ "$(git -C "$1" rev-parse HEAD 2>/dev/null)" = "$3" ] && git -C "$1" reset -q --hard && return
  rm -rf "$1"; git init -q "$1"
  if [ -n "${4:-}" ]; then git -C "$1" sparse-checkout set "$4"; fi
  git -C "$1" fetch -q --depth 1 --filter=blob:none "$2" "$3"
  git -C "$1" remote add origin "$2"; git -C "$1" config remote.origin.promisor true
  git -C "$1" -c advice.detachedHead=false checkout -q FETCH_HEAD
}
COMMON=(--prefix="$OUT" --enable-static --disable-shared --disable-programs --disable-doc --disable-debug
  --disable-everything --disable-autodetect --disable-network --disable-avformat --disable-avdevice
  --disable-swresample --enable-gpl --enable-version3 --enable-pic
  --enable-avcodec --enable-avfilter --enable-swscale
  --enable-decoder=h264,hevc --enable-parser=h264,hevc
  --enable-filter=scale,format,fps,hwdownload,hwupload,null,buffer,buffersink,testsrc2,crop)

x264() { # $1 = argumentos extras do configure
  at x264 https://code.videolan.org/videolan/x264.git $X264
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
  # A captura Windows.Graphics.Capture precisa de cabeçalhos que o mingw-w64 do sistema não tem. Só os dela vêm
  # da versão nova: os da biblioteca C precisam ser da mesma versão que a biblioteca. Já misturamos os dois, e o
  # swprintf recebia o tamanho no lugar do texto: toda transmissão derrubava o app (0.1.0 e 0.2.0).
  at mingw-w64 https://github.com/mingw-w64/mingw-w64 $MINGW
  rm -rf mh mingw-inc; mkdir mh; (cd mh && ../mingw-w64/mingw-w64-headers/configure --host=$P --prefix="$W/mingw-inc" --with-default-msvcrt=msvcrt >/dev/null && make install >/dev/null)
  rm -rf winrt-inc; mkdir winrt-inc; cp mingw-inc/include/windows.*.h mingw-inc/include/dispatcherqueue.h winrt-inc/
  at nv-codec-headers https://github.com/FFmpeg/nv-codec-headers $NVENC
  make -s -C nv-codec-headers install PREFIX="$OUT" >/dev/null
  at AMF https://github.com/GPUOpen-LibrariesAndSDKs/AMF $AMF amf/public/include
  mkdir -p "$OUT/include"; rm -rf "$OUT/include/AMF"; cp -r AMF/amf/public/include "$OUT/include/AMF"
  x264 --host=$P --cross-prefix=$P-
  ff --arch=x86_64 --target-os=mingw32 --cross-prefix=$P- --pkg-config=pkg-config --pkg-config-flags=--static \
     --extra-cflags="-isystem $W/winrt-inc -I$OUT/include -D_WIN32_WINNT=0x0A00 -DNTDDI_VERSION=0x0A00000C" \
     --extra-cxxflags="-isystem $W/winrt-inc -I$OUT/include -D_WIN32_WINNT=0x0A00 -DNTDDI_VERSION=0x0A00000C" \
     --enable-w32threads --enable-d3d11va --enable-dxva2 --enable-ffnvcodec --enable-nvenc --enable-amf --enable-mediafoundation \
     --enable-libx264 --enable-encoder=libx264,h264_nvenc,hevc_nvenc,h264_amf,hevc_amf,h264_mf,hevc_mf \
     --enable-hwaccel=h264_d3d11va,h264_d3d11va2,hevc_d3d11va,hevc_d3d11va2 --enable-filter=gfxcapture,ddagrab,scale_d3d11
  if { ${P}-nm "$OUT"/lib/*.a 2>/dev/null || true; } | grep -E ' U __mingw_v?swprintf$'; then
    echo "ERRO: swprintf sem tamanho; os cabeçalhos da biblioteca C não são os do sistema."; exit 1
  fi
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
