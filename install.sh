#!/bin/bash
# Install excel-web-open and make it the default app for .xlsx/.xls files.
# Usage: ./install.sh [rclone-remote-name]      (default: onedrive)
#        ./install.sh --uninstall               (restores LibreOffice Calc as default)
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
bin="$HOME/.local/bin"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
conf="${XDG_CONFIG_HOME:-$HOME/.config}/excel-web"
mimes="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet application/vnd.ms-excel application/vnd.ms-excel.sheet.macroEnabled.12"

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$bin/excel-web-open" "$apps/excel-web.desktop"
  for m in $mimes; do xdg-mime default libreoffice-calc.desktop "$m"; done
  update-desktop-database "$apps" 2>/dev/null || true
  echo "Uninstalled. LibreOffice Calc is the default again. (Config kept in $conf)"
  exit 0
fi

for c in rclone jq curl chromium notify-send python3 flock; do
  command -v "$c" >/dev/null || { echo "Missing: $c  (Arch: sudo pacman -S rclone jq curl chromium libnotify python util-linux)"; exit 1; }
done

remote="${1:-onedrive}"
mkdir -p "$bin" "$apps" "$conf"
install -m 755 "$here/excel-web-open" "$bin/excel-web-open"
sed "s|@BIN@|$bin|" "$here/excel-web.desktop.in" > "$apps/excel-web.desktop"
[ -f "$conf/config" ] || printf 'REMOTE="%s"\nFOLDER="Excel Web"\n' "$remote" > "$conf/config"
for m in $mimes; do xdg-mime default excel-web.desktop "$m"; done
update-desktop-database "$apps" 2>/dev/null || true

echo "Installed. Settings: $conf/config"
rclone listremotes | grep -qx "$(. "$conf/config"; echo "$REMOTE"):" \
  || echo "Next: run 'rclone config' and create a Microsoft OneDrive remote named in $conf/config"
