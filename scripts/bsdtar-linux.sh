#!/bin/bash
# Dịch bsdtar của libarchive, chương trình giải nén CAB, RPM, ISO, CPIO... mà `tar` của Linux không đọc được.
#   scripts/bsdtar-linux.sh <commit của libarchive> <thư mục ra>
# Cần cmake và các gói zlib1g-dev libbz2-dev liblzma-dev libzstd-dev liblz4-dev.
set -euo pipefail
commit=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
source=$(mktemp -d)
cd "$source"
git init -q
git fetch -q --depth 1 https://github.com/libarchive/libarchive "$commit"
git checkout -q FETCH_HEAD
# Chỉ đưa bản tĩnh của các thư viện nén cho trình liên kết, để file ra không cần thư viện nào ngoài libc.
mkdir static
for name in z bz2 lzma zstd lz4; do cp "$(gcc -print-file-name=lib$name.a)" static/; done
cmake -B build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DENABLE_TEST=OFF -DENABLE_CPIO=OFF -DENABLE_CAT=OFF -DENABLE_UNZIP=OFF \
  -DENABLE_OPENSSL=OFF -DENABLE_NETTLE=OFF -DENABLE_MBEDTLS=OFF -DENABLE_LIBB2=OFF -DENABLE_LIBXML2=OFF -DENABLE_EXPAT=OFF -DENABLE_LZO=OFF \
  -DENABLE_ACL=OFF -DENABLE_XATTR=OFF -DENABLE_PCREPOSIX=OFF -DENABLE_PCRE2POSIX=OFF -DENABLE_WERROR=OFF \
  -DZLIB_LIBRARY="$PWD/static/libz.a" -DBZIP2_LIBRARIES="$PWD/static/libbz2.a" -DBZIP2_LIBRARY_RELEASE="$PWD/static/libbz2.a" -DLIBLZMA_LIBRARY="$PWD/static/liblzma.a" \
  -DZSTD_LIBRARY="$PWD/static/libzstd.a" -DLZ4_LIBRARY="$PWD/static/liblz4.a"
cmake --build build --target bsdtar -j "$(nproc)"
cp build/bin/bsdtar "$out/"
strip "$out/bsdtar"
cp COPYING "$out/libarchive-LICENSE.txt"
"$out/bsdtar" --version
ldd "$out/bsdtar"
