#!/bin/bash
# Dùng thử bản macOS đã đóng gói, như một người dùng mới: chuyển đổi, công cụ, rồi các phần AI phải tải về.
#   scripts/try-mac.sh <Ctrl-Alt-Kit.app>
set -uo pipefail
app=$(cd "$1" && pwd)/Contents/MacOS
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

try "MP4 → MP3" "phim.mp3" to "To Mp3" "phim.mp4"; lasts "phim.mp3" 2.9 3.2
try "MP4 → WebM" "phim.webm" to "To Webm" "phim.mp4"
try "PNG → HEIC" "ảnh.heic" to "More formats/To Heic" "ảnh.png"
try "HEIC → JPG" "ảnh.jpg" to "To Jpg" "ảnh.heic"
try "PNG → PDF" "ảnh.pdf" to "To Pdf" "ảnh.png"
try "PDF → PNG" "" to "To Png" "ảnh.pdf"
try "TXT → EPUB" "sách.epub" to "To Epub" "sách.txt"
try "EPUB → MOBI" "sách.mobi" to "To Mobi" "sách.epub"
try "EPUB → DOCX" "sách.docx" to "To Docx" "sách.epub"
[ -d "/Applications/Google Chrome.app" ] && try "EPUB → PDF" "sách.pdf" to "To Pdf" "sách.epub"

for id in onnxruntime upscale kokoro vieneu speech; do try "download $id" "" "$kit" --install-component "$id"; done
try "upscale" "" "$kit" --no-window --tool upscale "ảnh.png" --option scale=2
try "audiobook Kokoro" "" "$kit" --no-window --tool audiobook "book.txt" --option language=en-us --option format=mp3
try "audiobook VieNeu" "" "$kit" --no-window --tool audiobook "sách.txt" --option language=vi --option format=mp3
ls -la
for made in book*.mp3 sách*.mp3; do lasts "$made" 4 15; done
for pair in "book en weather park" "sách vi công viên"; do
  set -- $pair
  sound=$(ls "$1"*.mp3 2>/dev/null | head -1)
  [ -n "$sound" ] || { echo "FAILED  no sound for $1"; failed=1; continue; }
  heard=$("$kit" --no-window --tool transcribe "$sound" --option language="$2" --option times=false 2>&1)
  echo "        heard: $heard"
  text=$(cat "$1"*[!0-9a-z.]*.txt 2>/dev/null; echo "$heard")
  for word in "${@:3}"; do
    echo "$text" | grep -qi "$word" || { echo "FAILED  transcribe: no \"$word\""; failed=1; }
  done
done
try "Finder menu on" "$HOME/Library/Services/Ctrl-Alt-Kit.workflow/Contents/document.wflow" "$kit" --register-shell-extension
try "Finder menu off" "" "$kit" --unregister-shell-extension
[ ! -e "$HOME/Library/Services/Ctrl-Alt-Kit.workflow" ] || { echo "FAILED  the Finder item is still there"; failed=1; }

# Cửa sổ phải mở được và còn sống sau vài giây.
for arguments in "" "--settings" "--edit ảnh.png" "--cut phim.mp4" "--tool audiobook sách.txt"; do
  # shellcheck disable=SC2086
  "$kit" $arguments > window.txt 2>&1 & id=$!
  sleep 6
  if kill -0 $id 2>/dev/null; then
    echo "OK      window $arguments"
    screencapture -x "$folder/cửa sổ$(echo "$arguments" | tr -d ' ./').png" 2>/dev/null
  else
    echo "FAILED  window $arguments: $(cat window.txt)"; failed=1
  fi
  kill $id 2>/dev/null; wait $id 2>/dev/null
done
[ -z "${SCREENSHOTS:-}" ] || { mkdir -p "$SCREENSHOTS"; cp "$folder"/cửa*.png "$SCREENSHOTS/" 2>/dev/null; }
exit $failed
