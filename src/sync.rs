//! Two-way sync between one local file and its OneDrive copy.
//!
//! State per file lives in `<state>/<key>` (key = first 16 hex chars of SHA-1 of the path):
//!   line 1: OneDrive name   line 2: last synced QuickXorHash   line 3: last action (push/pull/same)
//! `<state>/files/<key>.synced` is the last synced content and `.prev` the one before it;
//! they let us spot a stale save (an older copy written over newer edits) cell by cell.
//! The format is the same as the earlier shell version, so existing mappings carry over.

use crate::config::Config;
use crate::hash::{quickxor_file, sha1_hex};
use crate::onedrive::{OneDrive, Remote};
use crate::xlsx;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// Why a sync round did nothing: retry later, or a real failure.
#[derive(Debug)]
pub enum Skip {
    /// file still being written, OneDrive unreachable, or something changed mid-sync
    Busy,
    Failed(String),
}

#[derive(Debug, PartialEq)]
pub enum Did {
    Nothing,
    Pushed,
    Pulled,
}

#[derive(Clone, Copy, PartialEq)]
enum Why {
    Normal,
    /// both sides changed
    Conflict,
    /// Excel Web saved an older copy over a local change that had just been uploaded
    Reverted,
    /// a local program saved an older copy over Excel Web edits that had just been pulled
    Stale,
}

pub type SyncResult = Result<Did, Skip>;

pub fn notify(msg: &str, error: bool) {
    let icon = if error { "dialog-error" } else { "x-office-spreadsheet" };
    let _ = Command::new("notify-send").args(["-i", icon, "Excel Web", msg]).status();
    if error {
        eprintln!("{msg}");
    } else {
        println!("{msg}");
    }
}

fn stamp() -> String {
    Command::new("date")
        .arg("+%Y%m%d-%H%M%S")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            secs.to_string()
        })
}

