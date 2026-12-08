//! excel-web-open: open a local spreadsheet in Excel for the web (via OneDrive) with safe
//! two-way sync. Standard library only; talks to OneDrive through `rclone`.
//!
//! Usage:
//!   excel-web-open <file>                       open in Excel Web and keep it in sync
//!   excel-web-open --sync <file>                sync once now
//!   excel-web-open --edit <file> -- <cmd...>    for agents/scripts: sync, hold the file while
//!                                               <cmd> runs, then upload
//!   excel-web-edit <file> <cmd...>              same as --edit (installed as a symlink)

mod config;
mod hash;
mod inflate;
mod onedrive;
mod sync;
mod xlsx;

use config::Config;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{exit, Command, Stdio};
use sync::{notify, FileSync, Skip};

const USAGE: &str = "\
Usage:
  excel-web-open <file>                     open in Excel Web (and keep it in sync)
  excel-web-open --sync <file>              sync once now
  excel-web-open --edit <file> -- <cmd...>  sync, hold the file while <cmd> runs, then upload
  excel-web-edit <file> <cmd...>            same as --edit
Settings: ~/.config/excel-web/config  (REMOTE=<rclone remote>, FOLDER=<OneDrive folder>)";

enum Mode {
    Open,
    Sync,
    Watch,
    Edit(Vec<String>),
}

fn fail(msg: &str) -> ! {
    notify(msg, true);
    exit(1);
}

fn parse_args() -> (Mode, String) {
    let mut args: Vec<String> = std::env::args().collect();
    let prog = args.remove(0);
    let as_edit = prog.rsplit('/').next() == Some("excel-web-edit");
    if as_edit {
        if args.len() < 2 {
            eprintln!("Usage: excel-web-edit <file> <command...>");
            exit(2);
        }
        let file = args.remove(0);
        if args.first().map(String::as_str) == Some("--") {
            args.remove(0);
        }
        return (Mode::Edit(args), file);
    }
    let first = args.first().cloned().unwrap_or_default();
    match first.as_str() {
        "" | "-h" | "--help" => {
            println!("{USAGE}");
            exit(if first.is_empty() { 2 } else { 0 });
        }
        "-V" | "--version" => {
            println!("excel-web-open {}", env!("CARGO_PKG_VERSION"));
            exit(0);
        }
        "--sync" | "--watch" | "--edit" => {
            args.remove(0);
            if args.is_empty() {
                eprintln!("{USAGE}");
                exit(2);
            }
            let file = args.remove(0);
            let mode = match first.as_str() {
                "--sync" => Mode::Sync,
                "--watch" => Mode::Watch,
                _ => {
                    if args.first().map(String::as_str) == Some("--") {
                        args.remove(0);
                    }
                    if args.is_empty() {
                        eprintln!("Usage: excel-web-open --edit <file> -- <command...>");
                        exit(2);
                    }
                    Mode::Edit(args)
                }
            };
            (mode, file)
        }
        _ => (Mode::Open, first),
    }
}

fn main() {
    let (mode, file) = parse_args();
    let path = match std::fs::canonicalize(&file) {
        Ok(p) if p.is_file() => p,
        _ => fail(&format!("File not found: {file}")),
    };
    let cfg = Config::load();
    if Command::new("rclone").arg("version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err() {
        fail("rclone is not installed. Run: sudo pacman -S rclone");
    }
    let remote = cfg.remote.clone();
    let fs = FileSync::new(cfg, path.clone()).unwrap_or_else(|e| fail(&format!("Could not set up sync state: {e}")));
    if !fs.od.exists() {
        fail(&format!("OneDrive remote '{remote}' not found. Run: rclone config"));
    }
    let name = fs.name.clone();

    match mode {
        Mode::Watch => fs.watch(),
        Mode::Edit(cmd) => exit(fs.edit(&cmd)),
        Mode::Sync => match fs.sync_retrying(3) {
            Ok(_) => {}
            Err(Skip::Busy) => fail(&format!("{name} is busy (being written) or OneDrive is unreachable. Try again shortly.")),
            Err(Skip::Failed(m)) => fail(&format!("Sync failed for {name}: {m}")),
        },
        Mode::Open => {
            notify(&format!("Syncing {name} with OneDrive…"), false);
            match fs.sync_retrying(3) {
                Ok(_) => {}
                Err(Skip::Busy) => fail(&format!(
                    "{name} is busy (still being written, e.g. by Zoho) or OneDrive is unreachable. Try again in a moment."
                )),
                Err(Skip::Failed(m)) => fail(&format!("Sync failed for {name}: {m}")),
            }
            let url = fs
                .od
                .web_url(&fs.onedrive_path)
                .unwrap_or_else(|| fail(&format!("Could not get the Excel Web link for {name}. Try: rclone config reconnect {remote}:")));

            // background watcher in its own session, so it outlives this process and the browser
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("excel-web-open"));
            let _ = Command::new("setsid")
                .arg("-f")
                .arg(exe)
                .arg("--watch")
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            drop(fs); // remove the temp folder before handing over to the browser
            let err = Command::new("chromium").arg(format!("--app={url}")).stdout(Stdio::null()).stderr(Stdio::null()).exec();
            fail(&format!("Could not start Chromium: {err}"));
        }
    }
}
