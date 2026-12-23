# Uso: . tools/env-android.sh   (precisa de ANDROID_HOME e do NDK 27.2.12479018)
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/27.2.12479018}"
export ANDROID_NDK_ROOT="$ANDROID_NDK_HOME"
_b="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CC_aarch64_linux_android="$_b/aarch64-linux-android26-clang"
export CXX_aarch64_linux_android="$_b/aarch64-linux-android26-clang++"
export AR_aarch64_linux_android="$_b/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$_b/aarch64-linux-android26-clang"
# Páginas de 16 KB: exigido pelos aparelhos novos.
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
