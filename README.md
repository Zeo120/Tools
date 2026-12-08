# excel-web-sync

Double-click an `.xlsx` file on Linux and it opens in **Excel for the web** in a Chromium app window. Edits sync back to the file on your disk.

Excel for the web can only open files stored in OneDrive. This tool uploads the file to a OneDrive folder with [rclone](https://rclone.org), opens it, and keeps the two copies in sync.

## How syncing works

| Situation when you open a file | What happens |
|---|---|
| Not on OneDrive yet | Uploads the file, then opens it |
| Edited in Excel Web since last sync | Downloads those edits to the local file first. Nothing is overwritten. |
| Edited locally since last sync | Uploads the local version |
| Edited in both places | Keeps both: the Excel Web version goes in the original file, and your local version is saved as `name (local conflict YYYYMMDD-HHMM).xlsx` |

While you're editing, a background check runs every 30 seconds for 8 hours. It copies Excel Web edits back to the local file automatically.

Changes are detected by comparing OneDrive's QuickXorHash with the local file's hash. The last synced hash for each file is stored in `~/.local/state/excel-web/`.

## Requirements

`rclone`, `jq`, `curl`, `chromium`, `notify-send`, `python3`, `flock`

```sh
sudo pacman -S rclone jq curl chromium libnotify python util-linux   # Arch
```

## Install

1. Link OneDrive: run `rclone config`, create a remote of type **Microsoft OneDrive**, and sign in.
2. Run the installer with that remote's name:

```sh
./install.sh onedrive      # use the name you gave the remote
```

This installs `~/.local/bin/excel-web-open`, adds an "Excel Web (OneDrive)" app, and makes it the default for `.xlsx`, `.xls` and `.xlsm` files.

Settings are in `~/.config/excel-web/config`:

```sh
REMOTE="onedrive"     # rclone remote name
FOLDER="Excel Web"    # OneDrive folder the files are uploaded to
```

## Usage

- **Open:** double-click a spreadsheet, or run `excel-web-open file.xlsx`
- **Sync now:** `excel-web-open --sync file.xlsx`
- **Uninstall:** `./install.sh --uninstall`. LibreOffice Calc becomes the default again.

## Notes

- If two local files have the same name, they get separate OneDrive names (`Final.xlsx`, `Final (2).xlsx`).
- The Excel Web link comes from Microsoft Graph, using rclone's saved OAuth token. It works for both personal and work/school OneDrive.
- No sharing links are created. Files stay private to your OneDrive account.
