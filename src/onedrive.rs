//! OneDrive access through the `rclone` command (and `curl` for one Microsoft Graph call).

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

pub struct OneDrive {
    pub remote: String,
}

/// Result of asking OneDrive for a file's hash.
pub enum Remote {
    Hash(String),
    Missing,
}

fn run(cmd: &mut Command) -> io::Result<(i32, String)> {
    let out = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output()?;
    Ok((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned()))
}

/// Text of the JSON string value after `"key":` (first occurrence), with escapes decoded.
pub fn json_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let mut rest = &json[json.find(&pat)? + pat.len()..];
    rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    let mut cp = u32::from_str_radix(&hex, 16).ok()?;
                    if (0xD800..0xDC00).contains(&cp) {
                        // surrogate pair
                        let tail: String = chars.by_ref().take(6).collect();
                        let lo = u32::from_str_radix(tail.strip_prefix("\\u")?, 16).ok()?;
                        cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                    }
                    out.push(char::from_u32(cp)?);
                }
                other => out.push(other), // \" \\ \/
            },
            _ => out.push(c),
        }
    }
    None
}

/// Percent-encode a OneDrive path for a Graph URL (keeps `/`).
fn url_path(path: &str) -> String {
    let mut s = String::new();
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => s.push(b as char),
            _ => s.push_str(&format!("%{b:02X}")),
        }
    }
    s
}

impl OneDrive {
    pub fn exists(&self) -> bool {
        run(Command::new("rclone").arg("listremotes"))
            .map(|(_, out)| out.lines().any(|l| l.trim() == format!("{}:", self.remote)))
            .unwrap_or(false)
    }

    /// QuickXorHash of a OneDrive file. `Err` means OneDrive couldn't be checked.
    pub fn hash(&self, rpath: &str) -> io::Result<Remote> {
        let (code, out) = run(Command::new("rclone").args(["lsjson", "--hash", "--hash-type", "quickxor", rpath]))?;
        match code {
            0 => Ok(json_str(&out, "quickxor").filter(|h| !h.is_empty()).map(Remote::Hash).unwrap_or(Remote::Missing)),
            3 | 4 => Ok(Remote::Missing), // rclone: directory / file not found
            _ => Err(io::Error::other(format!("rclone lsjson exited with {code}"))),
        }
    }

    fn copy(&self, from: &str, to: &str) -> io::Result<()> {
        let (code, _) = run(Command::new("rclone").args(["copyto", from, to]))?;
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::other(format!("rclone copyto exited with {code}")))
        }
    }

    pub fn upload(&self, local: &Path, rpath: &str) -> io::Result<()> {
        self.copy(&local.to_string_lossy(), rpath)
    }

    pub fn download(&self, rpath: &str, local: &Path) -> io::Result<()> {
        self.copy(rpath, &local.to_string_lossy())
    }

    /// Excel Web link for a file, from Microsoft Graph (using rclone's saved OAuth token).
    pub fn web_url(&self, onedrive_path: &str) -> Option<String> {
        // any API call makes rclone refresh an expired token and save it
        let _ = run(Command::new("rclone").args(["about", &format!("{}:", self.remote)]));
        let (_, conf) = run(Command::new("rclone").args(["config", "show", &self.remote])).ok()?;
        let token = conf.lines().find_map(|l| l.trim().strip_prefix("token")?.trim_start().strip_prefix('='))?;
        let access = json_str(token, "access_token")?;
        let url = format!(
            "https://graph.microsoft.com/v1.0/me/drive/root:/{}?select=webUrl",
            url_path(onedrive_path)
        );
        // the header goes through curl's config on stdin, so the token isn't in `ps` output
        let mut child = Command::new("curl")
            .args(["-fsS", "-K", "-", &url])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        {
            use std::io::Write;
            let mut stdin = child.stdin.take()?;
            writeln!(stdin, "header = \"Authorization: Bearer {access}\"").ok()?;
        }
        let out = child.wait_with_output().ok()?;
        if !out.status.success() {
            return None;
        }
        json_str(&String::from_utf8_lossy(&out.stdout), "webUrl")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_values() {
        let j = r#"[{"Path":"a.xlsx","Hashes":{"quickxor":"abc123"}}]"#;
        assert_eq!(json_str(j, "quickxor").as_deref(), Some("abc123"));
        let w = r#"{"webUrl": "https:\/\/x.com\/doc.aspx?a=1&b=2"}"#;
        assert_eq!(json_str(w, "webUrl").as_deref(), Some("https://x.com/doc.aspx?a=1&b=2"));
        assert_eq!(json_str("{}", "webUrl"), None);
    }

    #[test]
    fn graph_paths() {
        assert_eq!(url_path("Excel Web/Final (2).xlsx"), "Excel%20Web/Final%20%282%29.xlsx");
    }
}
