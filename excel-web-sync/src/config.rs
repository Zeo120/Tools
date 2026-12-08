//! Settings from `~/.config/excel-web/config` (shell-style `KEY="value"` lines) and the environment.

use std::env;
use std::path::PathBuf;
use std::time::Duration;

pub struct Config {
    /// rclone remote name for the OneDrive account (without the trailing colon)
    pub remote: String,
    /// OneDrive folder that holds the uploaded copies
    pub folder: String,
    /// per-file sync state, copies and history
    pub state_dir: PathBuf,
    /// how long a background watcher keeps running after a file is opened
    pub watch_for: Duration,
    /// how often the watcher checks OneDrive for Excel Web edits
    pub poll: Duration,
    /// how often the watcher checks the local file for saves
    pub local_tick: Duration,
    /// replaced versions kept per file
    pub keep_history: usize,
}

fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(fallback),
    }
}

/// Parse `KEY=value`, `KEY="value"` or `KEY='value'`; ignores comments and blank lines.
fn parse_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (k, v) = line.split_once('=')?;
    let v = v.trim();
    let v = v
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(v);
    Some((k.trim().to_string(), v.to_string()))
}

impl Config {
    pub fn load() -> Config {
        let mut c = Config {
            remote: "onedrive".into(),
            folder: "Excel Web".into(),
            state_dir: xdg("XDG_STATE_HOME", ".local/state").join("excel-web"),
            watch_for: Duration::from_secs(8 * 3600),
            poll: Duration::from_secs(15),
            local_tick: Duration::from_secs(2),
            keep_history: 20,
        };
        let path = xdg("XDG_CONFIG_HOME", ".config").join("excel-web/config");
        if let Ok(text) = std::fs::read_to_string(path) {
            for (k, v) in text.lines().filter_map(parse_line) {
                match k.as_str() {
                    "REMOTE" => c.remote = v,
                    "FOLDER" => c.folder = v,
                    "POLL" => c.poll = v.parse().map(Duration::from_secs).unwrap_or(c.poll),
                    "KEEP_HISTORY" => c.keep_history = v.parse().unwrap_or(c.keep_history),
                    _ => {}
                }
            }
        }
        // environment overrides (handy for testing)
        if let Some(p) = env::var("POLL").ok().and_then(|v| v.parse().ok()) {
            c.poll = Duration::from_secs(p);
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::parse_line;

    #[test]
    fn config_lines() {
        assert_eq!(parse_line(r#"REMOTE="MyDrive""#), Some(("REMOTE".into(), "MyDrive".into())));
        assert_eq!(parse_line("FOLDER='Excel Web'"), Some(("FOLDER".into(), "Excel Web".into())));
        assert_eq!(parse_line("POLL=20"), Some(("POLL".into(), "20".into())));
        assert_eq!(parse_line("# comment"), None);
    }
}
