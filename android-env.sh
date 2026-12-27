#!/usr/bin/env bash
# NDK env for building android-ai for arm64 by hand (no cargo-ndk, no Gradle).
#   source ./android-env.sh
# Fixes that were needed for real:
#   - ring's build script looks for `aarch64-linux-android-clang` (no API level)
#     which the NDK does not ship -> we symlink it in ~/bin/ndk-wrap
#   - cargo-apk2 wants ANDROID_NDK_ROOT, AGP wants ANDROID_HOME; both set here
set -a
export ANDROID_HOME=${ANDROID_HOME:-/home/mrksvt/android-sdk}
export ANDROID_SDK_ROOT=$ANDROID_HOME
export ANDROID_NDK_ROOT=${ANDROID_NDK_ROOT:-$ANDROID_HOME/ndk/28.2.13676358}
NDKBIN=$ANDROID_NDK_ROOT/toolchains/llvm/prebuilt/linux-x86_64/bin
export PATH="$NDKBIN:$HOME/bin/ndk-wrap:$ANDROID_HOME/platform-tools:$PATH"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$NDKBIN/aarch64-linux-android26-clang
export CC_aarch64_linux_android=$NDKBIN/aarch64-linux-android26-clang
export CXX_aarch64_linux_android=$NDKBIN/aarch64-linux-android26-clang++
export AR_aarch64_linux_android=$NDKBIN/llvm-ar
export CC_aarch64-linux-android=$NDKBIN/aarch64-linux-android26-clang
export CXX_aarch64-linux-android=$NDKBIN/aarch64-linux-android26-clang++
export AR_aarch64-linux-android=$NDKBIN/llvm-ar
export LLAMA_SRC=${LLAMA_SRC:-/tmp/llama.cpp}
export LLAMA_LIB_DIR=${LLAMA_LIB_DIR:-/tmp/llama-android-arm64/bin}
export AI_ANDROID_API=26
set +a
