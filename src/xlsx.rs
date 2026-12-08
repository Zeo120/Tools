//! Just enough .xlsx reading to compare cell values between versions of a workbook.
//!
//! An .xlsx file is a zip of XML parts. We read the workbook's sheet list, the shared
//! string table and every worksheet, and return `(sheet, cell) -> value` for cells that
//! hold a constant. Formula cells are skipped: different writers (Excel Web, LibreOffice,
//! openpyxl) store formulas and their cached results differently, which would look like
//! changes when nothing changed.

use crate::inflate::inflate;
use std::collections::HashMap;
use std::path::Path;

pub type Cells = HashMap<(String, String), String>;

struct Zip<'a> {
    data: &'a [u8],
    entries: HashMap<String, (u16, usize, usize)>, // name -> (method, local header offset, compressed size)
}

fn u16_at(d: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(d: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?))
}

impl<'a> Zip<'a> {
    fn open(data: &'a [u8]) -> Option<Zip<'a>> {
        // End of central directory: last 22 bytes plus up to 64 KiB of comment.
        let min = data.len().saturating_sub(22 + 65535);
        let eocd = (min..=data.len().checked_sub(22)?).rev().find(|&i| u32_at(data, i) == Some(0x0605_4b50))?;
        let count = u16_at(data, eocd + 10)? as usize;
        let mut p = u32_at(data, eocd + 16)? as usize;
        let mut entries = HashMap::new();
        for _ in 0..count {
            if u32_at(data, p)? != 0x0201_4b50 {
                return None;
            }
            let method = u16_at(data, p + 10)?;
            let csize = u32_at(data, p + 20)? as usize;
            let nlen = u16_at(data, p + 28)? as usize;
            let elen = u16_at(data, p + 30)? as usize;
            let clen = u16_at(data, p + 32)? as usize;
            let off = u32_at(data, p + 42)? as usize;
            let name = String::from_utf8_lossy(data.get(p + 46..p + 46 + nlen)?).into_owned();
            entries.insert(name, (method, off, csize));
            p += 46 + nlen + elen + clen;
        }
        Some(Zip { data, entries })
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        let &(method, off, csize) = self.entries.get(name)?;
        let d = self.data;
        if u32_at(d, off)? != 0x0403_4b50 {
            return None;
        }
        let start = off + 30 + u16_at(d, off + 26)? as usize + u16_at(d, off + 28)? as usize;
        let raw = d.get(start..start + csize)?;
        match method {
            0 => Some(raw.to_vec()),
            8 => inflate(raw),
            _ => None,
        }
    }

    fn read_str(&self, name: &str) -> Option<String> {
        String::from_utf8(self.read(name)?).ok()
    }
}

/// Decode the five XML entities and numeric character references.
/// Line endings are normalised first, as XML parsers must (\r\n and \r become \n).
fn unescape(s: &str) -> String {
    let normalised;
    let s = if s.contains('\r') {
        normalised = s.replace("\r\n", "\n").replace('\r', "\n");
        normalised.as_str()
    } else {
        s
    };
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';') else { break };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Value of attribute `name` in a start tag such as `<sheet name="A" r:id="rId1">`.
fn attr(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!(" {name}={quote}");
        if let Some(i) = tag.find(&pat) {
            let v = &tag[i + pat.len()..];
            return Some(unescape(&v[..v.find(quote)?]));
        }
    }
    None
}

/// Iterate over elements named `name` (no namespace prefix): yields (start tag, inner text).
/// Self-closing elements yield an empty body.
fn elements<'x>(xml: &'x str, name: &str) -> Vec<(&'x str, &'x str)> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(rel) = xml[i..].find(&open) {
        let s = i + rel;
        let after = s + open.len();
        match xml.as_bytes().get(after) {
            Some(b' ') | Some(b'>') | Some(b'/') | Some(b'\t') | Some(b'\n') | Some(b'\r') => {}
            _ => {
                i = after;
                continue;
            }
        }
        let Some(gt) = xml[after..].find('>') else { break };
        let tag_end = after + gt;
        let tag = &xml[s..tag_end];
        if tag.ends_with('/') {
            out.push((tag, ""));
            i = tag_end + 1;
            continue;
        }
        let Some(cl) = xml[tag_end + 1..].find(&close) else { break };
        out.push((tag, &xml[tag_end + 1..tag_end + 1 + cl]));
        i = tag_end + 1 + cl + close.len();
    }
    out
}

/// Concatenated text of all `<t>` runs, ignoring phonetic hints (`<rPh>`).
fn text_runs(xml: &str) -> String {
    let mut cleaned = String::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<rPh") {
        cleaned.push_str(&rest[..i]);
        match rest[i..].find("</rPh>") {
            Some(j) => rest = &rest[i + j + 6..],
            None => {
                rest = "";
                break;
            }
        }
    }
    cleaned.push_str(rest);
    elements(&cleaned, "t").iter().map(|(_, body)| unescape(body)).collect()
}

/// "5", "5.0" and "5.00" are the same number; write them one way.
fn norm_number(s: &str) -> String {
    match s.trim().parse::<f64>() {
        Ok(v) if v.is_finite() => {
            if v.fract() == 0.0 && v.abs() < 1e15 {
                format!("{}", v as i64)
            } else {
                format!("{v}")
            }
        }
        _ => s.trim().to_string(),
    }
}

