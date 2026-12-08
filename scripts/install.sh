#!/bin/bash
# Build excel-web-open and make it the default app for spreadsheets.
# Usage: scripts/install.sh [rclone-remote-name]      (default: onedrive)
#        scripts/install.sh --uninstall               (LibreOffice Calc becomes the default again)
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
bin="$HOME/.local/bin"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
conf="${XDG_CONFIG_HOME:-$HOME/.config}/excel-web"
mimes="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet application/vnd.ms-excel application/vnd.ms-excel.sheet.macroEnabled.12"

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$bin/excel-web-open" "$bin/excel-web-edit" "$apps/excel-web.desktop"
  for m in $mimes; do xdg-mime default libreoffice-calc.desktop "$m"; done
  update-desktop-database "$apps" 2>/dev/null || true
  echo "Uninstalled. LibreOffice Calc is the default again. (Config kept in $conf)"
  exit 0
fi

for c in cargo rclone curl chromium notify-send setsid; do
  command -v "$c" >/dev/null || { echo "Missing: $c  (Arch: sudo pacman -S rust rclone curl chromium libnotify util-linux)"; exit 1; }
done

(cd "$root" && cargo build --release --quiet)

remote="${1:-onedrive}"
mkdir -p "$bin" "$apps" "$conf"
# install to a temp name, then rename: running watchers keep the old binary until they restart
install -m 755 "$root/target/release/excel-web-open" "$bin/.excel-web-open.new"
mv -f "$bin/.excel-web-open.new" "$bin/excel-web-open"
ln -sfn excel-web-open "$bin/excel-web-edit"
sed "s|@BIN@|$bin|" "$root/data/excel-web.desktop.in" > "$apps/excel-web.desktop"
[ -f "$conf/config" ] || printf 'REMOTE="%s"\nFOLDER="Excel Web"\n' "$remote" > "$conf/config"
for m in $mimes; do xdg-mime default excel-web.desktop "$m"; done
update-desktop-database "$apps" 2>/dev/null || true

echo "Installed $("$bin/excel-web-open" --version). Settings: $conf/config"
rclone listremotes | grep -qx "$(. "$conf/config"; echo "$REMOTE"):" \
  || echo "Next: run 'rclone config' and create a Microsoft OneDrive remote named in $conf/config"
