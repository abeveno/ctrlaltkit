#!/bin/bash
# Dịch whisper-cli (chép lời bằng AI) thành một file duy nhất cho Linux x86-64.
#   scripts/whisper-linux.sh <commit của whisper.cpp> <thư mục ra>
set -euo pipefail
commit=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
source=$(mktemp -d)
cd "$source"
git init -q
git fetch -q --depth 1 https://github.com/ggml-org/whisper.cpp "$commit"
git checkout -q FETCH_HEAD
# GGML_NATIVE tắt để không lệ thuộc vào chip của máy dịch; AVX2 có trong mọi máy từ khoảng năm 2013.
cmake -B build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DGGML_NATIVE=OFF -DGGML_AVX=ON -DGGML_AVX2=ON -DGGML_FMA=ON -DGGML_F16C=ON \
  -DGGML_OPENMP=OFF -DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_SERVER=OFF -DWHISPER_SDL2=OFF -DWHISPER_CURL=OFF \
  -DCMAKE_EXE_LINKER_FLAGS="-static-libstdc++ -static-libgcc"
cmake --build build --config Release --target whisper-cli -j "$(nproc)"
cp build/bin/whisper-cli "$out/"
strip "$out/whisper-cli"
cp LICENSE "$out/whisper-LICENSE.txt"
ldd "$out/whisper-cli"
