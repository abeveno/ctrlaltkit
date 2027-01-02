#!/bin/bash
# Dùng thử bản macOS hoặc Linux đã đóng gói, như một người dùng mới: chuyển đổi, công cụ, rồi các phần AI phải tải về.
#   scripts/try.sh <Ctrl-Alt-Kit.app>
#   scripts/try.sh <thư mục đã giải nén từ .tar.gz> <file .AppImage>
set -uo pipefail
shopt -s extglob
system=$(uname)
if [ "$system" = Linux ]; then
  image=$(realpath "$2")
  package=$(realpath "$1")
  # Cài như người dùng, rồi thử bản đã cài.
  "$package/install.sh" || exit 1
  app="$HOME/.local/opt/ctrl-alt-kit"
else
  app=$(cd "$1" && pwd)/Contents/MacOS
fi
kit="$app/CtrlAltKit"
folder=$(mktemp -d)/"Thử nghiệm"
mkdir -p "$folder" && cd "$folder"
failed=0

# Chạy một việc; việc thứ nhất là tên, sau đó là file phải có khi xong.
try() {
  local name=$1 result=$2; shift 2
  local start=$SECONDS output
  if output=$("$@" 2>&1) && { [ -z "$result" ] || [ -s "$result" ]; }; then
    echo "OK      $name ($((SECONDS - start)) s)"
  else
    echo "FAILED  $name: $output"
    failed=1
  fi
}
# Độ dài tính bằng giây phải nằm trong khoảng.
lasts() {
  local seconds
  seconds=$("$app/ffmpeg" -i "$1" 2>&1 | sed -n 's/.*Duration: \([0-9]*\):\([0-9]*\):\([0-9.]*\).*/\1 \2 \3/p' | awk '{print $1*3600+$2*60+$3}')
  echo "        $1: $seconds s"
  awk -v s="${seconds:-0}" -v a="$2" -v b="$3" 'BEGIN{exit !(s>=a && s<=b)}' || { echo "FAILED  $1 should last $2..$3 s"; failed=1; }
}
to() { "$kit" --no-window --conversion-preset "$1" "$2"; }

"$app/ffmpeg" -v error -f lavfi -i testsrc2=s=640x360:d=3 -f lavfi -i sine=d=3 -c:v libx264 -c:a aac "phim.mp4"
"$app/ffmpeg" -v error -f lavfi -i testsrc2=s=400x300 -frames:v 1 "ảnh.png"
printf 'Chương 1\n\nTrời hôm nay rất đẹp. Chúng tôi đi dạo trong công viên và nói chuyện về những cuốn sách hay.\n' > "sách.txt"
printf 'Chapter 1\n\nThe weather is lovely today. We walked through the park and talked about good books.\n' > "book.txt"

"$app/ffmpeg" -v error -decoders | grep -i "jpeg *xl\|jxl" || echo "ffmpeg cannot read JPEG XL"

try "MP4 → MP3" "phim.mp3" to "To Mp3" "phim.mp4"; lasts "phim.mp3" 2.9 3.2
try "MP4 → WebM" "phim.webm" to "To Webm" "phim.mp4"
try "PNG → HEIC" "ảnh.heic" to "More formats/To Heic" "ảnh.png"
try "HEIC → JPG" "ảnh.jpg" to "To Jpg" "ảnh.heic"
try "PNG → PDF" "ảnh.pdf" to "To Pdf" "ảnh.png"
try "PDF → PNG" "" to "To Png" "ảnh.pdf"
try "TXT → EPUB" "sách.epub" to "To Epub" "sách.txt"
try "EPUB → MOBI" "sách.mobi" to "To Mobi" "sách.epub"
try "EPUB → DOCX" "sách.docx" to "To Docx" "sách.epub"
# Mọi preset mặc định, trừ các preset đổi cỡ và xoay.
"$kit" --list-presets | grep -v '^\(Scale\|Rotate\|Extract\)' > presets.txt
for source in "phim.mp4" "ảnh.png" "sách.epub"; do
  mkdir -p presets && cp "$source" presets/
  while read -r name; do
    case "$source/$name" in
      phim*/*"To Avif") continue ;;
      phim*/*"To "@(Mkv|Mp4|Webm|Ogv|Avi|Gif|Ogg|Flac|Wav|Mp3|Aac|M4a|Mov|Opus)*) ;;
      ảnh*/*"To "@(Png|Webp|Jpg|Ico|Heic|Tiff|Bmp|Avif)) ;;
      sách*/*"To "@(Azw3|Fb2|Html|Txt)) ;;
      *) continue ;;
    esac
    try "$source: $name" "" "$kit" --no-window --conversion-preset "$name" --output-folder "$folder/presets" "$source"
  done < presets.txt
done
ls presets | tr '\n' ' '; echo
{ [ -d "/Applications/Google Chrome.app" ] || command -v google-chrome chromium > /dev/null; } && { try "EPUB → PDF" "sách.pdf" to "To Pdf" "sách.epub"; try "DOCX → PDF" "" to "To Pdf" "sách.docx"; }

