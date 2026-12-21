//! DisplayCAL's online database of colorimeter corrections.
//!
//! Thousands of CCSS files measured and contributed by users. They are kept
//! as one downloaded file rather than thousands of small ones, so the lists
//! of corrections elsewhere stay short. An entry becomes a normal `.ccss`
//! file when it's used.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::ccss::Ccss;

const URL: &str = "https://colorimetercorrections.displaycal.net/?get=1&type=ccss&display=*&json=1";
const FILE_NAME: &str = "displaycal-database.json";
/// Several times today's size: only a guard against an endless answer.
const MAX_BYTES: u64 = 300 * 1024 * 1024;

/// One contributed correction.
pub struct Entry {
    pub name: String,
    pub ccss: Ccss,
    /// The file's own text, to save it unchanged.
    text: String,
}

#[derive(Deserialize)]
struct Record {
    #[serde(default)]
    description: serde_json::Value,
    cgats: String,
}

/// Where corrections that colorprobe adds are kept: next to a portable copy,
/// otherwise in the user's application data.
fn folder() -> Option<PathBuf> {
    if let Some(portable) = crate::portable::app_dir().map(|d| d.join("ccss")).filter(|d| d.is_dir()) {
        return Some(portable);
    }
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_DATA_HOME")).map(PathBuf::from);
    base.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share"))).map(|d| d.join("colorprobe"))
}

/// The downloaded database, if there is one.
pub fn file() -> Option<PathBuf> {
    folder().map(|d| d.join(FILE_NAME)).filter(|f| f.is_file())
}

/// Download the database, replacing an older copy. Returns the entry count.
pub fn download() -> Result<usize, String> {
    let dir = folder().ok_or("no folder to save it in")?;
    let mut answer = ureq::get(URL).call().map_err(|e| e.to_string())?;
    let mut text = String::new();
    answer
        .body_mut()
        .with_config()
        .limit(MAX_BYTES)
        .reader()
        .read_to_string(&mut text)
        .map_err(|e| format!("the download stopped: {e}"))?;
    // Check it before it replaces a good copy.
    let count = parse(&text)?.len();
    if count == 0 {
        return Err("the answer held no corrections".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let partial = dir.join(format!("{FILE_NAME}.part"));
    std::fs::write(&partial, text).map_err(|e| e.to_string())?;
    std::fs::rename(&partial, dir.join(FILE_NAME)).map_err(|e| e.to_string())?;
    Ok(count)
}

pub fn load(path: &Path) -> Result<Vec<Entry>, String> {
    parse(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
}

/// Entries that can't be read are left out.
fn parse(json: &str) -> Result<Vec<Entry>, String> {
    let records: Vec<Record> =
        serde_json::from_str(json).map_err(|e| format!("not a list of corrections: {e}"))?;
    Ok(records
        .into_iter()
        .filter_map(|r| {
            let ccss = Ccss::parse(&r.cgats).ok()?;
            let name = r.description.as_str().map_or_else(|| ccss.display().to_owned(), str::to_owned);
            Some(Entry { name, ccss, text: r.cgats })
        })
        .collect())
}

impl Entry {
    /// Save as a `.ccss` file, so it can be used like any other.
    pub fn save(&self) -> Result<PathBuf, String> {
        let dir = folder().ok_or("no folder to save it in")?.join("from-displaycal");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.ccss", file_name(&self.name)));
        std::fs::write(&path, &self.text).map_err(|e| e.to_string())?;
        Ok(path)
    }
}

/// The name with characters Windows doesn't allow in file names replaced.
fn file_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .take(120)
        .collect();
    safe.trim_matches([' ', '.']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CGATS: &str = r#"CCSS\n\nDISPLAY \"A panel\"\nSPECTRAL_BANDS \"2\"\nSPECTRAL_START_NM \"400\"\nSPECTRAL_END_NM \"500\"\nBEGIN_DATA_FORMAT\nSAMPLE_ID SPEC_400 SPEC_500\nEND_DATA_FORMAT\nBEGIN_DATA\n1 0.1 0.2\nEND_DATA\n"#;

    #[test]
    fn reads_entries_and_skips_broken_ones() {
        let json = format!(
            r#"[{{"description":"Good (i1 Pro 2)","cgats":"{CGATS}"}},{{"description":12,"cgats":"{CGATS}"}},{{"description":"Bad","cgats":"nothing"}}]"#
        );
        let entries = parse(&json).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Good (i1 Pro 2)", "A panel"]);
        assert!(parse("<html>").is_err());
    }

    #[test]
    fn names_are_safe_for_files() {
        assert_eq!(file_name(r"..\a/b: c?."), "_a_b_ c_");
    }
}
