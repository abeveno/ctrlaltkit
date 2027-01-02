#!/bin/sh
# Cài Ctrl-Alt-Kit cho riêng người dùng này, không cần mật khẩu quản trị. Chạy lại để nâng cấp.
# Installs Ctrl-Alt-Kit for this user only; no administrator password. Run it again to upgrade.
#   ./install.sh            cài / install
#   ./install.sh --remove   gỡ / uninstall (giữ lại thiết lập và mô hình đã tải / keeps settings and downloaded models)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
place="$HOME/.local/opt/ctrl-alt-kit"
link="$HOME/.local/bin/ctrlaltkit"

if [ "${1:-}" = "--remove" ]; then
  [ ! -x "$place/CtrlAltKit" ] || "$place/CtrlAltKit" --unregister-shell-extension
  [ ! -L "$link" ] || rm "$link"
  rm -rf "$place"
  echo "Đã gỡ Ctrl-Alt-Kit / Ctrl-Alt-Kit was removed."
  exit 0
fi

[ -x "$here/app/CtrlAltKit" ] || { echo "Không thấy thư mục app cạnh file này / the app folder is not next to this file." >&2; exit 1; }
mkdir -p "$HOME/.local/opt" "$HOME/.local/bin"
# Chép xong hết rồi mới thay bản cũ, để lỗi giữa chừng không làm mất ứng dụng.
rm -rf "$place.new"
cp -R "$here/app" "$place.new"
rm -rf "$place"
mv "$place.new" "$place"
[ -e "$link" ] && [ ! -L "$link" ] || ln -sfn "$place/CtrlAltKit" "$link"
"$place/CtrlAltKit" --register-shell-extension
echo "Xong. Mở Ctrl-Alt-Kit trong menu ứng dụng, hoặc chuột phải vào file."
echo "Done. Open Ctrl-Alt-Kit from the application menu, or right-click a file."
