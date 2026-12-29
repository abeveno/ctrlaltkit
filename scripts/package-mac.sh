#!/bin/bash
# Gom bản macOS thành Ctrl-Alt-Kit.app rồi đóng vào file .dmg trong release. Chạy trên máy Mac chip ARM.
#   scripts/package-mac.sh <ffmpeg> <whisper-cli> [thư mục có thêm giấy phép]
set -euo pipefail
cd "$(dirname "$0")/.."
ffmpeg=$1 whisper=$2 licences=${3:-}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET:-12.0}

cargo build --release --locked -p fc-app

stage=target/dmg
app="$stage/Ctrl-Alt-Kit.app"
rm -rf "$stage"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" release
sed "s/@VERSION@/$version/; s/@SYSTEM@/$MACOSX_DEPLOYMENT_TARGET/" installer/macos/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp installer/macos/AppIcon.icns LICENSE.md "$app/Contents/Resources/"
[ -z "$licences" ] || cp "$licences"/* "$app/Contents/Resources/"
cp target/release/CtrlAltKit "$ffmpeg" "$whisper" "$app/Contents/MacOS/"
chmod 755 "$app/Contents/MacOS/"*

# Mọi chương trình phải là bản ARM và chỉ dùng thư viện có sẵn trong macOS.
for program in "$app/Contents/MacOS/"*; do
  lipo -archs "$program" | grep -q arm64
  if otool -L "$program" | tail -n +2 | grep -vE '^\s+(/usr/lib/|/System/Library/)'; then
    echo "$program needs libraries that are not part of macOS" >&2
    exit 1
  fi
done

# Chip ARM chỉ chạy chương trình có chữ ký. Chưa có chứng chỉ của Apple nên ký tạm.
for program in ffmpeg whisper-cli; do codesign --force --sign - "$app/Contents/MacOS/$program"; done
codesign --force --sign - "$app"
codesign --verify --strict --verbose=2 "$app"

ln -s /Applications "$stage/Applications"
cp installer/macos/*.txt "$stage/"
dmg="release/CtrlAltKit-$version-macos-arm64.dmg"
hdiutil create -volname "Ctrl-Alt-Kit $version" -srcfolder "$stage" -fs HFS+ -format UDZO -imagekey zlib-level=9 -ov "$dmg"
shasum -a 256 "$dmg"
