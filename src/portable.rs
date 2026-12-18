//! Running from a folder or USB stick without installing anything.
//!
//! The program is one file. Things it normally looks for in other programs'
//! folders (ArgyllCMS's `spotread`, spectral corrections, unlock keys) are
//! also looked for next to it, so a portable folder can carry them along.

use std::path::PathBuf;

/// The folder colorprobe's own program file is in.
pub fn app_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(PathBuf::from)
}
