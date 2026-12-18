//! Unlocking with an installed copy of ArgyllCMS.
//!
//! The instrument stays unlocked until it loses power. ArgyllCMS (which
//! DisplayCAL downloads automatically) knows how to unlock it, so the easiest
//! key-free way to get going is to let ArgyllCMS's `spotread` take a single
//! reading, after which this app can use the instrument until it is
//! unplugged.
//!
//! Verified on a Calibrite Display Pro HL with ArgyllCMS 2.3.1.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ArgyllError {
    #[error(
        "ArgyllCMS spotread was not found. Install ArgyllCMS (or DisplayCAL, which downloads it) \
         or add its bin folder to PATH."
    )]
    NotFound,
    #[error("could not run spotread: {0}")]
    Io(#[from] std::io::Error),
    #[error("spotread did not finish within {0:?}")]
    Timeout(Duration),
    #[error("spotread failed: {0}")]
    Failed(String),
}

const EXE: &str = if cfg!(windows) { "spotread.exe" } else { "spotread" };

/// Folders where ArgyllCMS's binaries commonly live.
fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();

    // DisplayCAL keeps its own download: %APPDATA%\DisplayCAL\dl\Argyll_V*\bin
    let mut roots: Vec<PathBuf> = Vec::new();
    // A portable folder: spotread.exe next to colorprobe, or an Argyll_V*
    // folder beside it.
    if let Some(dir) = crate::portable::app_dir() {
        dirs.insert(0, dir.clone());
        roots.push(dir);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(appdata).join("DisplayCAL").join("dl"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(&home).join(".local/share/DisplayCAL/dl"));
        roots.push(PathBuf::from(home).join("Library/Application Support/DisplayCAL/dl"));
    }
    for base in ["C:\\Program Files", "C:\\Program Files (x86)", "C:\\"] {
        roots.push(PathBuf::from(base));
    }
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.to_ascii_lowercase().starts_with("argyll"))
            })
            .map(|p| p.join("bin"))
            .collect();
        // Newest version first (names sort by version well enough).
        found.sort();
        found.reverse();
        dirs.extend(found);
    }
    dirs
}

/// Find `spotread`, if ArgyllCMS is installed.
pub fn find_spotread() -> Option<PathBuf> {
    candidate_dirs()
        .into_iter()
        .map(|d| d.join(EXE))
        .find(|p| p.is_file())
}

/// Run `spotread` once in emissive mode; this unlocks the instrument as a
/// side effect. The device must not be open in this process meanwhile.
pub fn unlock_with_spotread(spotread: &Path) -> Result<(), ArgyllError> {
    let timeout = Duration::from_secs(60);
    // -e: emissive (display) mode, -O: take one reading and exit.
    let mut child = Command::new(spotread)
        .args(["-e", "-O"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            let output = child.wait_with_output()?;
            let text = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(ArgyllError::Failed(if text.is_empty() {
                format!("exit status {status}")
            } else {
                text
            }));
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            return Err(ArgyllError::Timeout(timeout));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