fn sheet_paths(zip: &Zip) -> Vec<(String, String)> {
    let mut rels = HashMap::new();
    if let Some(x) = zip.read_str("xl/_rels/workbook.xml.rels") {
        for (tag, _) in elements(&x, "Relationship") {
            if let (Some(id), Some(target)) = (attr(tag, "Id"), attr(tag, "Target")) {
                let path = match target.strip_prefix('/') {
                    Some(abs) => abs.to_string(),
                    None => format!("xl/{target}"),
                };
                rels.insert(id, path);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(x) = zip.read_str("xl/workbook.xml") {
        for (tag, _) in elements(&x, "sheet") {
            let name = attr(tag, "name").unwrap_or_default();
            if let Some(path) = attr(tag, "r:id").and_then(|id| rels.get(&id).cloned()) {
                out.push((name, path));
            }
        }
    }
    out
}

/// Constant cell values of an .xlsx file. `None` if it isn't a readable .xlsx.
pub fn cells(path: &Path) -> Option<Cells> {
    let data = std::fs::read(path).ok()?;
    let zip = Zip::open(&data)?;
    let shared: Vec<String> = zip
        .read_str("xl/sharedStrings.xml")
        .map(|x| elements(&x, "si").iter().map(|(_, body)| text_runs(body)).collect())
        .unwrap_or_default();
    let sheets = sheet_paths(&zip);
    if sheets.is_empty() {
        return None;
    }
    let mut out = Cells::new();
    for (sheet, part) in sheets {
        let Some(xml) = zip.read_str(&part) else { continue };
        for (tag, body) in elements(&xml, "c") {
            if body.is_empty() || body.contains("<f") {
                continue; // empty, styled-only or formula cell
            }
            let Some(r) = attr(tag, "r") else { continue };
            let t = attr(tag, "t").unwrap_or_default();
            let v = elements(body, "v").first().map(|(_, b)| unescape(b));
            let value = match t.as_str() {
                "s" => v.and_then(|i| i.trim().parse::<usize>().ok()).and_then(|i| shared.get(i).cloned()).map(|s| format!("s:{s}")),
                "inlineStr" => Some(format!("s:{}", text_runs(body))),
                "str" => v.map(|s| format!("s:{s}")),
                "b" => v.map(|s| format!("b:{}", s.trim())),
                "e" => v.map(|s| format!("e:{s}")),
                _ => v.map(|s| format!("n:{}", norm_number(&s))),
            };
            if let Some(value) = value {
                if value != "s:" {
                    out.insert((sheet.clone(), r), value);
                }
            }
        }
    }
    Some(out)
}

/// Did `remote` undo a change made between `base` and `pushed`?
/// `Some(true)` if any cell changed from base to pushed is back at its base value in remote.
/// `None` if any of the three can't be read as .xlsx (then we can't tell).
pub fn reverted(base: &Path, pushed: &Path, remote: &Path) -> Option<bool> {
    let (b, p, r) = (cells(base)?, cells(pushed)?, cells(remote)?);
    let changed = b.keys().chain(p.keys()).filter(|k| b.get(*k) != p.get(*k));
    for k in changed {
        if r.get(k) == b.get(k) {
            return Some(true);
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities_and_attributes() {
        assert_eq!(unescape("a &amp; b &lt;c&gt; &#65;&#x42;"), "a & b <c> AB");
        assert_eq!(attr(r#"<sheet name="Sales &amp; Stock" r:id="rId3""#, "r:id").as_deref(), Some("rId3"));
        assert_eq!(attr(r#"<sheet name="Sales &amp; Stock" r:id="rId3""#, "name").as_deref(), Some("Sales & Stock"));
    }

    #[test]
    fn elements_skip_lookalikes() {
        let x = r#"<cols><col/></cols><c r="A1"><v>1</v></c><c r="B1"/><cfRule/>"#;
        let e = elements(x, "c");
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].1, "<v>1</v>");
        assert_eq!(e[1].1, "");
    }

    #[test]
    fn crlf_in_text_is_normalised() {
        assert_eq!(unescape("a\r\nb\rc&#13;"), "a\nb\nc\r");
    }

    #[test]
    fn numbers_normalised() {
        assert_eq!(norm_number("5"), "5");
        assert_eq!(norm_number("5.0"), "5");
        assert_eq!(norm_number("2.5"), "2.5");
    }

    #[test]
    fn rich_text_runs() {
        assert_eq!(text_runs("<r><t>Ab</t></r><r><t xml:space=\"preserve\"> c</t></r><rPh><t>x</t></rPh>"), "Ab c");
    }
}

#[cfg(test)]
mod real_files {
    /// Dumps QuickXorHash, state key and cell values for the files listed in $VERIFY_FILES
    /// (one path per line), for checking against rclone and openpyxl:
    ///   VERIFY_FILES="$(ls ~/some/*.xlsx)" cargo test --release -- --ignored --nocapture dump
    #[test]
    #[ignore]
    fn dump() {
        let list = std::env::var("VERIFY_FILES").unwrap_or_default();
        for f in list.lines().filter(|l| !l.is_empty()) {
            let p = std::path::Path::new(f);
            println!("HASH\t{}\t{}", crate::hash::quickxor_file(p).unwrap(), f);
            println!("KEY\t{}\t{}", &crate::hash::sha1_hex(f.as_bytes())[..16], f);
            if let Some(c) = super::cells(p) {
                let mut v: Vec<_> = c.into_iter().collect();
                v.sort();
                for ((s, r), val) in v {
                    println!("CELL\t{}\t{}\t{}\t{}", f, s, r, val.replace('\n', "\\n"));
                }
            } else {
                println!("NOCELLS\t{f}");
            }
        }
    }
}
