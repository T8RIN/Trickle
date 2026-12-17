#!/bin/sh
set -eu

cd "$(dirname "$0")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

version=1.32.0
curl -fsSL "https://repo.maven.apache.org/maven2/com/microsoft/onnxruntime/onnxruntime-android/$version/onnxruntime-android-$version.aar" -o "$work/ort.aar"
unzip -q "$work/ort.aar" 'headers/*' -d "$work"

ndk=${ANDROID_NDK_HOME:-"$ANDROID_HOME/ndk/28.1.13356709"}
build() {
    "$ndk"/toolchains/llvm/prebuilt/*/bin/"${1}24-clang++" \
        -std=c++17 -O3 -ffp-contract=off -fPIC -fvisibility=hidden \
        -I"$work/headers" -shared -static-libstdc++ -Wl,-z,max-page-size=16384 \
        -Wl,--no-undefined -Wl,--gc-sections -s attention.cpp cache.cpp -o "../libs/$2/libtrickle_svg.so"
}

build armv7a-linux-androideabi armeabi-v7a
build aarch64-linux-android arm64-v8a
build x86_64-linux-android x86_64