for id in onnxruntime upscale background erase vocals kokoro vieneu speech tinyasr-vi tinyasr-en; do try "download $id" "" "$kit" --install-component "$id"; done
try "upscale" "" "$kit" --no-window --tool upscale "ảnh.png" --option scale=2
try "remove the background" "" "$kit" --no-window --tool remove-background "ảnh.png"
try "erase an object" "" "$kit" --no-window --tool erase-object "ảnh.png" --option "mask=box 0.2,0.2 0.4,0.4"
try "separate vocals" "" "$kit" --no-window --tool vocals "phim.mp3"
try "extract the sound" "" "$kit" --no-window --tool extract-audio "phim.mp4" --option format=original
zip -q "gói.zip" "sách.txt" && try "unpack" "sách (2).txt" "$kit" --no-window --tool extract "gói.zip" --option place=own
printf '0.5,2,a\n' > "đoạn.csv" && try "cut" "" "$kit" --no-window --cut "phim.mp4" --segments "đoạn.csv"
try "audiobook Kokoro" "" "$kit" --no-window --tool audiobook "book.txt" --option language=en-us --option format=mp3
try "audiobook VieNeu" "" "$kit" --no-window --tool audiobook "sách.txt" --option language=vi --option format=mp3
ls -la
for made in book*.mp3 sách*.mp3; do lasts "$made" 4 15; done
for pair in "tinyasr book en weather park" "tinyasr sách vi công viên" "whisper book en weather park" "whisper sách vi công viên"; do
  engine=${pair%% *}
  # shellcheck disable=SC2086
  set -- ${pair#* }
  sound=$(ls "$1"*.mp3 2>/dev/null | head -1)
  [ -n "$sound" ] || { echo "FAILED  no sound for $1"; failed=1; continue; }
  heard=$("$kit" --no-window --tool transcribe "$sound" --option engine="$engine" --option language="$2" --option times=false 2>&1)
  echo "        $engine heard: $heard"
  text=$heard
  for word in "${@:3}"; do
    echo "$text" | grep -qi "$word" || { echo "FAILED  $engine transcribe: no \"$word\""; failed=1; }
  done
done
if [ "$system" = Linux ]; then
  "$app/ffmpeg" -v error -f lavfi -i color=white:s=900x200 -vf "drawtext=fontfile=$app/fonts/NotoSans-Regular.ttf:text='Xin chao Linux':fontsize=72:x=40:y=50" -frames:v 1 "chữ.png"
  try "read text in a picture" "" "$kit" --no-window --tool ocr "chữ.png" --option save=true
  cat chữ*.txt | grep -q "Linux" || { echo "FAILED  the text in the picture"; failed=1; }
  "$app/bsdtar" -cf "gói.iso" --format iso9660 "sách.txt" && try "unpack ISO" "" "$kit" --no-window --tool extract "gói.iso" --option place=own
  entry="$HOME/.local/share/applications/ctrl-alt-kit.desktop"
  try "the menus are there" "$entry" desktop-file-validate "$entry"
  try "the menus off" "" "$kit" --unregister-shell-extension
  [ ! -e "$entry" ] || { echo "FAILED  the menu item is still there"; failed=1; }
  # Máy chủ dịch của GitHub có thể không có FUSE, khi đó AppImage tự giải nén ra rồi chạy.
  export APPIMAGE_EXTRACT_AND_RUN=1
  try "AppImage" "appimage/phim.mp3" "$image" --no-window --conversion-preset "To Mp3" --output-folder "$folder/appimage" "phim.mp4"
  ls appimage
  unset APPIMAGE_EXTRACT_AND_RUN
else
try "Finder menu on" "$HOME/Library/Services/Ctrl-Alt-Kit.workflow/Contents/document.wflow" "$kit" --register-shell-extension
try "Finder menu off" "" "$kit" --unregister-shell-extension
[ ! -e "$HOME/Library/Services/Ctrl-Alt-Kit.workflow" ] || { echo "FAILED  the Finder item is still there"; failed=1; }
fi

# Cửa sổ phải mở được và còn sống sau vài giây.
for arguments in "" "--settings" "--edit ảnh.png" "--cut phim.mp4" "--tool audiobook sách.txt" "--files" "--text sách.txt" "--view ảnh.png"; do
  # shellcheck disable=SC2086
  "$kit" $arguments > window.txt 2>&1 & id=$!
  sleep 6
  if kill -0 $id 2>/dev/null; then
    echo "OK      window $arguments"
  else
    echo "FAILED  window $arguments: $(cat window.txt)"; failed=1
  fi
  kill $id 2>/dev/null; wait $id 2>/dev/null
done
if [ "$system" = Linux ]; then
  "$package/install.sh" --remove
  [ ! -e "$app" ] || { echo "FAILED  the app is still there after removing it"; failed=1; }
fi
exit $failed
