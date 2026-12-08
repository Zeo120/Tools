# Changelog

## Unreleased

- Moved into the [Tools](../) repository (`excel-web-sync/`), with its history. Previously a separate repository.

## 0.2.0 — 2026-12-08

Rewritten in Rust (standard library only).

- **Live local sync:** the watcher now watches the local file and uploads saves within about 10–15 seconds, instead of only syncing on open.
- **Stale-save protection:** a cell-level check catches Excel Web saving an older copy over a fresh local change, and a program saving an older copy over Excel Web edits. The newer work is kept as a conflict copy instead of being lost.
- **Agent edit mode:** `excel-web-edit <file> <command...>` syncs first, holds the file while the command runs, then uploads.
- **Safer downloads:** the local file is re-checked just before it is replaced; the replaced version is kept in `~/.local/state/excel-web/history/`.
- **Busy files:** waits for files being written by other programs (e.g. Zoho WorkDrive) and skips a round instead of treating "unreadable" as "changed".
- **One sync at a time per file** across open, watcher, `--sync` and `--edit`.
- No longer needs `jq`, `python3` or `flock`. QuickXorHash, SHA-1, zip/DEFLATE and JSON handling are built in.
- Repository reorganised: `src/`, `data/`, `scripts/`.
- Sync state format is unchanged, so existing OneDrive name mappings carry over.

## 0.1.0 — 2026-12-08

First version (shell script): open spreadsheets in Excel Web via OneDrive with two-way sync on open and a 30-second background check.
