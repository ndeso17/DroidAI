#!/usr/bin/env bash
# Build the Android APK: native Kotlin UI (Gradle) + Rust engine (cdylib).
#
#   ./build-android.sh          # build + install debug APK on the connected phone
#   ./build-android.sh build    # stop after the APK is built
#
# Steps:
#   1. cargo build the Rust crate for aarch64-linux-android -> libandroid_ai.so
#   2. copy that plus llama.cpp libs and the rustxng binary into jniLibs/arm64-v8a
#   3. ./gradlew assembleDebug (AGP packages jniLibs, compiles Kotlin/Compose)
#
# Everything it needs is already on this machine:
#   - NDK r28 (16 KB aligned .so by default)
#   - llama.cpp cross-built in /tmp/llama-android-arm64/bin
#   - RustXNG cross-built in /tmp/RustXNG/target/aarch64-linux-android/release
set -euo pipefail

SDK=${ANDROID_SDK:-/home/mrksvt/android-sdk}
NDK=${ANDROID_NDK_ROOT:-$SDK/ndk/28.2.13676358}
LLAMA_DIR=${LLAMA_LIB_DIR:-/tmp/llama-android-arm64/bin}
RUSTXNG_BIN=${RUSTXNG_BIN:-/tmp/RustXNG/target/aarch64-linux-android/release/rustxng}
HERE=$(cd "$(dirname "$0")" && pwd)
JNI=$HERE/android/app/src/main/jniLibs/arm64-v8a
ABI=arm64-v8a

[ -d "$NDK" ] || { echo "missing NDK at $NDK"; exit 1; }
[ -f "$LLAMA_DIR/libllama.so" ] || { echo "missing $LLAMA_DIR/libllama.so"; exit 1; }

echo "==> building libandroid_ai.so (arm64)"
cd "$HERE"
export ANDROID_HOME=$SDK ANDROID_SDK_ROOT=$SDK ANDROID_NDK_ROOT=$NDK
export LLAMA_SRC=${LLAMA_SRC:-/tmp/llama.cpp}
export LLAMA_LIB_DIR=$LLAMA_DIR
# ring (via reqwest/rustls) looks for `aarch64-linux-android-clang`, which the
# NDK does not ship (it has -26-clang). android-env.sh symlinks those names.
NDKBIN=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin
export PATH="$NDKBIN:$HOME/bin/ndk-wrap:$PATH"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$NDKBIN/aarch64-linux-android26-clang
export CC_aarch64_linux_android=$CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER
export AR_aarch64_linux_android=$NDKBIN/llvm-ar
cargo build --release --target aarch64-linux-android --lib

echo "==> copying jniLibs/$ABI"
mkdir -p "$JNI"
install -m644 "$HERE/target/aarch64-linux-android/release/libandroid_ai.so" "$JNI/"
for f in libllama.so libggml.so libggml-base.so libggml-cpu.so; do
  [ -f "$LLAMA_DIR/$f" ] || { echo "missing $f in $LLAMA_DIR"; exit 1; }
  install -m644 "$LLAMA_DIR/$f" "$JNI/"
done
# RustXNG is a *binary*, but Android only extracts and chmod +x files named
# lib*.so inside lib/<abi>/. Same trick as Termux/ripgrep-android.
[ -f "$RUSTXNG_BIN" ] || { echo "missing $RUSTXNG_BIN (build RustXNG for android)"; exit 1; }
install -m755 "$RUSTXNG_BIN" "$JNI/librustxng.so"
ls -lh "$JNI"

echo "==> gradle assembleDebug"
cd "$HERE/android"
./gradlew assembleDebug

APK=$HERE/android/app/build/outputs/apk/debug/app-debug.apk
ls -lh "$APK"

if [ "${1:-install}" = "install" ]; then
  echo "==> installing"
  adb install -r "$APK"
fi
