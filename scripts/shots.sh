#!/bin/bash
# Chụp các cửa sổ của bản macOS hoặc Linux vào một ảnh duy nhất, để xem giao diện mà không cần ngồi trước máy đó.
#   scripts/shots.sh <ảnh.png ra>      (cần ffmpeg trong PATH)
set -uo pipefail
cd "$(dirname "$0")/.."
result=$1
cargo build --locked -p fc-app --features screenshots || exit 1
kit="$PWD/target/debug/CtrlAltKit"
folder=$(mktemp -d)
ffmpeg -v error -f lavfi -i testsrc2=s=640x360:d=6 -f lavfi -i sine=d=6 -c:v libx264 -c:a aac "$folder/phim thử.mp4"
ffmpeg -v error -f lavfi -i testsrc2=s=800x600 -frames:v 1 "$folder/ảnh thử.png"
printf 'Chương 1\n\nTrời hôm nay rất đẹp.\n' > "$folder/sách.txt"
number=0
shot() {
  number=$((number + 1))
  local picture="$folder/shot.png"
  FC_SCREENSHOT="$picture" "$kit" "$@" > "$folder/log.txt" 2>&1 &
  local id=$!
  sleep 5
  touch "$folder/shot.want"
  for _ in $(seq 40); do [ -e "$folder/shot.want" ] || break; sleep 0.5; done
  kill $id 2>/dev/null; wait $id 2>/dev/null
  if [ -s "$picture" ]; then
    ffmpeg -v error -y -i "$picture" -vf "scale=1100:850:force_original_aspect_ratio=decrease,pad=1120:870:(ow-iw)/2:(oh-ih)/2:white" "$folder/part$number.png"
    rm "$picture"
  else
    echo "no picture of: $* $(cat "$folder/log.txt")"
    ffmpeg -v error -y -f lavfi -i color=red:s=1120x870 -frames:v 1 "$folder/part$number.png"
  fi
}
shot
shot --open "$folder/phim thử.mp4"
shot --settings
shot --components
shot --edit "$folder/ảnh thử.png"
shot --cut "$folder/phim thử.mp4"
shot --edit-video "$folder/phim thử.mp4"
shot --tool audiobook "$folder/sách.txt"
shot --files "$folder"
shot --text "$folder/sách.txt"
mkdir -p "$(dirname "$result")"
ffmpeg -v error -y -i "$folder/part%d.png" -vf tile=2x5 -frames:v 1 "$result"
ls -l "$result"
