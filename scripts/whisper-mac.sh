#!/bin/bash
# Dịch whisper-cli (chép lời bằng AI) thành một file duy nhất cho macOS chip ARM.
#   scripts/whisper-mac.sh <commit của whisper.cpp> <thư mục ra>
set -euo pipefail
commit=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
source=$(mktemp -d)
cd "$source"
git init -q
git fetch -q --depth 1 https://github.com/ggml-org/whisper.cpp "$commit"
git checkout -q FETCH_HEAD
# GGML_NATIVE tắt để chạy được trên mọi đời chip M, không chỉ loại chip của máy dịch.
cmake -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-12.0}" \
  -DBUILD_SHARED_LIBS=OFF -DGGML_NATIVE=OFF -DGGML_CPU_ARM_ARCH=armv8.4-a+dotprod -DGGML_METAL=ON -DGGML_METAL_EMBED_LIBRARY=ON \
  -DGGML_OPENMP=OFF -DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_SERVER=OFF -DWHISPER_SDL2=OFF -DWHISPER_CURL=OFF
cmake --build build --config Release --target whisper-cli -j "$(sysctl -n hw.ncpu)"
cp build/bin/whisper-cli "$out/"
strip "$out/whisper-cli"
cp LICENSE "$out/whisper-LICENSE.txt"
otool -L "$out/whisper-cli"
