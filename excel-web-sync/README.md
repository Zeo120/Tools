# excel-web-sync

Double-click an `.xlsx` file on Linux and it opens in **Excel for the web** in a Chromium app window. Edits sync back to the file on your disk.

Excel for the web can only open files stored in OneDrive. This tool uploads the file to a OneDrive folder with [rclone](https://rclone.org), opens it, and keeps the two copies in sync.

Written in Rust using only the standard library (no crates). It runs `rclone` for OneDrive, `curl` for one Microsoft Graph call, and `chromium` to show the file.

## How syncing works

| Situation when you open a file | What happens |
|---|---|
| Not on OneDrive yet | Uploads the file, then opens it |
| Edited in Excel Web since last sync | Downloads those edits to the local file first. Nothing is overwritten. |
| Edited locally since last sync | Uploads the local version |
| Edited in both places | Keeps both: the Excel Web version goes in the original file, and your local version is saved as `name (local conflict YYYYMMDD-HHMMSS).xlsx` |

After a file is opened, a background watcher runs for 8 hours:

- **Local saves** (you, LibreOffice, an agent) are uploaded as soon as the file stops changing, usually within 10–15 seconds. Press F5 in Excel Web if the change doesn't appear.
- **Excel Web edits** are copied back to the local file every 15 seconds.

### Protection against lost edits

| Risk | What the tool does |
|---|---|
| Another program (e.g. Zoho WorkDrive, LibreOffice) is still writing the file | Waits until the file stops changing and works from a snapshot. It never uploads a half-written file. |
| The local file changes while Excel Web's version is downloading | Checks the local file again just before replacing it. If it changed, it syncs again instead. |
| Excel Web saves an older copy over a local change that was just uploaded | A cell-level check spots the undone change. The Excel Web version stays in the file and your change is kept as a conflict copy. |
| An agent read the file earlier and saves an older copy over Excel Web edits that were just pulled | Same check in the other direction. The Excel Web version stays in the file and the agent's save is kept as a conflict copy. |
| Two syncs at once (open, watcher, `--sync`, `--edit`) | One sync at a time per file. |
| OneDrive unreachable or file busy | That round is skipped and retried, never treated as a change. |

Before replacing a local file, the tool keeps the previous version in `~/.local/state/excel-web/history/` (last 20 per file). OneDrive's version history keeps every uploaded version.

Changes are detected by comparing OneDrive's QuickXorHash with the local file's hash (computed locally, so checking the file costs nothing). The cell-level check reads the `.xlsx` directly and compares constant cells only; formula cells are skipped because different programs store them differently. Sync state for each file is stored in `~/.local/state/excel-web/`.

Part of the [Tools](../) collection.

```sh
git clone https://github.com/Zeo120/Tools.git
cd Tools/excel-web-sync
```

## Requirements

Rust (to build), `rclone`, `curl`, `chromium`, `notify-send`, `setsid`

```sh
sudo pacman -S rust rclone curl chromium libnotify util-linux   # Arch
```

## Install

1. Link OneDrive: run `rclone config`, create a remote of type **Microsoft OneDrive**, and sign in.
2. Run the installer with that remote's name:

```sh
scripts/install.sh onedrive      # use the name you gave the remote
```

This builds the release binary, installs `~/.local/bin/excel-web-open` (with `excel-web-edit` as a link to it), adds an "Excel Web (OneDrive)" app, and makes it the default for `.xlsx`, `.xls` and `.xlsm` files.

Settings are in `~/.config/excel-web/config`:

```sh
REMOTE="onedrive"     # rclone remote name
FOLDER="Excel Web"    # OneDrive folder the files are uploaded to
POLL=15               # optional: seconds between Excel Web checks
KEEP_HISTORY=20       # optional: replaced versions kept per file
```

The `POLL` environment variable overrides the config file, which is useful for testing.

## Usage

- **Open:** double-click a spreadsheet, or run `excel-web-open file.xlsx`
- **Sync now:** `excel-web-open --sync file.xlsx`
- **Edit from an agent or script:** `excel-web-edit file.xlsx <command...>` (same as `excel-web-open --edit file.xlsx -- <command...>`). It syncs first (so the command sees the latest Excel Web edits), holds the file while the command runs, then uploads the result. Use this for any program that reads the file, changes it and saves it.
  - Exit code: the command's own exit code; `75` if the file couldn't be synced first (nothing was run); `127` if the command couldn't be started.
  - Example: `excel-web-edit Final.xlsx python3 update_sales.py Final.xlsx`
- **Help / version:** `excel-web-open --help`, `excel-web-open --version`
- **Uninstall:** `scripts/install.sh --uninstall`. LibreOffice Calc becomes the default again.

## Updating

After pulling changes: `cargo test --release && scripts/install.sh`. The installer replaces the binary safely, but background watchers that are already running keep the old version until the file is opened again or the watcher is restarted:

```sh
excel-web-open --sync <file>                                  # optional: sync now
setsid -f ~/.local/bin/excel-web-open --watch <file>          # start a watcher on the new build
```

## Limitations

- Excel Web doesn't always refresh by itself after a local change is uploaded. Press F5 in the Excel Web window.
- Upload speed depends on OneDrive: each request takes a few seconds, so a local change typically shows after 10–15 seconds.
- The cell-level stale-save check works on `.xlsx`/`.xlsm`. For old `.xls` files it can't compare cells, so only the hash-based checks apply.
- Formula cells are not compared (see above). A stale save that only changes formulas is not detected.

## Notes

- If two local files have the same name, they get separate OneDrive names (`Final.xlsx`, `Final (2).xlsx`).
- The Excel Web link comes from Microsoft Graph, using rclone's saved OAuth token. It works for both personal and work/school OneDrive.
- No sharing links are created. Files stay private to your OneDrive account.

## Project layout

```
Cargo.toml
CHANGELOG.md
src/
  main.rs       command line: open, --sync, --watch, --edit (and the excel-web-edit name)
  sync.rs       two-way sync, conflict and stale-save handling, watcher, locks
  onedrive.rs   rclone and Microsoft Graph calls, small JSON reader
  xlsx.rs       zip reader and cell extraction for the cell-level check
  inflate.rs    DEFLATE decoder (for .xlsx zip parts)
  hash.rs       QuickXorHash (OneDrive) and SHA-1 (state file names)
  config.rs     ~/.config/excel-web/config and environment
data/
  excel-web.desktop.in   desktop entry template
scripts/
  install.sh    build, install, set as default app (or --uninstall)
```

## Development

```sh
cargo test --release          # unit tests
cargo build --release
scripts/install.sh            # install the new build
```

To check the hash and cell reader against real files (compare with `rclone hashsum quickxor` and openpyxl):

```sh
VERIFY_FILES="$(ls ~/some/*.xlsx)" cargo test --release -- --ignored --nocapture dump
```

## License

MIT, see the [LICENSE](../LICENSE) file at the root of this repository.
