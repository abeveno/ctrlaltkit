#!/bin/bash
# Gom bản Linux thành một file AppImage và một gói .tar.gz có file cài, đặt trong release. Chạy trên Linux x86-64.
#   scripts/package-linux.sh <thư mục có ffmpeg, whisper-cli, bsdtar> <file runtime của AppImage> <thư mục font> [thư mục giấy phép]
# Cần squashfs-tools và desktop-file-utils.
set -euo pipefail
cd "$(dirname "$0")/.."
programs=$1 runtime=$2 fonts=$3 licences=${4:-}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="CtrlAltKit-$version-linux-x86_64"

cargo build --release --locked -p fc-app

stage=target/linux
app="$stage/$name/app"
rm -rf "$stage"
mkdir -p "$app/fonts" "$app/licences" release
cp target/release/CtrlAltKit "$programs"/{ffmpeg,whisper-cli,bsdtar} "$app/"
strip "$app/CtrlAltKit"
chmod 755 "$app"/{CtrlAltKit,ffmpeg,whisper-cli,bsdtar}
cp LICENSE.md "$app/licences/"
[ -z "$licences" ] || cp "$licences"/* "$app/licences/"
for font in NotoSans-Regular.ttf NotoSans-Bold.ttf NotoSansMono-Regular.ttf NotoSansMono-Bold.ttf NotoSansThai-Regular.ttf NotoSansDevanagari-Regular.ttf NotoSansCJK-Regular.ttc; do
  cp "$(find "$fonts" -name "$font" | head -1)" "$app/fonts/"
done

# Chỉ được cần thư viện có trong mọi bản Linux để bàn (libstdc++ thì trình duyệt và màn hình nền nào cũng cần).
for program in "$app"/{CtrlAltKit,ffmpeg,whisper-cli,bsdtar}; do
  if { ldd "$program" 2>&1 || true; } | grep -vE 'linux-vdso|ld-linux|lib(c|m|mvec|dl|rt|pthread|gcc_s|stdc\+\+)\.so|not a dynamic executable|statically linked'; then
    echo "$program needs libraries that not every Linux has" >&2
    exit 1
  fi
done
echo "needs glibc $(objdump -T "$app/CtrlAltKit" | grep -oE 'GLIBC_[0-9.]+' | sort -V | tail -1)"

cp installer/linux/{install.sh,README.txt} "$stage/$name/"
chmod 755 "$stage/$name/install.sh"
tar -C "$stage" --owner=0 --group=0 --sort=name -czf "release/$name.tar.gz" "$name"

# AppImage là phần chạy trước (runtime) nối với một ổ nén có file AppRun.
image="$stage/image"
cp -R "$app" "$image"
ln -s CtrlAltKit "$image/AppRun"
cp assets/icon.png "$image/ctrl-alt-kit.png"
ln -s ctrl-alt-kit.png "$image/.DirIcon"
printf '[Desktop Entry]\nType=Application\nName=Ctrl-Alt-Kit\nComment=Convert, view and edit files\nExec=CtrlAltKit --open %%F\nIcon=ctrl-alt-kit\nTerminal=false\nCategories=Utility;\nStartupWMClass=ctrl-alt-kit\nX-AppImage-Version=%s\n' "$version" > "$image/ctrl-alt-kit.desktop"
desktop-file-validate "$image/ctrl-alt-kit.desktop"
mksquashfs "$image" "$stage/image.squashfs" -root-owned -noappend -comp zstd -Xcompression-level 19 -quiet -no-progress
cat "$runtime" "$stage/image.squashfs" > "release/$name.AppImage"
chmod 755 "release/$name.AppImage"
(cd release && sha256sum "$name".*)
