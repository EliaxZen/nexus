#!/usr/bin/env bash
# tools/pacote.sh windows|android|manifesto  -> arquivos prontos em dist/
set -euo pipefail
cd "$(dirname "$0")/.."; mkdir -p dist
V=$(tools/versao.sh)
case ${1:?} in
windows)
  export CARGO_TARGET_DIR=target/win; T=x86_64-pc-windows-gnu
  # Sem caminhos nem datas no arquivo. Entre duas montagens só muda a ordem da lista de DLLs, que é do ligador.
  export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}
  C=${CARGO_HOME:-$HOME/.cargo}
  export RUSTFLAGS="--remap-path-prefix=$PWD=nexus --remap-path-prefix=$C=cargo -C link-arg=-Wl,--no-insert-timestamp"
  export CFLAGS_x86_64_pc_windows_gnu="-ffile-prefix-map=$PWD=nexus -ffile-prefix-map=$C=cargo"
  export CXXFLAGS_x86_64_pc_windows_gnu=$CFLAGS_x86_64_pc_windows_gnu
  cargo build --locked --release -p nexus-app --bin nexus --target $T
  makensis -V2 -DVERSION="$V" -DEXE="$PWD/target/win/$T/release/nexus.exe" -DOUT="$PWD/dist/NEXUS-Windows.exe" packaging/nexus.nsi ;;
android)
  . tools/env-android.sh
  export CARGO_TARGET_DIR=target/and; T=aarch64-linux-android
  cargo build --locked --release -p nexus-app --lib --target $T
  J=android/app/src/main/jniLibs/arm64-v8a; mkdir -p $J; cp target/and/$T/release/libnexus_app.so $J/
  (cd android && ./gradlew -q :app:assembleRelease)
  cp android/app/build/outputs/apk/release/app-release.apk dist/NEXUS-Android.apk ;;
manifesto)
  cargo run --locked -q --release -p nexus-release -- manifest "$V" NOTAS.md "https://github.com/EliaxZen/nexus/releases/download/v$V" dist/latest.json \
    windows=dist/NEXUS-Windows.exe android=dist/NEXUS-Android.apk ;;
*) exit 1 ;;
esac
ls -la dist