/// (size, mtime in whole seconds): what "the file changed" means for us.
pub fn stat(p: &Path) -> Option<(u64, u64)> {
    let m = fs::metadata(p).ok()?;
    let t = m.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    Some((m.len(), t))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Temporary working folder, removed on drop.
struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An exclusive lock on a file; released when dropped.
pub struct Lock(#[allow(dead_code)] File);

fn open_lock(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).truncate(false).write(true).open(path)
}

/// Wait up to `timeout` for an exclusive lock.
pub fn lock_wait(path: &Path, timeout: Duration) -> Option<Lock> {
    let f = open_lock(path).ok()?;
    let until = Instant::now() + timeout;
    loop {
        if f.try_lock().is_ok() {
            return Some(Lock(f));
        }
        if Instant::now() >= until {
            return None;
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// Take an exclusive lock only if it's free right now.
pub fn lock_now(path: &Path) -> Option<Lock> {
    let f = open_lock(path).ok()?;
    f.try_lock().ok().map(|_| Lock(f))
}

pub struct FileSync {
    pub cfg: Config,
    pub od: OneDrive,
    pub file: PathBuf,
    pub name: String,
    state: PathBuf,
    copies: PathBuf,
    hist: PathBuf,
    pub onedrive_path: String, // "<folder>/<name>"
    pub rpath: String,         // "<remote>:<folder>/<name>"
    tmp: TempDir,
}

fn is_state_key(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

impl FileSync {
    pub fn new(cfg: Config, file: PathBuf) -> io::Result<FileSync> {
        let key = sha1_hex(file.to_string_lossy().as_bytes())[..16].to_string();
        let sd = cfg.state_dir.clone();
        fs::create_dir_all(sd.join("files"))?;
        let hist = sd.join("history").join(&key);
        fs::create_dir_all(&hist)?;
        let state = sd.join(&key);
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();

        // OneDrive name: reuse the mapping; otherwise avoid names other local files already use.
        let rname = match fs::read_to_string(&state).ok().and_then(|s| s.lines().next().map(str::to_string)) {
            Some(n) if !n.is_empty() => n,
            _ => {
                let mut taken = Vec::new();
                for e in fs::read_dir(&sd)?.flatten() {
                    if is_state_key(&e.file_name().to_string_lossy()) {
                        if let Some(l) = fs::read_to_string(e.path()).ok().and_then(|s| s.lines().next().map(str::to_string)) {
                            taken.push(l);
                        }
                    }
                }
                let (stem, ext) = match name.rsplit_once('.') {
                    Some((s, e)) => (s.to_string(), format!(".{e}")),
                    None => (name.clone(), String::new()),
                };
                let mut candidate = name.clone();
                let mut n = 2;
                while taken.contains(&candidate) {
                    candidate = format!("{stem} ({n}){ext}");
                    n += 1;
                }
                candidate
            }
        };
        let tmp = sd.join(format!(".tmp.{}.{}", std::process::id(), now_secs()));
        fs::create_dir_all(&tmp)?;
        let onedrive_path = format!("{}/{}", cfg.folder, rname);
        let rpath = format!("{}:{}", cfg.remote, onedrive_path);
        let od = OneDrive { remote: cfg.remote.clone() };
        Ok(FileSync {
            copies: sd.join("files").join(&key),
            od,
            file,
            name,
            state,
            hist,
            onedrive_path,
            rpath,
            tmp: TempDir(tmp),
            cfg,
        })
    }

    pub fn lock_path(&self, kind: &str) -> PathBuf {
        PathBuf::from(format!("{}.{kind}", self.state.display()))
    }

    fn state_line(&self, n: usize) -> Option<String> {
        fs::read_to_string(&self.state).ok()?.lines().nth(n).map(str::to_string).filter(|s| !s.is_empty())
    }
    pub fn last(&self) -> Option<String> {
        self.state_line(1)
    }
    fn action(&self) -> Option<String> {
        self.state_line(2)
    }
    fn rname(&self) -> &str {
        self.onedrive_path.rsplit('/').next().unwrap_or(&self.name)
    }
    fn synced(&self) -> PathBuf {
        PathBuf::from(format!("{}.synced", self.copies.display()))
    }
    fn prev(&self) -> PathBuf {
        PathBuf::from(format!("{}.prev", self.copies.display()))
    }
    fn tmp(&self, n: &str) -> PathBuf {
        self.tmp.0.join(n)
    }

    /// Record a sync: the hash, what we did, and a copy of the content.
    fn save(&self, hash: &str, action: &str, content: &Path) -> io::Result<()> {
        if action != "same" && self.synced().exists() {
            fs::rename(self.synced(), self.prev())?;
        }
        let new = PathBuf::from(format!("{}.synced.new", self.copies.display()));
        fs::copy(content, &new)?;
        fs::rename(&new, self.synced())?;
        let st = PathBuf::from(format!("{}.new", self.state.display()));
        fs::write(&st, format!("{}\n{}\n{}\n", self.rname(), hash, action))?;
        fs::rename(st, &self.state)
    }

    fn keep_history(&self, content: &Path, label: &str) {
        let ext = self.name.rsplit_once('.').map(|(_, e)| e).unwrap_or("xlsx");
        let _ = fs::copy(content, self.hist.join(format!("{}-{label}.{ext}", stamp())));
        if let Ok(rd) = fs::read_dir(&self.hist) {
            let mut all: Vec<_> = rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
            all.sort_by(|a, b| b.0.cmp(&a.0));
            for (_, p) in all.into_iter().skip(self.cfg.keep_history) {
                let _ = fs::remove_file(p);
            }
        }
    }

    /// Copy the local file once it has stopped changing (Zoho, LibreOffice or an agent may be
    /// writing it). Returns the snapshot's hash, or `None` if it never settled.
    fn snapshot(&self) -> Option<String> {
        for _ in 0..20 {
            let a = stat(&self.file)?;
            thread::sleep(Duration::from_secs(2));
            let b = stat(&self.file)?;
            if a == b && now_secs().saturating_sub(b.1) >= 2 {
                fs::copy(&self.file, self.tmp("local")).ok()?;
                if stat(&self.file)? != b {
                    continue; // changed while copying
                }
                return quickxor_file(&self.tmp("local")).ok();
            }
        }
        None
    }

    fn push(&self, l: &str) -> SyncResult {
        self.od.upload(&self.tmp("local"), &self.rpath).map_err(|e| Skip::Failed(format!("Upload of {} failed: {e}", self.name)))?;
        self.save(l, "push", &self.tmp("local")).map_err(|e| Skip::Failed(e.to_string()))?;
        Ok(Did::Pushed)
    }

    /// Download Excel Web's version, check it, then replace the local file.
    fn pull(&self, l: &str, r: &str, mut why: Why) -> SyncResult {
        let remote = self.tmp("remote");
        self.od.download(&self.rpath, &remote).map_err(|_| Skip::Busy)?;
        if quickxor_file(&remote).ok().as_deref() != Some(r) {
            return Err(Skip::Busy); // Excel Web saved again meanwhile
        }
        if why == Why::Normal && self.action().as_deref() == Some("push") && self.prev().exists() && self.synced().exists() {
            if xlsx::reverted(&self.prev(), &self.synced(), &remote) == Some(true) {
                why = Why::Reverted;
            }
        }
        if quickxor_file(&self.file).ok().as_deref() != Some(l) {
            return Err(Skip::Busy); // local file changed since the snapshot
        }
        let mut copy_name = String::new();
        if why != Why::Normal {
            let (stem, ext) = match self.file.to_string_lossy().rsplit_once('.') {
                Some((s, e)) => (s.to_string(), format!(".{e}")),
                None => (self.file.to_string_lossy().into_owned(), String::new()),
            };
            let c = PathBuf::from(format!("{stem} (local conflict {}){ext}", stamp()));
            fs::copy(self.tmp("local"), &c).map_err(|e| Skip::Failed(e.to_string()))?;
            copy_name = c.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        }
        self.keep_history(&self.tmp("local"), "before-pull");
        fs::copy(&remote, &self.file).map_err(|e| Skip::Failed(format!("Could not write {}: {e}", self.name)))?;
        self.save(r, "pull", &remote).map_err(|e| Skip::Failed(e.to_string()))?;
        let n = &self.name;
        notify(
            &match why {
                Why::Normal => format!("Saved Excel Web edits back to {n}"),
                Why::Conflict => format!("Both copies changed. Excel Web version kept in {n}; your local version saved as {copy_name}."),
                Why::Reverted => format!("Excel Web saved an older copy over your latest local change. Excel Web version kept in {n}; your version saved as {copy_name}."),
                Why::Stale => format!("A program saved an older copy of {n} over the Excel Web edits that were just synced. Excel Web version kept in {n}; the local save kept as {copy_name}."),
            },
            false,
        );
        Ok(Did::Pulled)
    }

    /// Local snapshot and OneDrive hash, fetched at the same time (each OneDrive call takes seconds).
    fn both_sides(&self) -> Result<(String, Remote), Skip> {
        let od = OneDrive { remote: self.od.remote.clone() };
        let rpath = self.rpath.clone();
        let remote = thread::spawn(move || od.hash(&rpath));
        let local = self.snapshot();
        let remote = remote.join().map_err(|_| Skip::Busy)?.map_err(|_| Skip::Busy)?;
        Ok((local.ok_or(Skip::Busy)?, remote))
    }

    /// Bring the two sides in line.
    pub fn sync_once(&self) -> SyncResult {
        let (l, r) = self.both_sides()?;
        let p = self.last();
        let r = match r {
            Remote::Missing => return self.push(&l), // not on OneDrive yet
            Remote::Hash(h) => h,
        };
        if l == r {
            if p.as_deref() != Some(&l) {
                self.save(&l, "same", &self.tmp("local")).map_err(|e| Skip::Failed(e.to_string()))?;
            }
            return Ok(Did::Nothing);
        }
        if p.as_deref() == Some(&l) {
            return self.pull(&l, &r, Why::Normal); // only Excel Web changed
        }
        if p.as_deref() == Some(&r) {
            return self.push_unless_stale(&l, &r); // only local changed
        }

        // Looks like both changed. Confirm before acting: a writer may just have finished.
        thread::sleep(Duration::from_secs(5));
        let (l, r) = self.both_sides()?;
        let r = match r {
            Remote::Missing => return self.push(&l),
            Remote::Hash(h) => h,
        };
        let p = self.last();
        if l == r {
            self.save(&l, "same", &self.tmp("local")).map_err(|e| Skip::Failed(e.to_string()))?;
            Ok(Did::Nothing)
        } else if p.as_deref() == Some(&l) {
            self.pull(&l, &r, Why::Normal)
        } else if p.as_deref() == Some(&r) {
            self.push_unless_stale(&l, &r)
        } else {
            self.pull(&l, &r, Why::Conflict)
        }
    }

    /// A local change is about to be uploaded. If the last sync pulled Excel Web edits and this
    /// local version puts those cells back, it was saved from an older copy: keep it aside instead.
    fn push_unless_stale(&self, l: &str, r: &str) -> SyncResult {
        if self.action().as_deref() == Some("pull") && self.prev().exists() && self.synced().exists() {
            if xlsx::reverted(&self.prev(), &self.synced(), &self.tmp("local")) == Some(true) {
                return self.pull(l, r, Why::Stale);
            }
        }
        self.push(l)
    }

    /// One sync while holding the per-file sync lock, so opening, the watcher, `--sync` and
    /// `--edit` never overlap.
    pub fn locked_sync(&self) -> SyncResult {
        let _lock = lock_wait(&self.lock_path("sync"), Duration::from_secs(120)).ok_or(Skip::Busy)?;
        self.sync_once()
    }

    /// `locked_sync`, retried a few times while the file is busy.
    pub fn sync_retrying(&self, tries: u32) -> SyncResult {
        let mut last = Err(Skip::Busy);
        for i in 0..tries {
            last = self.locked_sync();
            if !matches!(last, Err(Skip::Busy)) {
                break;
            }
            if i + 1 < tries {
                thread::sleep(Duration::from_secs(3));
            }
        }
        last
    }

    /// For agents and scripts: sync, hold the file while `cmd` runs, then upload.
    /// Returns the command's exit code (75 if the file couldn't be prepared).
    pub fn edit(&self, cmd: &[String]) -> i32 {
        let Some(_lock) = lock_wait(&self.lock_path("sync"), Duration::from_secs(300)) else {
            eprintln!("{} is locked by another sync or edit", self.name);
            return 75;
        };
        let mut pre = Err(Skip::Busy);
        for _ in 0..3 {
            pre = self.sync_once();
            if !matches!(pre, Err(Skip::Busy)) {
                break;
            }
            thread::sleep(Duration::from_secs(3));
        }
        if let Err(e) = pre {
            eprintln!("Could not sync {} before editing ({e:?}); nothing was run.", self.name);
            return 75;
        }
        let code = match Command::new(&cmd[0]).args(&cmd[1..]).status() {
            Ok(s) => s.code().unwrap_or(1),
            Err(e) => {
                eprintln!("Could not run {}: {e}", cmd[0]);
                return 127;
            }
        };
        let mut post = Err(Skip::Busy);
        for _ in 0..5 {
            post = self.sync_once();
            if !matches!(post, Err(Skip::Busy)) {
                break;
            }
            thread::sleep(Duration::from_secs(3));
        }
        if post.is_err() {
            eprintln!("Edit done, but the upload of {} failed; run: excel-web-open --sync \"{}\"", self.name, self.file.display());
        }
        code
    }

    /// Background watcher: upload local saves right away, copy Excel Web edits back every poll.
    pub fn watch(&self) {
        let Some(_lock) = lock_now(&self.lock_path("lock")) else { return }; // one watcher per file
        let end = Instant::now() + self.cfg.watch_for;
        let mut next_remote = Instant::now();
        let mut seen = stat(&self.file);
        while Instant::now() < end {
            thread::sleep(self.cfg.local_tick);
            if !self.file.exists() {
                return;
            }
            let local_changed = stat(&self.file) != seen;
            let mut remote_changed = false;
            if !local_changed && Instant::now() >= next_remote {
                next_remote = Instant::now() + self.cfg.poll;
                if let Ok(Remote::Hash(r)) = self.od.hash(&self.rpath) {
                    remote_changed = Some(r) != self.last();
                }
            }
            if !local_changed && !remote_changed {
                continue;
            }
            let res = self.locked_sync();
            if local_changed && res == Ok(Did::Pushed) {
                notify(&format!("Local change uploaded to Excel Web ({}). If it isn't showing, press F5 in Excel Web.", self.name), false);
            }
            seen = stat(&self.file);
            // a save that landed during the sync isn't synced yet: go round again
            if quickxor_file(&self.file).ok() != self.last() {
                seen = None;
            }
            if matches!(res, Err(Skip::Busy)) {
                thread::sleep(Duration::from_secs(5));
            }
        }
    }
}

impl PartialEq for Skip {
    fn eq(&self, other: &Self) -> bool {
        matches!((self, other), (Skip::Busy, Skip::Busy))
    }
}
